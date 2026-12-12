//! Reads MakeCode Arcade projects from local files into the `{ filename: contents }` map that
//! MakeCode's share API (`/api/<id>/text`) returns, so the official runner can play them.
//! A port of 1.2's `desktop/local-project.js`.
//!
//! Supported:
//! - a project folder (`pxt.json` + `main.ts` …, as used by VS Code and GitHub);
//! - a `.zip` / `.arcade` archive of a project folder (GitHub's "Download ZIP" works too);
//! - a `.png` saved from the Arcade editor (the project is hidden in the image's pixels);
//! - a `.uf2` / `.elf` / `.hex` downloaded for hardware (the project is embedded in the firmware);
//! - a `.mkcd` / `.json` project export;
//! - a lone `.ts` file (e.g. `main.ts` copied out of the editor).
//!
//! The formats follow microsoft/pxt: `pxtlib/util.ts` (`decodeBlobAsync`) and `pxtlib/cpp.ts`
//! (`extractSource*`).

use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::LazyLock;

const CONFIG: &str = "pxt.json";
static SOURCE_EXT: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)\.(ts|blocks|jres|md|json|py)$").unwrap());
/// Bigger than any real project; stops a wrong file from filling memory.
const MAX_FILE: u64 = 64 * 1024 * 1024;

pub type Files = BTreeMap<String, String>;

/// A message for the person who picked the file.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct ProjectError(pub String);

fn fail<T>(msg: impl Into<String>) -> Result<T, ProjectError> {
    Err(ProjectError(msg.into()))
}

#[derive(Debug, Clone)]
pub struct Project {
    pub files: Files,
    pub title: String,
    /// The picture to show in the library, when the file is one (an editor `.png` save).
    pub thumbnail: Option<Vec<u8>>,
}

impl Project {
    /// The files map as the share API's JSON.
    pub fn files_json(&self) -> String {
        serde_json::to_string(&self.files).unwrap_or_else(|_| "{}".into())
    }
}

pub fn read_project(p: &Path) -> Result<Project, ProjectError> {
    let meta = std::fs::metadata(p).or_else(|_| fail(format!("Can't find {}.", p.display())))?;
    let file_name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if meta.is_dir() {
        return finish(read_folder(p)?, &file_name);
    }
    if meta.len() > MAX_FILE {
        return fail(format!("{file_name} is too big to be a MakeCode project."));
    }
    let buf = std::fs::read(p).or_else(|e| fail(format!("Can't read {file_name}: {e}")))?;
    let ext = p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let name = p.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    read_bytes(&buf, &ext, &name)
}

/// Reads a project from a file's contents. `ext` is lower case without the dot.
pub fn read_bytes(buf: &[u8], ext: &str, name: &str) -> Result<Project, ProjectError> {
    if ext == "zip" || ext == "arcade" || is_zip(buf) {
        return finish(read_zip(buf)?, name);
    }
    if ext == "png" || is_png(buf) {
        let blob = decode_png_blob(buf)?;
        let mut project = finish(decode_project_payload(&blob)?, name)?;
        project.thumbnail = Some(buf.to_vec());
        return Ok(project);
    }
    if ext == "uf2" || ext == "elf" || ext == "hex" || is_uf2(buf) || buf.first() == Some(&b':') {
        return finish(extract_firmware_source(buf)?, name);
    }
    if ext == "mkcd" || ext == "json" {
        return finish(decode_project_payload(buf)?, name);
    }
    if ext == "ts" {
        let mut files = Files::new();
        files.insert("main.ts".into(), String::from_utf8_lossy(buf).into_owned());
        return finish(synthesize_project(files, name), name);
    }
    fail(format!("Can't open {name}.{ext}: expected a project folder, .zip, .png, .uf2 or .ts file."))
}

