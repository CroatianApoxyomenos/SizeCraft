//! Clean-up assistant: finds the usual space-wasters on a home PC (temporary
//! files, browser caches, crash dumps, old installers, the Recycle Bin) and
//! removes them. Only files listed by `find_all` are touched, junctions and
//! symlinks are never followed, and files in use are skipped.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// Delete the listed files for good (caches and temporary files).
    Delete,
    /// Move the listed files to the Recycle Bin (the user's own files).
    Recycle,
    /// Empty the Recycle Bin.
    EmptyBin,
    /// Windows must do it: open its Storage settings.
    WindowsSettings,
}

#[derive(Debug, Clone)]
pub struct Found {
    pub id: &'static str,
    pub title: &'static str,
    pub about: &'static str,
    pub how: How,
    /// Ticked by default in the GUI.
    pub recommended: bool,
    pub files: Vec<(PathBuf, u64)>,
    pub size: u64,
    /// Places that could not be read (usually: needs administrator).
    pub denied: usize,
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub freed: u64,
    pub removed: usize,
    pub failed: usize,
}

const DAY: Duration = Duration::from_secs(86_400);

fn env(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn is_reparse(md: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        md.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        md.file_type().is_symlink()
    }
}

/// Files under `dir` (recursively, not through links) that pass `keep`.
fn walk(dir: &Path, keep: &dyn Fn(&Path, &std::fs::Metadata) -> bool, f: &mut Found) {
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) => {
            if e.kind() != std::io::ErrorKind::NotFound {
                f.denied += 1;
            }
            return;
        }
    };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(md) = std::fs::symlink_metadata(&p) else { continue };
        if is_reparse(&md) {
            continue;
        }
        if md.is_dir() {
            walk(&p, keep, f);
        } else if keep(&p, &md) {
            f.size += md.len();
            f.files.push((p, md.len()));
        }
    }
}

fn older_than(age: Duration) -> impl Fn(&Path, &std::fs::Metadata) -> bool {
    move |_, md| md.modified().ok().and_then(|m| SystemTime::now().duration_since(m).ok()).is_some_and(|a| a >= age)
}

fn any(_: &Path, _: &std::fs::Metadata) -> bool {
    true
}

fn found(id: &'static str, title: &'static str, about: &'static str, how: How, recommended: bool) -> Found {
    Found { id, title, about, how, recommended, files: Vec::new(), size: 0, denied: 0 }
}

/// Every sub-folder of `dir` (browser profiles).
fn subdirs(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir).map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()).unwrap_or_default()
}

/// Looks for space to free. Reads only; can take a few seconds.
pub fn find_all() -> Vec<Found> {
    let local = env("LOCALAPPDATA");
    let windir = env("SystemRoot").unwrap_or_else(|| PathBuf::from("C:\\Windows"));
    let progdata = env("ProgramData").unwrap_or_else(|| PathBuf::from("C:\\ProgramData"));
    let mut out = Vec::new();

    let mut f = found("temp", "Temporary files",
        "Files programs and Windows left in the temporary folders. Only files older than a day are removed; files in use are skipped.",
        How::Delete, true);
    let mut temps: Vec<PathBuf> = env("TEMP").into_iter().collect();
    temps.push(windir.join("Temp"));
    temps.dedup();
    for t in &temps {
        walk(t, &older_than(DAY), &mut f);
    }
    out.push(f);

    let mut f = found("browsers", "Web browser caches",
        "Copies of web pages and pictures that Chrome, Edge, Brave and Firefox keep to load sites faster. They are downloaded again when needed. Your bookmarks, passwords and history are not touched. Close the browsers first: files in use are skipped.",
        How::Delete, true);
    if let Some(l) = &local {
        for base in ["Google\\Chrome\\User Data", "Microsoft\\Edge\\User Data", "BraveSoftware\\Brave-Browser\\User Data"] {
            for profile in subdirs(&l.join(base)) {
                for cache in ["Cache", "Code Cache", "GPUCache"] {
                    walk(&profile.join(cache), &any, &mut f);
                }
            }
        }
        for profile in subdirs(&l.join("Mozilla\\Firefox\\Profiles")) {
            walk(&profile.join("cache2"), &any, &mut f);
        }
    }
    out.push(f);

    let mut f = found("thumbs", "Thumbnail cache",
        "Small pictures Explorer keeps to show thumbnails quickly. Windows rebuilds it when needed. Files Explorer is using are skipped.",
        How::Delete, true);
    if let Some(l) = &local {
        let is_thumb = |p: &Path, _: &std::fs::Metadata| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.to_ascii_lowercase().starts_with("thumbcache_"));
        walk(&l.join("Microsoft\\Windows\\Explorer"), &is_thumb, &mut f);
    }
    out.push(f);

    let mut f = found("crash", "Crash dumps and error reports",
        "Memory copies and reports written when Windows or a program crashed. Only useful to diagnose that crash. The Windows ones need SizeCraft run as administrator.",
        How::Delete, true);
    if let Some(l) = &local {
        walk(&l.join("CrashDumps"), &any, &mut f);
        walk(&l.join("Microsoft\\Windows\\WER\\ReportArchive"), &any, &mut f);
        walk(&l.join("Microsoft\\Windows\\WER\\ReportQueue"), &any, &mut f);
    }
    walk(&progdata.join("Microsoft\\Windows\\WER\\ReportArchive"), &any, &mut f);
    walk(&progdata.join("Microsoft\\Windows\\WER\\ReportQueue"), &any, &mut f);
    walk(&windir.join("Minidump"), &any, &mut f);
    walk(&windir.join("LiveKernelReports"), &|p: &Path, _: &std::fs::Metadata| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("dmp")), &mut f);
    if let Ok(md) = std::fs::symlink_metadata(windir.join("MEMORY.DMP")) {
        f.size += md.len();
        f.files.push((windir.join("MEMORY.DMP"), md.len()));
    }
    out.push(f);

    let mut f = found("installers", "Old installers in Downloads",
        "Setup programs and packages (.exe, .msi, .msix, .appx) you downloaded more than 30 days ago. The programs stay installed. These go to the Recycle Bin, so check the list first.",
        How::Recycle, false);
    if let Some(home) = env("USERPROFILE") {
        let old = older_than(30 * DAY);
        let installer = move |p: &Path, md: &std::fs::Metadata| {
            let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
            matches!(ext.as_str(), "exe" | "msi" | "msix" | "msixbundle" | "appx" | "appxbundle") && old(p, md)
        };
        walk(&home.join("Downloads"), &installer, &mut f);
    }
    f.files.sort_by(|a, b| b.1.cmp(&a.1));
    out.push(f);

    let mut f = found("bin", "Recycle Bin",
        "Items you deleted earlier. Once emptied they cannot be restored. Windows asks for confirmation.",
        How::EmptyBin, false);
    f.size = crate::recycle_bin_size().map_or(0, |s| s.0);
    out.push(f);

    let mut f = found("windows", "Windows update leftovers",
        "Downloaded updates, a previous Windows installation (Windows.old) and upgrade files. Windows must remove these itself: the button opens Settings → Storage, where you pick them under Temporary files.",
        How::WindowsSettings, false);
    let drive = windir.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("C:\\"));
    for d in [windir.join("SoftwareDistribution\\Download"), drive.join("Windows.old"), drive.join("$Windows.~BT"), drive.join("$Windows.~WS")] {
        if d.exists() {
            f.size += crate::scan(&d, &crate::ScanOptions::default(), &crate::ScanProgress::default()).size;
        }
    }
    out.push(f);
    out
}

