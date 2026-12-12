//! The data folder: settings, library and controls, stored as JSON files.
//!
//! 1.3 uses the same folder and file formats as 1.2 (`%APPDATA%\arcade-desktop-player`), so an
//! update keeps every game, binding and setting. Keys this version doesn't know are kept as-is.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The data folder: `ARCADE_PLAYER_DATA`, or `arcade-desktop-player` in the roaming app data
/// folder (`%APPDATA%` on Windows, `~/.config` on Linux), the same place 1.2 used.
pub fn default_data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("ARCADE_PLAYER_DATA") {
        let p = PathBuf::from(dir);
        return std::path::absolute(&p).unwrap_or(p);
    }
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("arcade-desktop-player")
}

fn default_true() -> bool {
    true
}
fn default_theme() -> String {
    "flat-blue".into()
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    #[serde(default)]
    pub start_with_windows: bool,
    #[serde(default)]
    pub start_fullscreen: bool,
    #[serde(default)]
    pub hide_tips: bool,
    #[serde(default = "default_true")]
    pub save_missing_on_start: bool,
    #[serde(default = "default_true")]
    pub auto_update: bool,
    #[serde(default)]
    pub verbose: bool,
    /// New in 1.3: redownload every game shortly after start, to pick up changes.
    #[serde(default)]
    pub redownload_on_start: bool,
    /// New in 1.3: the UI theme's id (a folder name under themes/).
    #[serde(default = "default_theme")]
    pub theme: String,
    /// Settings from other versions, kept so going back to them loses nothing.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for Settings {
    fn default() -> Self {
        serde_json::from_value(Value::Object(Map::new())).expect("defaults")
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Game {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub long_id: Option<String>,
    /// "local" for a game added from a file; absent for a shared game.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_played_at: Option<String>,
    /// New in 1.3: when a redownload last reached MakeCode for this game.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refreshed_at: Option<String>,
    /// New in 1.3: set when MakeCode no longer has the game. The game and its saved files stay;
    /// it keeps playing from the offline copy. Cleared if the game comes back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing_since: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Game {
    pub fn is_local(&self) -> bool {
        self.kind.as_deref() == Some("local")
    }
}

/// Reads and writes the JSON files in one data folder.
#[derive(Clone, Debug)]
pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn open(dir: impl Into<PathBuf>) -> io::Result<Self> {
        let dir = dir.into();
        fs::create_dir_all(&dir)?;
        Ok(Self { dir })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn read<T: for<'de> Deserialize<'de>>(&self, name: &str) -> Option<T> {
        let text = fs::read_to_string(self.dir.join(name)).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// Writes through a temporary file, so a crash mid-write can't leave half a library.
    fn write<T: Serialize>(&self, name: &str, value: &T) -> io::Result<()> {
        let text = serde_json::to_string_pretty(value).map_err(io::Error::other)?;
        let tmp = self.dir.join(format!("{name}.tmp"));
        fs::write(&tmp, text)?;
        fs::rename(&tmp, self.dir.join(name))
    }

    pub fn settings(&self) -> Settings {
        self.read("settings.json").unwrap_or_default()
    }

    /// Applies a partial update (camelCase keys, as the UI sends them) and saves.
    pub fn update_settings(&self, patch: &Map<String, Value>) -> io::Result<Settings> {
        let mut current = serde_json::to_value(self.settings()).map_err(io::Error::other)?;
        if let Value::Object(map) = &mut current {
            for (k, v) in patch {
                map.insert(k.clone(), v.clone());
            }
        }
        let next: Settings = serde_json::from_value(current).map_err(io::Error::other)?;
        self.write("settings.json", &next)?;
        Ok(next)
    }

    pub fn library(&self) -> Vec<Game> {
        self.read("library.json").unwrap_or_default()
    }

    pub fn save_library(&self, games: &[Game]) -> io::Result<()> {
        self.write("library.json", &games)
    }

    /// Changes one game in place. Returns false if it isn't in the library.
    pub fn update_game(&self, id: &str, f: impl FnOnce(&mut Game)) -> io::Result<bool> {
        let mut games = self.library();
        let Some(game) = games.iter_mut().find(|g| g.id == id) else { return Ok(false) };
        f(game);
        self.save_library(&games)?;
        Ok(true)
    }

    pub fn controls(&self) -> Value {
        self.read("controls.json").unwrap_or(Value::Null)
    }

    pub fn save_controls(&self, value: &Value) -> io::Result<()> {
        self.write("controls.json", value)
    }

    pub fn local_snapshot(&self, id: &str, ext: &str) -> PathBuf {
        self.dir.join("local-projects").join(format!("{id}{ext}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_12_files_and_keeps_unknown_keys() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("settings.json"), r#"{"autoUpdate":false,"verbose":true,"futureThing":7}"#).unwrap();
        fs::write(
            dir.path().join("library.json"),
            r#"[{"id":"_abc12345","longId":"1-2","title":"Game","description":"","addedAt":"x","cachedAt":"y","color":"red"}]"#,
        )
        .unwrap();
        let store = Store::open(dir.path()).unwrap();
        let s = store.settings();
        assert!(!s.auto_update && s.verbose && s.save_missing_on_start && !s.redownload_on_start);
        assert_eq!(s.theme, "flat-blue");
        let mut patch = Map::new();
        patch.insert("theme".into(), "day".into());
        let s = store.update_settings(&patch).unwrap();
        assert_eq!(s.theme, "day");
        assert_eq!(s.extra["futureThing"], 7);
        let raw: Value = serde_json::from_str(&fs::read_to_string(dir.path().join("settings.json")).unwrap()).unwrap();
        assert_eq!(raw["futureThing"], 7);
        assert_eq!(raw["autoUpdate"], false);

        assert!(store.update_game("_abc12345", |g| g.missing_since = Some("now".into())).unwrap());
        let raw: Value = serde_json::from_str(&fs::read_to_string(dir.path().join("library.json")).unwrap()).unwrap();
        assert_eq!(raw[0]["color"], "red");
        assert_eq!(raw[0]["longId"], "1-2");
        assert_eq!(raw[0]["missingSince"], "now");
        assert!(raw[0].get("kind").is_none());
    }
}