/// Makes the map self-consistent: a pxt.json whose file list matches what is present, and at
/// least the core Arcade dependency.
fn finish(files: Files, fallback_name: &str) -> Result<Project, ProjectError> {
    let mut files = if files.contains_key(CONFIG) { files } else { synthesize_project(files, fallback_name) };
    let mut cfg: Map<String, Value> = match serde_json::from_str(&files[CONFIG]) {
        Ok(Value::Object(m)) => m,
        _ => return fail("pxt.json in this project isn't valid JSON."),
    };
    if !cfg.get("dependencies").and_then(Value::as_object).is_some_and(|d| !d.is_empty()) {
        cfg.insert("dependencies".into(), serde_json::json!({ "device": "*" }));
    }
    let listed: Vec<Value> = cfg
        .get("files")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter(|f| f.as_str().is_some_and(|f| files.contains_key(f))).cloned().collect())
        .unwrap_or_default();
    let is_code = |f: &Value| f.as_str().is_some_and(|f| f.ends_with(".ts") || f.ends_with(".blocks") || f.ends_with(".py"));
    if !listed.iter().any(is_code) {
        return fail("This project has no code files (main.ts or main.blocks).");
    }
    cfg.insert("files".into(), Value::Array(listed));
    let title = cfg.get("name").and_then(Value::as_str).filter(|n| !n.is_empty()).unwrap_or(fallback_name).to_string();
    files.insert(CONFIG.into(), pretty(&Value::Object(cfg)));
    Ok(Project { files, title, thumbnail: None })
}

fn pretty(v: &Value) -> String {
    // pxt writes pxt.json with 4-space indents.
    let mut out = Vec::new();
    let fmt = serde_json::ser::PrettyFormatter::with_indent(b"    ");
    let mut ser = serde_json::Serializer::with_formatter(&mut out, fmt);
    serde::Serialize::serialize(v, &mut ser).ok();
    String::from_utf8(out).unwrap_or_default()
}

fn synthesize_project(mut files: Files, name: &str) -> Files {
    // A single non-main .ts file becomes main.ts.
    let ts: Vec<String> = files.keys().filter(|f| f.ends_with(".ts") && !f.ends_with(".g.ts")).cloned().collect();
    if !files.contains_key("main.ts") && ts.len() == 1 {
        let body = files.remove(&ts[0]).unwrap_or_default();
        files.insert("main.ts".into(), body);
    }
    let listed: Vec<&String> = files
        .keys()
        .filter(|f| {
            let l = f.to_ascii_lowercase();
            [".ts", ".blocks", ".jres", ".py"].iter().any(|e| l.ends_with(e)) || *f == "README.md" || *f == "assets.json"
        })
        .collect();
    let cfg = serde_json::json!({ "name": name, "description": "", "dependencies": { "device": "*" }, "files": listed });
    let cfg = pretty(&cfg);
    files.insert(CONFIG.into(), cfg);
    files
}

// ---------- folder / zip ----------

fn read_folder(dir: &Path) -> Result<Files, ProjectError> {
    let mut files = Files::new();
    let read = |p: &Path| std::fs::read(p).ok().map(|b| String::from_utf8_lossy(&b).into_owned());
    if let Some(cfg_text) = read(&dir.join(CONFIG)) {
        let cfg: Value = serde_json::from_str(&cfg_text).or_else(|_| fail("pxt.json in this folder isn't valid JSON."))?;
        for f in cfg.get("files").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
            // Names come from the file: stay inside the folder.
            if f.split(['/', '\\']).any(|part| part == ".." || part.is_empty()) || Path::new(f).is_absolute() {
                continue;
            }
            if let Some(body) = read(&dir.join(f)) {
                files.insert(f.to_string(), body);
            }
        }
        files.insert(CONFIG.into(), cfg_text);
        return Ok(files);
    }
    // No pxt.json: take the source files that sit directly in the folder.
    for entry in std::fs::read_dir(dir).or_else(|e| fail(format!("Can't read the folder: {e}")))?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if SOURCE_EXT.is_match(&name) && entry.file_type().is_ok_and(|t| t.is_file()) {
            if let Some(body) = read(&entry.path()) {
                files.insert(name, body);
            }
        }
    }
    if !files.keys().any(|f| f.ends_with(".ts") || f.ends_with(".blocks")) {
        return fail("No MakeCode project here: the folder has no pxt.json or main.ts.");
    }
    Ok(files)
}