/// Removes what `f` found. `skip` leaves out files the user protected (locks).
pub fn clean(f: &Found, skip: &dyn Fn(&Path) -> bool) -> Outcome {
    let mut o = Outcome::default();
    match f.how {
        How::Delete => {
            for (p, size) in &f.files {
                if skip(p) {
                    continue;
                }
                match std::fs::remove_file(p) {
                    Ok(()) => {
                        o.freed += size;
                        o.removed += 1;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => o.failed += 1,
                }
            }
        }
        How::Recycle => {
            let paths: Vec<String> = f.files.iter().filter(|(p, _)| !skip(p)).map(|(p, _)| p.to_string_lossy().into_owned()).collect();
            if !paths.is_empty() && crate::recycle(&paths).is_err() {
                o.failed += 1;
            }
            for (p, size) in &f.files {
                if !skip(p) && !p.exists() {
                    o.freed += size;
                    o.removed += 1;
                }
            }
        }
        How::EmptyBin => {
            let before = crate::recycle_bin_size().map_or(0, |s| s.0);
            if crate::empty_recycle_bin().is_err() {
                o.failed += 1;
            }
            o.freed = before.saturating_sub(crate::recycle_bin_size().map_or(0, |s| s.0));
        }
        How::WindowsSettings => {
            #[cfg(windows)]
            {
                // explorer.exe opens ms-settings: links; nothing goes through a shell
                let _ = std::process::Command::new("explorer.exe").arg("ms-settings:storagesense").spawn();
            }
        }
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walk_filters_and_clean_deletes_only_listed() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("sub")).unwrap();
        std::fs::write(d.path().join("a.tmp"), b"12345").unwrap();
        std::fs::write(d.path().join("sub\\b.exe"), b"123").unwrap();
        std::fs::write(d.path().join("keep.txt"), b"1").unwrap();
        let mut f = found("t", "t", "t", How::Delete, true);
        walk(d.path(), &|p: &Path, _: &std::fs::Metadata| p.extension().is_some_and(|e| e != "txt"), &mut f);
        assert_eq!((f.files.len(), f.size, f.denied), (2, 8, 0));
        // a fresh file is not "older than a day"
        let mut g = found("t", "t", "t", How::Delete, true);
        walk(d.path(), &older_than(DAY), &mut g);
        assert!(g.files.is_empty());

        let locked = d.path().join("a.tmp");
        let o = clean(&f, &|p| p == locked);
        assert_eq!((o.removed, o.freed, o.failed), (1, 3, 0));
        assert!(locked.exists() && d.path().join("keep.txt").exists() && !d.path().join("sub\\b.exe").exists());
        assert!(d.path().join("sub").is_dir());
    }

    #[cfg(windows)]
    #[test]
    fn junctions_are_not_followed() {
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("target");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("precious.dat"), b"x").unwrap();
        let scan = d.path().join("scan");
        std::fs::create_dir(&scan).unwrap();
        let ok = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(scan.join("link"))
            .arg(&target)
            .output()
            .is_ok_and(|o| o.status.success());
        if !ok {
            return;
        }
        let mut f = found("t", "t", "t", How::Delete, true);
        walk(&scan, &any, &mut f);
        assert!(f.files.is_empty(), "{:?}", f.files);
    }
}
