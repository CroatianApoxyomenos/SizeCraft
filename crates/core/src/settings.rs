//! Settings shared by the app and the command line, stored as JSON in
//! `settings.json` in the data folder (`data_dir`).

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Where settings, locks and history are kept: `%LOCALAPPDATA%\SizeCraft`, or,
/// for the portable version (a `portable.txt` next to the program), a
/// `SizeCraft-data` folder next to the program.
pub fn data_dir() -> PathBuf {
    let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
    portable_dir(exe_dir.as_deref()).unwrap_or_else(|| {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(".")).join("SizeCraft")
    })
}

fn portable_dir(exe_dir: Option<&Path>) -> Option<PathBuf> {
    exe_dir.filter(|d| d.join("portable.txt").is_file()).map(|d| d.join("SizeCraft-data"))
}

/// A named file group and the extensions (without dot, lower case) in it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroupDef {
    pub name: String,
    pub extensions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Global exclude filter: wildcard patterns for names, or for full paths
    /// when the pattern contains a backslash. Applied to every scan.
    pub exclude: Vec<String>,
    pub groups: Vec<GroupDef>,
    /// Items that file operations must not touch (full paths).
    pub locked: Vec<String>,
    /// "dark", "light" or "system" (follow Windows).
    pub theme: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { exclude: Vec::new(), groups: default_groups(), locked: Vec::new(), theme: "system".into() }
    }
}

pub fn default_groups() -> Vec<GroupDef> {
    let g = |name: &str, exts: &str| GroupDef { name: name.into(), extensions: exts.split(' ').map(String::from).collect() };
    vec![
        g("Video", "mp4 mkv avi mov wmv webm m4v mpg mpeg flv ts"),
        g("Audio", "mp3 wav flac aac ogg wma m4a opus aiff mid"),
        g("Images", "jpg jpeg png gif bmp tif tiff webp heic raw cr2 nef svg ico psd"),
        g("Documents", "doc docx xls xlsx ppt pptx pdf txt rtf odt ods odp md csv epub"),
        g("Archives and disk images", "zip rar 7z tar gz bz2 xz zst cab iso vhd vhdx img wim"),
        g("Programs", "exe dll sys msi msix appx ocx com bat cmd ps1"),
        g("Source code", "c h cpp hpp cs rs py js java go html css json xml yml yaml toml sql"),
        g("Temporary and logs", "tmp temp bak old log dmp etl chk"),
        g("Mail", "pst ost eml msg mbox"),
        g("Databases", "db sqlite mdb accdb ldf mdf ndf"),
    ]
}

impl Settings {
    pub fn path() -> PathBuf {
        data_dir().join("settings.json")
    }

    /// The saved settings, or the defaults when there are none or the file is unreadable.
    pub fn load() -> Self {
        std::fs::read(Self::path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let p = Self::path();
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(p, serde_json::to_vec_pretty(self)?)
    }

    /// True when `path` is locked or inside a locked folder, or contains a locked item.
    pub fn touches_locked(&self, path: &str) -> bool {
        self.locked.iter().any(|l| crate::format::is_under(path, l) || crate::format::is_under(l, path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_marker_moves_the_data_folder() {
        let dir = std::env::temp_dir().join(format!("sizecraft-portable-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(portable_dir(Some(&dir)), None);
        std::fs::write(dir.join("portable.txt"), "").unwrap();
        assert_eq!(portable_dir(Some(&dir)), Some(dir.join("SizeCraft-data")));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