fn read_zip(buf: &[u8]) -> Result<Files, ProjectError> {
    let mut zip = zip::ZipArchive::new(Cursor::new(buf)).or_else(|_| fail("This file isn't a valid zip archive."))?;
    let names: Vec<String> = zip.file_names().filter_map(|n| n.ok()).map(|n| n.replace('\\', "/")).collect();
    // The project root is the shallowest folder holding pxt.json (GitHub zips add a top folder).
    let shallowest = |pred: &dyn Fn(&str) -> bool| names.iter().filter(|n| pred(n)).min_by_key(|n| n.len()).cloned();
    let root = if let Some(cfg) = shallowest(&|n: &str| n == CONFIG || n.ends_with("/pxt.json")) {
        cfg[..cfg.len() - CONFIG.len()].to_string()
    } else if let Some(main) = shallowest(&|n: &str| {
        let file = n.rsplit('/').next().unwrap_or(n);
        file == "main.ts" || file == "main.blocks"
    }) {
        main[..main.rfind('/').map(|i| i + 1).unwrap_or(0)].to_string()
    } else {
        return fail("No MakeCode project in this zip: no pxt.json or main.ts found.");
    };
    let mut files = Files::new();
    for i in 0..zip.len() {
        let Ok(mut entry) = zip.by_index(i) else { continue };
        if entry.is_dir() || entry.size() > MAX_FILE {
            continue;
        }
        let Ok(name) = entry.name().map(|n| n.replace('\\', "/")) else { continue };
        let Some(rel) = name.strip_prefix(&root) else { continue };
        if rel.is_empty() || !SOURCE_EXT.is_match(rel) {
            continue;
        }
        let rel = rel.to_string();
        let mut body = Vec::new();
        // Entries packed some other way (e.g. bzip2) are skipped, as in 1.2.
        if entry.read_to_end(&mut body).is_ok() {
            files.insert(rel, String::from_utf8_lossy(&body).into_owned());
        }
    }
    Ok(files)
}

// ---------- PNG saved from the editor ----------

const IMAGE_MAGIC: u32 = 0x5934_7a7d;
const IMAGE_HEADER_SIZE: usize = 36;

/// RGBA bytes, as the browser's canvas `getImageData` gives them.
fn decode_png(buf: &[u8]) -> Result<(usize, usize, Vec<u8>), ProjectError> {
    let not_project = || ProjectError("This PNG doesn't contain a MakeCode project (unexpected image format).".into());
    let decoder = png::Decoder::new(Cursor::new(buf));
    let mut reader = decoder.read_info().map_err(|_| not_project())?;
    let info = reader.info();
    if info.bit_depth != png::BitDepth::Eight || info.interlaced {
        return Err(not_project());
    }
    let color = info.color_type;
    let (w, h) = (info.width as usize, info.height as usize);
    let mut px = vec![0; reader.output_buffer_size().ok_or_else(not_project)?];
    reader.next_frame(&mut px).map_err(|_| not_project())?;
    let rgba = match color {
        png::ColorType::Rgba => px,
        png::ColorType::Rgb => px.chunks_exact(3).flat_map(|c| [c[0], c[1], c[2], 255]).collect(),
        _ => return Err(not_project()),
    };
    Ok((w, h, rgba))
}

/// Port of `pxt.Util.decodeBlobAsync`: the payload sits in the low bits of each pixel's RGB.
pub fn decode_png_blob(buf: &[u8]) -> Result<Vec<u8>, ProjectError> {
    let (width, height, d) = decode_png(buf)?;
    let no_project = || fail("This PNG doesn't contain a MakeCode project.");
    if d.len() < 4 {
        return no_project();
    }
    let bpp = ((d[0] & 1) | ((d[1] & 1) << 1) | ((d[2] & 1) << 2)) as u32;
    if bpp == 0 || bpp > 5 {
        return no_project();
    }

    // Reads `trg.len()` bytes packed `bits` per channel, skipping alpha; returns the next pointer.
    let decode = |mut ptr: usize, bits: u32, trg: &mut [u8]| -> Option<usize> {
        let (mut shift, mut i, mut acc) = (0u32, 0usize, 0u32);
        let mask = (1u32 << bits) - 1;
        while i < trg.len() {
            acc |= (*d.get(ptr)? as u32 & mask) << shift;
            ptr += 1;
            if ptr & 3 == 3 {
                ptr += 1; // skip alpha
            }
            shift += bits;
            if shift >= 8 {
                trg[i] = (acc & 0xff) as u8;
                i += 1;
                acc >>= 8;
                shift -= 8;
            }
        }
        Some(ptr)
    };

    let mut header = [0u8; IMAGE_HEADER_SIZE];
    let Some(ptr) = decode(4, bpp, &mut header) else { return no_project() };
    let word = |i: usize| u32::from_le_bytes([header[i], header[i + 1], header[i + 2], header[i + 3]]);
    if word(0) != IMAGE_MAGIC {
        return no_project();
    }
    let size = word(4) as usize;
    let added_lines = word(8) as usize;
    if size > d.len() * 2 {
        return no_project();
    }
    let mut res = vec![0u8; size];
    if added_lines > 0 {
        let Some(orig_size) = height.checked_sub(added_lines).map(|h| h * width) else { return no_project() };
        let img_cap = (orig_size.saturating_sub(1) * 3 * bpp as usize) >> 3;
        let first = img_cap.saturating_sub(IMAGE_HEADER_SIZE).min(size);
        if decode(ptr, bpp, &mut res[..first]).is_none() || decode(orig_size * 4, 8, &mut res[first..]).is_none() {
            return no_project();
        }
    } else if decode(ptr, bpp, &mut res).is_none() {
        return no_project();
    }
    Ok(res)
}

