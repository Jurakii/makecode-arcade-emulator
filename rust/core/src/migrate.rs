//! Taking over from 1.2 (the Electron app).
//!
//! 1.3 reads 1.2's data folder in place, so the library, controls, settings and offline cache
//! need no copying. What's left is removing 1.2 itself. Version 1.2.6 leaves
//! `migrate-to-1.3.json` in the data folder when it installs 1.3 (see desktop/bridge.js and
//! desktop/UPDATING-TO-1.3.md); it names 1.2's uninstaller.

use serde::Deserialize;
use std::path::{Path, PathBuf};

pub const HANDOFF_FILE: &str = "migrate-to-1.3.json";

#[derive(Clone, Debug, Deserialize)]
pub struct Handoff {
    pub schema: u32,
    #[serde(default)]
    pub install: Install,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Install {
    #[serde(default)]
    pub portable: bool,
    #[serde(default)]
    pub dir: Option<PathBuf>,
    #[serde(default)]
    pub uninstaller: Option<PathBuf>,
    #[serde(default)]
    pub uninstall_args: Vec<String>,
}

/// What to do about the old install.
#[derive(Clone, Debug, PartialEq)]
pub enum Plan {
    /// Run this uninstaller with these arguments.
    Uninstall { exe: PathBuf, args: Vec<String> },
    /// Nothing to remove (portable copy, uninstaller already gone, or 1.3 lives in the same
    /// folder, where 1.2's uninstaller would delete 1.3's own files).
    Nothing,
}

pub fn read_handoff(data_dir: &Path) -> Option<Handoff> {
    let text = std::fs::read_to_string(data_dir.join(HANDOFF_FILE)).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn plan(handoff: &Handoff, current_exe: &Path) -> Plan {
    let i = &handoff.install;
    if handoff.schema != 1 || i.portable {
        return Plan::Nothing;
    }
    let Some(exe) = i.uninstaller.clone() else { return Plan::Nothing };
    if !exe.is_file() {
        return Plan::Nothing;
    }
    let same_dir = match (i.dir.as_deref(), current_exe.parent()) {
        (Some(old), Some(new)) => same_path(old, new) || new.starts_with(old),
        _ => true, // unknown: don't risk it
    };
    if same_dir {
        return Plan::Nothing;
    }
    // Only the documented silent switch; anything else in the file is ignored.
    let args = if i.uninstall_args.iter().all(|a| a == "/S") { i.uninstall_args.clone() } else { vec!["/S".into()] };
    Plan::Uninstall { exe, args }
}

fn same_path(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy()),
    }
}

/// Marks the hand-over done, so it runs once. The file is kept, renamed, as a record.
pub fn finish(data_dir: &Path) {
    let _ = std::fs::rename(data_dir.join(HANDOFF_FILE), data_dir.join("migrate-to-1.3.done.json"));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn handoff(dir: &Path, uninstaller: &Path) -> Handoff {
        serde_json::from_value(serde_json::json!({
            "schema": 1,
            "install": { "portable": false, "dir": dir, "uninstaller": uninstaller, "uninstallArgs": ["/S"] }
        }))
        .unwrap()
    }

    #[test]
    fn plans() {
        let tmp = tempfile::tempdir().unwrap();
        let old = tmp.path().join("old");
        std::fs::create_dir_all(&old).unwrap();
        let un = old.join("Uninstall Arcade Player.exe");
        std::fs::write(&un, b"").unwrap();
        let new_exe = tmp.path().join("new").join("arcade-player.exe");
        assert_eq!(plan(&handoff(&old, &un), &new_exe), Plan::Uninstall { exe: un.clone(), args: vec!["/S".into()] });
        // Installed into the same folder: leave the uninstaller alone.
        assert_eq!(plan(&handoff(&old, &un), &old.join("arcade-player.exe")), Plan::Nothing);
        // Uninstaller gone.
        assert_eq!(plan(&handoff(&old, &old.join("nope.exe")), &new_exe), Plan::Nothing);
        // Portable.
        let mut h = handoff(&old, &un);
        h.install.portable = true;
        assert_eq!(plan(&h, &new_exe), Plan::Nothing);
        // Odd arguments are replaced by /S.
        let mut h = handoff(&old, &un);
        h.install.uninstall_args = vec!["/S".into(), "--evil".into()];
        assert_eq!(plan(&h, &new_exe), Plan::Uninstall { exe: un, args: vec!["/S".into()] });
    }
}
