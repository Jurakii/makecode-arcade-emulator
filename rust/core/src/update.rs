//! Updates for 1.3 and later, from GitHub Releases.
//!
//! Works like 1.2.6's bridge (`desktop/bridge.js`), and reads the same release:
//! 1. the newest published, non-prerelease release newer than this version;
//! 2. its Windows installer, named by `arcade-player-bridge.json` in the release, or else the
//!    first `*setup*.exe`;
//! 3. downloaded and checked against the SHA-256 from the manifest or GitHub's asset digest
//!    (no hash, no install);
//! 4. on "Restart to update", or the next normal close, a script waits for this app to exit,
//!    runs the installer silently and starts the app again.
//!
//! No signing key is involved: the trust is in this repository's releases on GitHub, as it was
//! for 1.2's electron-updater. `ARCADE_UPDATE_FEED=<url>` reads the release list from that URL
//! instead of the GitHub API, for testing.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub const REPO: &str = "Jurakii/makecode-arcade-emulator";
pub const MANIFEST_ASSET: &str = "arcade-player-bridge.json";

pub fn releases_url() -> String {
    std::env::var("ARCADE_UPDATE_FEED").unwrap_or_else(|_| format!("https://api.github.com/repos/{REPO}/releases?per_page=30"))
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Release {
    #[serde(default)]
    pub tag_name: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub assets: Vec<Asset>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Asset {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub digest: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Manifest {
    #[serde(default)]
    pub windows: WindowsManifest,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct WindowsManifest {
    pub installer: Option<String>,
    pub sha256: Option<String>,
    pub args: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub version: String,
    pub page_url: String,
    pub file_name: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
    pub args: Vec<String>,
}

/// What the shell page shows (the shape of 1.2's updater state).
#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct State {
    /// disabled, idle, checking, current, downloading, ready, error
    pub status: String,
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub percent: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

// ---------- versions ----------

/// (major, minor, patch, prerelease) from "1.2.3", "v1.2.3" or "1.2.3-beta.1".
pub fn parse_version(v: &str) -> Option<(u64, u64, u64, String)> {
    let v = v.trim().trim_start_matches(['v', 'V']);
    let (core, pre) = match v.split_once('-') {
        Some((c, p)) if !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') => (c, p.to_string()),
        Some(_) => return None,
        None => (v, String::new()),
    };
    let mut parts = core.split('.');
    let mut num = || parts.next().filter(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))?.parse::<u64>().ok();
    let out = (num()?, num()?, num()?, pre);
    parts.next().is_none().then_some(out)
}

/// Plain semver order; any prerelease sorts below its release.
pub fn compare_versions(a: &str, b: &str) -> Option<std::cmp::Ordering> {
    let (x, y) = (parse_version(a)?, parse_version(b)?);
    let ord = (x.0, x.1, x.2).cmp(&(y.0, y.1, y.2)).then_with(|| match (x.3.is_empty(), y.3.is_empty()) {
        (true, true) => std::cmp::Ordering::Equal,
        (true, false) => std::cmp::Ordering::Greater,
        (false, true) => std::cmp::Ordering::Less,
        (false, false) => x.3.cmp(&y.3),
    });
    Some(ord)
}

/// The newest published, non-prerelease release newer than `current`.
pub fn newer_release<'a>(releases: &'a [Release], current: &str) -> Option<(String, &'a Release)> {
    let mut best: Option<(String, &Release)> = None;
    for r in releases.iter().filter(|r| !r.draft && !r.prerelease) {
        let Some((a, b, c, pre)) = parse_version(&r.tag_name) else { continue };
        if !pre.is_empty() {
            continue;
        }
        let v = format!("{a}.{b}.{c}");
        if compare_versions(&v, current) != Some(std::cmp::Ordering::Greater) {
            continue;
        }
        if best.as_ref().is_none_or(|(bv, _)| compare_versions(&v, bv) == Some(std::cmp::Ordering::Greater)) {
            best = Some((v, r));
        }
    }
    best
}

fn sha256_from_digest(d: Option<&str>) -> Option<String> {
    let hex = d?.strip_prefix("sha256:")?;
    (hex.len() == 64 && hex.chars().all(|c| c.is_ascii_hexdigit())).then(|| hex.to_ascii_lowercase())
}

fn safe_file_name(n: &str) -> bool {
    let mut chars = n.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && n.len() <= 150
        && n.chars().all(|c| c.is_ascii_alphanumeric() || "._ -".contains(c))
        && n.to_ascii_lowercase().ends_with(".exe")
}

/// Text that goes into the .cmd script: nothing cmd treats specially.
fn safe_cmd_text(s: &str) -> bool {
    !s.is_empty() && s.len() < 500 && !s.chars().any(|c| "\"&|<>^%\r\n".contains(c))
}

/// Picks the installer from a release and its (optional) manifest.
pub fn plan_install(version: &str, release: &Release, manifest: Option<&Manifest>) -> Result<Plan, String> {
    let win = manifest.map(|m| m.windows.clone()).unwrap_or_default();
    let asset = match &win.installer {
        Some(name) => release.assets.iter().find(|a| &a.name == name).ok_or(format!("The release lists {name}, but that file isn't in it."))?,
        None => release
            .assets
            .iter()
            .find(|a| {
                let n = a.name.to_ascii_lowercase();
                n.contains("setup") && n.ends_with(".exe")
            })
            .ok_or("The release has no Windows installer.")?,
    };
    if !safe_file_name(&asset.name) {
        return Err(format!("Unexpected installer name: {}", asset.name));
    }
    let sha256 = win
        .sha256
        .filter(|h| h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit()))
        .map(|h| h.to_ascii_lowercase())
        .or_else(|| sha256_from_digest(asset.digest.as_deref()))
        .ok_or("The release gives no SHA-256 for the installer, so it won't be installed.")?;
    let args = win.args.unwrap_or_else(|| vec!["/S".into()]);
    if !args.iter().all(|a| safe_cmd_text(a)) {
        return Err("The release's installer arguments aren't usable.".into());
    }
    Ok(Plan {
        version: version.to_string(),
        page_url: release.html_url.clone(),
        file_name: asset.name.clone(),
        url: asset.browser_download_url.clone(),
        size: asset.size,
        sha256,
        args,
    })
}

/// The .cmd run after the app exits: wait for it, install silently, start it again. If the
/// silent install fails, the installer opens with its normal window instead.
pub fn install_script(pid: u32, installer: &Path, args: &[String], relaunch: &Path) -> Result<String, String> {
    let installer = installer.to_string_lossy();
    let relaunch = relaunch.to_string_lossy();
    if !safe_cmd_text(&installer) || !safe_cmd_text(&relaunch) {
        return Err("The update's folder has characters the installer script can't use.".into());
    }
    let lines = [
        "@echo off".to_string(),
        "setlocal".into(),
        "rem Written by Arcade Player to install an update.".into(),
        ":wait".into(),
        format!("tasklist /FI \"PID eq {pid}\" 2>nul | find \"{pid}\" >nul && (ping -n 2 127.0.0.1 >nul & goto wait)"),
        format!("start \"\" /wait \"{installer}\" {}", args.join(" ")),
        "if errorlevel 1 goto manual".into(),
        format!("if exist \"{relaunch}\" start \"\" \"{relaunch}\""),
        "exit /b 0".into(),
        ":manual".into(),
        format!("start \"\" \"{installer}\""),
        "exit /b 1".into(),
    ];
    Ok(lines.join("\r\n") + "\r\n")
}

// ---------- network ----------

pub async fn fetch_releases(client: &reqwest::Client) -> Result<Vec<Release>, String> {
    fetch_json(client, &releases_url()).await
}

pub async fn fetch_json<T: for<'de> Deserialize<'de>>(client: &reqwest::Client, url: &str) -> Result<T, String> {
    let res = client
        .get(url)
        .header("accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("Couldn't reach GitHub: {e}"))?;
    if !res.status().is_success() {
        return Err(format!("GitHub returned {}", res.status()));
    }
    res.json().await.map_err(|e| format!("Unexpected answer from GitHub: {e}"))
}

/// Downloads to `file`, hashing as it goes. A file that doesn't match is deleted.
pub async fn download_verified(
    client: &reqwest::Client,
    plan: &Plan,
    file: &Path,
    mut progress: impl FnMut(u8),
) -> Result<(), String> {
    use tokio::io::AsyncWriteExt;
    let mut res = client
        .get(&plan.url)
        .timeout(std::time::Duration::from_secs(30 * 60))
        .send()
        .await
        .map_err(|e| format!("Download failed: {e}"))?;
    if !res.status().is_success() {
        return Err(format!("Download failed ({})", res.status()));
    }
    let total = res.content_length().unwrap_or(plan.size);
    let part: PathBuf = file.with_extension("part");
    let mut out = tokio::fs::File::create(&part).await.map_err(|e| e.to_string())?;
    let mut hash = Sha256::new();
    let mut got = 0u64;
    let result: Result<(), String> = async {
        while let Some(chunk) = res.chunk().await.map_err(|e| format!("Download failed: {e}"))? {
            hash.update(&chunk);
            got += chunk.len() as u64;
            out.write_all(&chunk).await.map_err(|e| e.to_string())?;
            if let Some(pct) = (got * 100).checked_div(total) {
                progress(pct.min(100) as u8);
            }
        }
        out.flush().await.map_err(|e| e.to_string())
    }
    .await;
    drop(out);
    if let Err(e) = result {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(e);
    }
    if hex::encode(hash.finalize()) != plan.sha256 {
        let _ = tokio::fs::remove_file(&part).await;
        return Err("The downloaded installer doesn't match the release's SHA-256.".into());
    }
    tokio::fs::rename(&part, file).await.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering::*;

    fn release(tag: &str, assets: &[(&str, Option<&str>)]) -> Release {
        Release {
            tag_name: tag.into(),
            html_url: format!("https://github.com/{REPO}/releases/tag/{tag}"),
            assets: assets
                .iter()
                .map(|(n, d)| Asset { name: n.to_string(), browser_download_url: format!("https://dl/{n}"), size: 10, digest: d.map(str::to_string) })
                .collect(),
            ..Default::default()
        }
    }

    const HASH: &str = "sha256:ABCDEF0123456789abcdef0123456789abcdef0123456789abcdef0123456789";

    #[test]
    fn versions() {
        assert_eq!(compare_versions("1.3.0", "1.2.6"), Some(Greater));
        assert_eq!(compare_versions("v1.3.0", "1.3.0"), Some(Equal));
        assert_eq!(compare_versions("1.3.0-beta", "1.3.0"), Some(Less));
        assert_eq!(compare_versions("1.10.0", "1.9.9"), Some(Greater));
        assert_eq!(parse_version("1.3"), None);
        assert_eq!(parse_version("1.3.0.1"), None);
    }

    #[test]
    fn picks_the_newest_published_release() {
        let mut beta = release("v1.5.0-beta", &[]);
        beta.prerelease = true;
        let mut draft = release("v1.6.0", &[]);
        draft.draft = true;
        let list = vec![release("v1.2.6", &[]), release("v1.3.1", &[]), release("v1.4.0", &[]), beta, draft, release("junk", &[])];
        assert_eq!(newer_release(&list, "1.3.0").map(|(v, _)| v), Some("1.4.0".into()));
        assert!(newer_release(&list, "1.4.0").is_none());
    }

    #[test]
    fn installer_choice_and_hash() {
        let r = release("v1.3.1", &[("Arcade-Player-Portable-1.2.6.exe", Some(HASH)), ("Arcade-Player-Setup-1.3.1.exe", Some(HASH))]);
        let p = plan_install("1.3.1", &r, None).unwrap();
        assert_eq!(p.file_name, "Arcade-Player-Setup-1.3.1.exe");
        assert_eq!(p.sha256, HASH[7..].to_ascii_lowercase());
        assert_eq!(p.args, ["/S"]);

        let no_hash = release("v1.3.1", &[("Arcade-Player-Setup-1.3.1.exe", None)]);
        assert!(plan_install("1.3.1", &no_hash, None).is_err());
        assert!(plan_install("1.3.1", &release("v1.3.1", &[]), None).is_err());

        let m: Manifest = serde_json::from_str(r#"{"windows":{"installer":"other.exe","args":["/S"]}}"#).unwrap();
        assert!(plan_install("1.3.1", &r, Some(&m)).unwrap_err().contains("other.exe"));
        let bad: Manifest = serde_json::from_str(r#"{"windows":{"args":["/S & calc"]}}"#).unwrap();
        assert!(plan_install("1.3.1", &r, Some(&bad)).is_err());
        let weird = release("v1.3.1", &[("setup\"&calc.exe", Some(HASH))]);
        assert!(plan_install("1.3.1", &weird, None).is_err());
    }

    #[test]
    fn script() {
        let s = install_script(42, Path::new(r"C:\Temp\u\Arcade-Player-Setup-1.3.1.exe"), &["/S".into()], Path::new(r"C:\Apps\Arcade Player\arcade-player.exe")).unwrap();
        assert!(s.contains("PID eq 42"));
        assert!(s.contains(r#"start "" /wait "C:\Temp\u\Arcade-Player-Setup-1.3.1.exe" /S"#));
        assert!(s.contains(r#"start "" "C:\Apps\Arcade Player\arcade-player.exe""#));
        assert!(install_script(1, Path::new(r"C:\a&b\x.exe"), &[], Path::new("y")).is_err());
    }

    #[tokio::test]
    async fn download_checks_the_hash() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let (mut s, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf).await;
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 5\r\nconnection: close\r\n\r\nhello").await;
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("setup.exe");
        let client = reqwest::Client::new();
        let mut plan = Plan {
            version: "1.3.1".into(),
            page_url: String::new(),
            file_name: "setup.exe".into(),
            url: format!("http://127.0.0.1:{port}/setup.exe"),
            size: 5,
            sha256: hex::encode(Sha256::digest(b"hello")),
            args: vec![],
        };
        let mut last = 0;
        download_verified(&client, &plan, &file, |p| last = p).await.unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"hello");
        assert_eq!(last, 100);
        std::fs::remove_file(&file).unwrap();
        plan.sha256 = "0".repeat(64);
        assert!(download_verified(&client, &plan, &file, |_| {}).await.is_err());
        assert!(!file.exists() && !file.with_extension("part").exists());
    }
}
