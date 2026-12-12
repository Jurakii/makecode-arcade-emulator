//! UI themes: folders holding a `theme.json` and the pixel-art images it names.
//!
//! Themes ship with the app (`themes/` next to the executable) and can also be added by
//! dropping a folder into `<data folder>/themes/`. A theme there with the same id as a built-in
//! one replaces it. The format is described in rust/themes/README.md.

use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ThemeInfo {
    pub id: String,
    pub name: String,
    pub author: String,
    pub builtin: bool,
}

#[derive(Deserialize)]
struct Header {
    #[serde(default)]
    name: String,
    #[serde(default)]
    author: String,
}

/// Theme ids are folder names: letters, digits, `-` and `_`.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Every theme found, built-in ones first, sorted by name within each group.
/// `roots` is a list of (folder, builtin), lowest priority first.
pub fn list(roots: &[(PathBuf, bool)]) -> Vec<ThemeInfo> {
    let mut found: Vec<ThemeInfo> = Vec::new();
    for (root, builtin) in roots {
        let Ok(entries) = std::fs::read_dir(root) else { continue };
        for entry in entries.flatten() {
            let id = entry.file_name().to_string_lossy().to_string();
            if !valid_id(&id) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(entry.path().join("theme.json")) else { continue };
            let Ok(h) = serde_json::from_str::<Header>(&text) else { continue };
            let info = ThemeInfo { name: if h.name.is_empty() { id.clone() } else { h.name }, id, author: h.author, builtin: *builtin };
            found.retain(|t| t.id != info.id);
            found.push(info);
        }
    }
    found.sort_by(|a, b| b.builtin.cmp(&a.builtin).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    found
}

/// The file `rel` inside theme `id`, from the highest-priority root that has the theme.
/// Refuses anything that would leave the theme's folder.
pub fn resolve(roots: &[(PathBuf, bool)], id: &str, rel: &str) -> Option<PathBuf> {
    if !valid_id(id) {
        return None;
    }
    let rel = Path::new(rel);
    if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
        return None;
    }
    roots.iter().rev().map(|(root, _)| root.join(id)).find(|d| d.join("theme.json").is_file()).map(|d| d.join(rel)).filter(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_and_resolves() {
        let tmp = tempfile::tempdir().unwrap();
        let builtin = tmp.path().join("builtin");
        let user = tmp.path().join("user");
        for (root, id, name) in [(&builtin, "night", "Night"), (&builtin, "day", "Day"), (&user, "day", "My day"), (&user, "wood", "")] {
            std::fs::create_dir_all(root.join(id)).unwrap();
            std::fs::write(root.join(id).join("theme.json"), format!(r#"{{"name":"{name}"}}"#)).unwrap();
            std::fs::write(root.join(id).join("panel.png"), b"png").unwrap();
        }
        std::fs::create_dir_all(builtin.join("bad id")).unwrap();
        std::fs::create_dir_all(builtin.join("empty")).unwrap();
        let roots = vec![(builtin.clone(), true), (user.clone(), false)];
        let names: Vec<_> = list(&roots).into_iter().map(|t| (t.id, t.name, t.builtin)).collect();
        assert_eq!(
            names,
            vec![("night".into(), "Night".into(), true), ("day".into(), "My day".into(), false), ("wood".into(), "wood".into(), false)]
        );
        assert_eq!(resolve(&roots, "day", "panel.png"), Some(user.join("day/panel.png")));
        assert_eq!(resolve(&roots, "night", "panel.png"), Some(builtin.join("night/panel.png")));
        assert_eq!(resolve(&roots, "night", "../day/panel.png"), None);
        assert_eq!(resolve(&roots, "night", "/etc/passwd"), None);
        assert_eq!(resolve(&roots, "..", "x"), None);
        assert_eq!(resolve(&roots, "night", "missing.png"), None);
    }
}