/// A PNG or .mkcd payload: JSON, or LZMA-compressed JSON, of `{ meta, source }`, where source is
/// the files map (as a JSON string or an object).
fn decode_project_payload(buf: &[u8]) -> Result<Files, ProjectError> {
    let text = if buf.first() == Some(&b'{') { String::from_utf8_lossy(buf).into_owned() } else { lzma_decompress(buf)? };
    let data: Value = serde_json::from_str(&text).or_else(|_| fail("Couldn't read the project inside this file."))?;
    files_from_hex_file(data)
}

fn files_from_hex_file(data: Value) -> Result<Files, ProjectError> {
    let to_files = |v: &Value| -> Option<Files> {
        let obj = v.as_object()?;
        Some(obj.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect())
    };
    if data.get(CONFIG).is_some() {
        return to_files(&data).ok_or_else(|| ProjectError("Couldn't find project files inside this file.".into()));
    }
    let source = match data.get("source") {
        Some(Value::String(s)) => serde_json::from_str::<Value>(s).ok(),
        Some(v @ Value::Object(_)) => Some(v.clone()),
        _ => None,
    };
    let Some(mut files) = source.as_ref().and_then(to_files) else {
        return fail("Couldn't find project files inside this file.");
    };
    // The editor keeps the project's name in meta; pxt.json may not have it.
    if let (Some(name), Some(cfg_text)) = (data.pointer("/meta/name").and_then(Value::as_str), files.get(CONFIG)) {
        if let Ok(Value::Object(mut cfg)) = serde_json::from_str::<Value>(cfg_text) {
            if cfg.get("name").and_then(Value::as_str).is_none_or(str::is_empty) && !name.is_empty() {
                cfg.insert("name".into(), Value::String(name.to_string()));
                files.insert(CONFIG.into(), pretty(&Value::Object(cfg)));
            }
        }
    }
    Ok(files)
}

