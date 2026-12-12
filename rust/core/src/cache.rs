//! Disk cache for MakeCode requests, so a game played once keeps working offline.
//!
//! Same layout as 1.2's cache.js, so its saved games keep working after the update: each
//! response is `<sha1(url)>.bin` (body) plus `<sha1(url)>.json` (`{url, headers, savedAt}`), stored
//! under both the full URL and the URL without its query string.

use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use std::fs;
use std::path::PathBuf;

/// Headers that describe the wire encoding, not the stored body.
const DROP_HEADERS: [&str; 5] = ["content-encoding", "content-length", "transfer-encoding", "set-cookie", "connection"];

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Meta {
    url: String,
    headers: serde_json::Map<String, serde_json::Value>,
    #[serde(default)]
    saved_at: String,
}

#[derive(Clone, Debug)]
pub struct Cached {
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct RequestCache {
    dir: PathBuf,
}

pub fn key_for(url: &str) -> String {
    hex::encode(Sha1::digest(url.as_bytes()))
}

pub fn strip_query(url: &str) -> &str {
    url.split_once('?').map_or(url, |(base, _)| base)
}

impl RequestCache {
    pub fn new(dir: impl Into<PathBuf>) -> std::io::Result<Self> {
        let dir = dir.into();
        fs::create_dir_all(&dir)?;
        Ok(Self { dir })
    }

    fn keys(url: &str) -> Vec<String> {
        let mut keys = vec![key_for(url)];
        let bare = key_for(strip_query(url));
        if bare != keys[0] {
            keys.push(bare);
        }
        keys
    }

    /// Exact URL first, then without the query: the runner adds cache-busting parameters
    /// such as `?cdn=<date>`, which would otherwise miss offline.
    pub fn read(&self, url: &str) -> Option<Cached> {
        for key in Self::keys(url) {
            let meta = fs::read_to_string(self.dir.join(format!("{key}.json"))).ok();
            let body = fs::read(self.dir.join(format!("{key}.bin"))).ok();
            if let (Some(meta), Some(body)) = (meta, body) {
                let Ok(meta) = serde_json::from_str::<Meta>(&meta) else { continue };
                let headers = meta
                    .headers
                    .into_iter()
                    .filter_map(|(k, v)| v.as_str().map(|v| (k, v.to_string())))
                    .collect();
                return Some(Cached { headers, body });
            }
        }
        None
    }

    pub fn has(&self, url: &str) -> bool {
        Self::keys(url).iter().any(|k| self.dir.join(format!("{k}.bin")).exists())
    }

    pub fn write(&self, url: &str, headers: &[(String, String)], body: &[u8]) {
        let headers: serde_json::Map<_, _> = headers
            .iter()
            .filter(|(k, _)| !DROP_HEADERS.contains(&k.to_ascii_lowercase().as_str()))
            .map(|(k, v)| (k.to_ascii_lowercase(), serde_json::Value::String(v.clone())))
            .collect();
        let meta = Meta { url: url.to_string(), headers, saved_at: chrono::Utc::now().to_rfc3339() };
        let Ok(meta) = serde_json::to_string(&meta) else { return };
        for key in Self::keys(url) {
            // Body first: a .json without its .bin reads as a miss, never as a broken hit.
            let tmp = self.dir.join(format!("{key}.bin.tmp"));
            let ok = fs::write(&tmp, body).and_then(|_| fs::rename(&tmp, self.dir.join(format!("{key}.bin"))));
            if let Err(e) = ok.and_then(|_| fs::write(self.dir.join(format!("{key}.json")), &meta)) {
                log::warn!("cache write failed for {url}: {e}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_match_cache_js() {
        // sha1("https://arcade.makecode.com/") as cache.js computes it.
        assert_eq!(key_for("https://arcade.makecode.com/"), hex::encode(Sha1::digest(b"https://arcade.makecode.com/")));
        assert_eq!(strip_query("https://a/b?c=1"), "https://a/b");
    }

    #[test]
    fn round_trip_and_query_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let cache = RequestCache::new(dir.path()).unwrap();
        let headers = vec![("Content-Type".into(), "text/html".into()), ("Content-Length".into(), "3".into())];
        cache.write("https://arcade.makecode.com/---run?cdn=1", &headers, b"abc");
        let hit = cache.read("https://arcade.makecode.com/---run?cdn=2").unwrap();
        assert_eq!(hit.body, b"abc");
        assert_eq!(hit.headers, vec![("content-type".to_string(), "text/html".to_string())]);
        assert!(cache.has("https://arcade.makecode.com/---run"));
        assert!(cache.read("https://arcade.makecode.com/other").is_none());
    }

    #[test]
    fn reads_a_cache_js_entry() {
        let dir = tempfile::tempdir().unwrap();
        let url = "https://cdn.makecode.com/blob/x";
        let key = key_for(url);
        fs::write(dir.path().join(format!("{key}.bin")), b"body").unwrap();
        fs::write(
            dir.path().join(format!("{key}.json")),
            format!(r#"{{"url":"{url}","headers":{{"content-type":"text/javascript"}},"savedAt":"2026-01-01T00:00:00.000Z"}}"#),
        )
        .unwrap();
        let cache = RequestCache::new(dir.path()).unwrap();
        assert_eq!(cache.read(url).unwrap().body, b"body");
    }
}
