//! Settings shared by the app and the command line, stored as JSON in
//! `%LOCALAPPDATA%\SizeCraft\settings.json`.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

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
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(".")).join("SizeCraft").join("settings.json")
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