fn lzma_decompress(buf: &[u8]) -> Result<String, ProjectError> {
    let mut out = Vec::new();
    let opts = lzma_rs::decompress::Options { memlimit: Some(MAX_FILE as usize), ..Default::default() };
    lzma_rs::lzma_decompress_with_options(&mut Cursor::new(buf), &mut out, &opts)
        .or_else(|_| fail("Couldn't decompress the project inside this file."))?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

// ---------- firmware with embedded source (.uf2 / .elf / .hex) ----------

const SOURCE_MAGIC: [u8; 8] = [0x41, 0x14, 0x0e, 0x2f, 0xb8, 0x2f, 0xa2, 0xbb];

fn extract_firmware_source(buf: &[u8]) -> Result<Files, ProjectError> {
    let bin = if is_uf2(buf) {
        uf2_to_bin(buf)
    } else if buf.starts_with(b"\x7fELF") {
        Some(buf.to_vec())
    } else if buf.first() == Some(&b':') {
        hex_to_bin(&String::from_utf8_lossy(buf))
    } else {
        None
    };
    let Some((meta, text)) = bin.as_deref().and_then(find_embed) else {
        return fail("This firmware file doesn't include the game's source code.");
    };
    let mut hd: Map<String, Value> = match serde_json::from_slice(meta) {
        Ok(Value::Object(m)) => m,
        _ => return fail("The source embedded in this file is damaged."),
    };
    match hd.get("compression").and_then(Value::as_str) {
        Some("LZMA") => {
            let res = lzma_decompress(text)?;
            let header_size = hd.get("headerSize").or_else(|| hd.get("metaSize")).and_then(Value::as_u64).unwrap_or(0) as usize;
            let header_size = (0..=header_size.min(res.len())).rev().find(|&i| res.is_char_boundary(i)).unwrap_or(0);
            if let Ok(Value::Object(meta)) = serde_json::from_str::<Value>(&res[..header_size]) {
                hd.extend(meta);
            }
            files_from_hex_file(serde_json::json!({ "meta": hd, "source": &res[header_size..] }))
        }
        Some(other) if !other.is_empty() => fail(format!("Unsupported compression \"{other}\" in this file.")),
        _ => files_from_hex_file(serde_json::json!({ "meta": hd, "source": String::from_utf8_lossy(text) })),
    }
}

fn find_embed(bin: &[u8]) -> Option<(&[u8], &[u8])> {
    let mut from = 0;
    while let Some(off) = bin.get(from..)?.windows(8).position(|w| w == SOURCE_MAGIC) {
        let p = from + off;
        from = p + 1;
        let Some(head) = bin.get(p + 8..p + 14) else { break };
        let meta_len = u16::from_le_bytes([head[0], head[1]]) as usize;
        let text_len = u32::from_le_bytes([head[2], head[3], head[4], head[5]]) as usize;
        let start = p + 16;
        let end = start + meta_len + text_len;
        if end > bin.len() {
            continue;
        }
        return Some((&bin[start..start + meta_len], &bin[start + meta_len..end]));
    }
    None
}

/// Joins UF2 block payloads in address order, as pxt's `UF2.toBin` does.
fn uf2_to_bin(buf: &[u8]) -> Option<Vec<u8>> {
    let word = |b: &[u8], i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    let mut out = Vec::new();
    let mut cur: Option<u32> = None;
    for block in buf.chunks_exact(512) {
        if word(block, 0) != 0x0a32_4655 || word(block, 4) != 0x9e5d_5157 || word(block, 508) != 0x0ab1_6f30 {
            continue;
        }
        if word(block, 8) & 1 != 0 {
            continue; // not main flash
        }
        let addr = word(block, 12);
        let size = (word(block, 16) as usize).min(476);
        let next = *cur.get_or_insert(addr);
        let Some(padding) = addr.checked_sub(next).filter(|p| p % 4 == 0 && *p <= 1024 * 1024) else { continue };
        out.resize(out.len() + padding as usize, 0);
        out.extend_from_slice(&block[32..32 + size]);
        cur = Some(addr + size as u32);
    }
    (!out.is_empty()).then_some(out)
}

/// Intel HEX data records as one run of bytes: enough to find the 16-byte-aligned embed.
fn hex_to_bin(text: &str) -> Option<Vec<u8>> {
    static RECORD: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^:([0-9A-Fa-f]{2})[0-9A-Fa-f]{4}0[0Ee]([0-9A-Fa-f]*)[0-9A-Fa-f]{2}$").unwrap());
    let mut bytes = Vec::new();
    for line in text.lines() {
        // Record type 00 (data) or 0E (pxt's own source records).
        let Some(m) = RECORD.captures(line.trim_end()) else { continue };
        let n = usize::from_str_radix(&m[1], 16).unwrap_or(0);
        let data = &m[2];
        for i in 0..n {
            if let Some(b) = data.get(i * 2..i * 2 + 2).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                bytes.push(b);
            }
        }
    }
    (!bytes.is_empty()).then_some(bytes)
}

// ---------- sniffing ----------

fn is_zip(buf: &[u8]) -> bool {
    buf.starts_with(b"PK\x03\x04")
}
fn is_png(buf: &[u8]) -> bool {
    buf.starts_with(b"\x89PNG")
}
fn is_uf2(buf: &[u8]) -> bool {
    buf.len() >= 512 && buf.starts_with(&0x0a32_4655u32.to_le_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const MAIN: &str = "scene.setBackgroundColor(9)\n";

    fn project_json() -> String {
        serde_json::json!({
            "meta": { "name": "Saved game" },
            "source": serde_json::to_string(&serde_json::json!({
                "pxt.json": "{\"name\":\"\",\"dependencies\":{\"device\":\"*\"},\"files\":[\"main.ts\",\"gone.ts\"]}",
                "main.ts": MAIN
            })).unwrap()
        })
        .to_string()
    }

    fn lzma(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        lzma_rs::lzma_compress(&mut Cursor::new(data), &mut out).unwrap();
        out
    }

    #[test]
    fn lone_ts_file() {
        let p = read_bytes(MAIN.as_bytes(), "ts", "Space game").unwrap();
        assert_eq!(p.title, "Space game");
        assert_eq!(p.files["main.ts"], MAIN);
        let cfg: Value = serde_json::from_str(&p.files["pxt.json"]).unwrap();
        assert_eq!(cfg["files"], serde_json::json!(["main.ts"]));
        assert_eq!(cfg["dependencies"], serde_json::json!({ "device": "*" }));
    }

    #[test]
    fn mkcd_plain_and_lzma() {
        for buf in [project_json().into_bytes(), lzma(project_json().as_bytes())] {
            let p = read_bytes(&buf, "mkcd", "file").unwrap();
            // The name comes from meta; the missing file drops out of the list.
            assert_eq!(p.title, "Saved game");
            let cfg: Value = serde_json::from_str(&p.files["pxt.json"]).unwrap();
            assert_eq!(cfg["files"], serde_json::json!(["main.ts"]));
        }
    }

    #[test]
    fn zip_with_a_top_folder() {
        let mut buf = Vec::new();
        {
            let mut z = zip::ZipWriter::new(Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default();
            z.start_file("repo-main/pxt.json", opts).unwrap();
            z.write_all(br#"{"name":"From GitHub","files":["main.ts","assets.jres"]}"#).unwrap();
            z.start_file("repo-main/main.ts", opts).unwrap();
            z.write_all(MAIN.as_bytes()).unwrap();
            z.start_file("repo-main/assets.jres", opts).unwrap();
            z.write_all(b"{}").unwrap();
            z.start_file("repo-main/built/binary.js", opts).unwrap();
            z.write_all(b"junk").unwrap();
            z.finish().unwrap();
        }
        let p = read_bytes(&buf, "zip", "repo").unwrap();
        assert_eq!(p.title, "From GitHub");
        assert_eq!(p.files.keys().collect::<Vec<_>>(), ["assets.jres", "main.ts", "pxt.json"]);
    }

    #[test]
    fn folder_without_pxt_json() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("game.ts"), MAIN).unwrap();
        std::fs::write(dir.path().join("notes.txt"), "x").unwrap();
        let p = read_project(dir.path()).unwrap();
        assert_eq!(p.files["main.ts"], MAIN);
        assert!(!p.files.contains_key("notes.txt"));
    }

    #[test]
    fn folder_pxt_json_cannot_reach_outside() {
        let dir = tempfile::tempdir().unwrap();
        let inner = dir.path().join("p");
        std::fs::create_dir(&inner).unwrap();
        std::fs::write(dir.path().join("secret.ts"), "secret").unwrap();
        std::fs::write(inner.join("main.ts"), MAIN).unwrap();
        std::fs::write(inner.join("pxt.json"), r#"{"files":["main.ts","../secret.ts"]}"#).unwrap();
        let p = read_project(&inner).unwrap();
        assert!(p.files.values().all(|v| v != "secret"));
    }

    /// Hides a payload in a PNG the way the editor does (3 bits per channel, no added lines).
    fn editor_png(payload: &[u8]) -> Vec<u8> {
        let bpp = 3u32;
        let mut header = Vec::new();
        header.extend_from_slice(&IMAGE_MAGIC.to_le_bytes());
        header.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        header.extend_from_slice(&0u32.to_le_bytes());
        header.resize(IMAGE_HEADER_SIZE, 0);
        let data: Vec<u8> = header.into_iter().chain(payload.iter().copied()).collect();
        let bits_needed = data.len() * 8;
        let pixels = 1 + bits_needed.div_ceil(3 * bpp as usize) + 1;
        let (w, h) = (64usize, pixels.div_ceil(64));
        let mut rgba = vec![0x80u8; w * h * 4];
        for a in rgba.iter_mut().skip(3).step_by(4) {
            *a = 255;
        }
        // First pixel: bpp in the low bit of R, G, B.
        rgba[0] = (rgba[0] & !1) | (bpp & 1) as u8;
        rgba[1] = (rgba[1] & !1) | ((bpp >> 1) & 1) as u8;
        rgba[2] = (rgba[2] & !1) | ((bpp >> 2) & 1) as u8;
        let mask = (1u8 << bpp) - 1;
        let (mut ptr, mut acc, mut nbits) = (4usize, 0u32, 0u32);
        let mut bytes = data.iter();
        loop {
            if nbits < bpp {
                match bytes.next() {
                    Some(&b) => {
                        acc |= (b as u32) << nbits;
                        nbits += 8;
                    }
                    None if nbits == 0 => break,
                    None => nbits = bpp,
                }
            }
            rgba[ptr] = (rgba[ptr] & !mask) | (acc as u8 & mask);
            acc >>= bpp;
            nbits -= bpp;
            ptr += 1;
            if ptr & 3 == 3 {
                ptr += 1;
            }
        }
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, w as u32, h as u32);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&rgba).unwrap();
        }
        out
    }

    #[test]
    fn png_saved_from_the_editor() {
        let png = editor_png(&lzma(project_json().as_bytes()));
        let p = read_bytes(&png, "png", "picture").unwrap();
        assert_eq!(p.title, "Saved game");
        assert_eq!(p.files["main.ts"], MAIN);
        assert_eq!(p.thumbnail.as_deref(), Some(&png[..]));
    }

    #[test]
    fn plain_png_is_refused() {
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, 4, 4);
            enc.set_color(png::ColorType::Rgba);
            enc.write_header().unwrap().write_image_data(&[0u8; 64]).unwrap();
        }
        assert!(read_bytes(&out, "png", "x").is_err());
    }

    #[test]
    fn uf2_with_embedded_source() {
        // pxt's layout: LZMA of (header JSON, then the files map JSON), headerSize = header length.
        let header = r#"{"name":"From the board"}"#;
        let files = serde_json::json!({ "pxt.json": "{\"files\":[\"main.ts\"]}", "main.ts": MAIN }).to_string();
        let meta = format!(r#"{{"compression":"LZMA","headerSize":{}}}"#, header.len()).into_bytes();
        let text = lzma(format!("{header}{files}").as_bytes());
        let mut bin = vec![0u8; 64];
        bin.extend_from_slice(&SOURCE_MAGIC);
        bin.extend_from_slice(&(meta.len() as u16).to_le_bytes());
        bin.extend_from_slice(&(text.len() as u32).to_le_bytes());
        bin.extend_from_slice(&[0, 0]);
        bin.extend_from_slice(&meta);
        bin.extend_from_slice(&text);
        let mut uf2 = Vec::new();
        for (i, chunk) in bin.chunks(256).enumerate() {
            let mut block = vec![0u8; 512];
            block[0..4].copy_from_slice(&0x0a32_4655u32.to_le_bytes());
            block[4..8].copy_from_slice(&0x9e5d_5157u32.to_le_bytes());
            block[12..16].copy_from_slice(&(0x2000u32 + i as u32 * 256).to_le_bytes());
            block[16..20].copy_from_slice(&(chunk.len() as u32).to_le_bytes());
            block[32..32 + chunk.len()].copy_from_slice(chunk);
            block[508..512].copy_from_slice(&0x0ab1_6f30u32.to_le_bytes());
            uf2.extend(block);
        }
        let p = read_bytes(&uf2, "uf2", "firmware").unwrap();
        assert_eq!(p.files["main.ts"], MAIN);
        assert_eq!(p.title, "From the board");
        // Firmware without the source block (e.g. "don't embed source" in the editor).
        let mut stripped = uf2.clone();
        stripped[32 + 64..32 + 72].fill(0);
        assert!(read_bytes(&stripped, "uf2", "x").is_err());
    }

    #[test]
    fn unknown_file() {
        assert!(read_bytes(b"hello", "txt", "notes").is_err());
    }
}
