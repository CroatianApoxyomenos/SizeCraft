//! Installed programs and games, biggest first: Windows' list of installed
//! programs (the one "Installed apps" uses), Steam libraries and Epic Games
//! manifests.

use rayon::prelude::*;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Program,
    Steam,
    Epic,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::Program => "Program",
            Source::Steam => "Steam game",
            Source::Epic => "Epic game",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Program {
    pub name: String,
    pub publisher: String,
    pub source: Source,
    pub size: u64,
    /// The size was counted on disk; otherwise the installer's own estimate.
    pub measured: bool,
    /// Another program listed before it uses the same folder: not counted twice in totals.
    pub shared: bool,
    pub folder: Option<PathBuf>,
    /// `folder` was worked out from the program's icon or uninstaller, as it
    /// did not say where it is installed.
    pub folder_guessed: bool,
    /// The uninstall command line, or for Steam a `steam://` link.
    pub uninstall: Option<String>,
}

/// Everything installed, biggest first. Programs with a folder are measured
/// on disk, which can take a while.
pub fn list() -> Vec<Program> {
    let mut games = steam_games();
    games.extend(epic_games());
    let mut out: Vec<Program> = registry_programs()
        .into_iter()
        // games also register here; keep the launcher's entry, it knows the real size
        .filter(|p| !p.folder.as_ref().is_some_and(|f| games.iter().any(|g| g.folder.as_ref().is_some_and(|gf| same_path(f, gf)))))
        .collect();
    out.par_iter_mut().for_each(|p| {
        // a guessed folder may hold only the uninstaller: trust the installer's figure first
        if p.folder_guessed && p.size > 0 {
            return;
        }
        if let Some(f) = p.folder.as_ref().filter(|f| measurable(f)) {
            let n = crate::scan(f, &crate::ScanOptions::default(), &crate::ScanProgress::default());
            if n.size > 0 {
                p.size = n.size;
                p.measured = true;
            }
        }
    });
    // a launcher's folder can hold its games (Steam keeps them in steamapps): count them once
    for p in out.iter_mut().filter(|p| p.measured) {
        let inside: u64 = games.iter().filter(|g| g.folder.as_ref().zip(p.folder.as_ref()).is_some_and(|(gf, pf)| crate::format::is_under(&gf.to_string_lossy(), &pf.to_string_lossy()))).map(|g| g.size).sum();
        p.size = p.size.saturating_sub(inside);
    }
    out.extend(games);
    out.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    for i in 1..out.len() {
        let (before, rest) = out.split_at_mut(i);
        if let Some(f) = &rest[0].folder {
            rest[0].shared = before.iter().any(|b| b.folder.as_ref().is_some_and(|bf| same_path(f, bf)));
        }
    }
    out
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().trim_end_matches('\\').eq_ignore_ascii_case(b.to_string_lossy().trim_end_matches('\\'))
}

/// A program's own folder, not a drive or a shared one like Program Files.
fn measurable(f: &Path) -> bool {
    if !f.is_dir() || f.components().count() < 3 {
        return false; // a drive root
    }
    let env = |v| std::env::var_os(v).map(|s| s.to_string_lossy().into_owned());
    if env("SystemRoot").is_some_and(|w| crate::format::is_under(&f.to_string_lossy(), &w)) {
        return false;
    }
    let shared = ["ProgramFiles", "ProgramFiles(x86)", "ProgramData", "USERPROFILE", "LOCALAPPDATA", "APPDATA", "CommonProgramFiles", "CommonProgramFiles(x86)"];
    !shared.iter().filter_map(|v| env(v)).any(|s| same_path(f, Path::new(&s)))
}

/// A Windows Installer product code as the installer's registry stores it
/// ("packed": each part's hex digits reversed, the last two parts by byte).
fn pack_guid(g: &str) -> Option<String> {
    let h: Vec<char> = g.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if h.len() != 32 || !g.starts_with('{') {
        return None;
    }
    let mut out: String = h[0..8].iter().rev().chain(h[8..12].iter().rev()).chain(h[12..16].iter().rev()).collect();
    for pair in h[16..].chunks(2) {
        out.push(pair[1]);
        out.push(pair[0]);
    }
    Some(out.to_ascii_uppercase())
}

/// For Windows Installer products that did not say where they are
/// installed: the folder most of their files are in, from the installer's
/// own list of installed files.
fn msi_folders(codes: &[String]) -> std::collections::HashMap<String, PathBuf> {
    use std::collections::HashMap;
    let want: HashMap<String, &String> = codes.iter().filter_map(|c| Some((pack_guid(c)?, c))).collect();
    let mut counts: HashMap<&String, HashMap<String, usize>> = HashMap::new();
    if want.is_empty() {
        return HashMap::new();
    }
    let base = "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Installer\\UserData";
    for user in reg::subkeys(reg::LOCAL_MACHINE, base) {
        let comps = format!("{base}\\{user}\\Components");
        for comp in reg::subkeys(reg::LOCAL_MACHINE, &comps) {
            for (product, file) in reg::values(reg::LOCAL_MACHINE, &format!("{comps}\\{comp}")) {
                let Some(code) = want.get(&product) else { continue };
                // files only: registry key paths start with a digit, like "02:\\SOFTWARE…"
                if file.as_bytes().get(1) != Some(&b':') || !file.as_bytes()[0].is_ascii_alphabetic() {
                    continue;
                }
                if let Some(dir) = Path::new(&file).parent() {
                    *counts.entry(code).or_default().entry(dir.to_string_lossy().into_owned()).or_default() += 1;
                }
            }
        }
    }
    counts
        .into_iter()
        .filter_map(|(code, dirs)| {
            let best = dirs.into_iter().filter(|(d, _)| own_folder(Path::new(d))).max_by_key(|(_, n)| *n)?;
            Some((code.clone(), PathBuf::from(best.0)))
        })
        .collect()
}

/// A folder that can be a program's own: not Windows, an installer cache or a shared root.
fn own_folder(d: &Path) -> bool {
    let low = d.to_string_lossy().to_ascii_lowercase();
    d.is_absolute() && d.is_dir() && measurable(d) && !low.contains("\\package cache") && !low.contains("\\installer\\") && !low.ends_with("\\installer")
}

/// Splits a command line into the program and its arguments.
pub fn split_command(cmd: &str) -> (String, String) {
    let c = cmd.trim();
    if let Some(rest) = c.strip_prefix('"') {
        if let Some(i) = rest.find('"') {
            return (rest[..i].to_string(), rest[i + 1..].trim().to_string());
        }
    }
    if let Some(i) = c.to_ascii_lowercase().find(".exe") {
        return (c[..i + 4].to_string(), c[i + 4..].trim().to_string());
    }
    match c.split_once(' ') {
        Some((a, b)) => (a.to_string(), b.trim().to_string()),
        None => (c.to_string(), String::new()),
    }
}

/// Values of `key` in a Steam `.vdf`/`.acf` file ("key" "value" pairs).
fn vdf_values(text: &str, key: &str) -> Vec<String> {
    let mut toks = Vec::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '"' {
            continue;
        }
        let mut s = String::new();
        while let Some(c) = chars.next() {
            match c {
                '"' => break,
                '\\' => s.extend(chars.next()),
                c => s.push(c),
            }
        }
        toks.push(s);
    }
    toks.windows(2).filter(|w| w[0].eq_ignore_ascii_case(key)).map(|w| w[1].clone()).collect()
}

fn steam_games() -> Vec<Program> {
    let steam = reg::string(reg::CURRENT_USER, "Software\\Valve\\Steam", "SteamPath")
        .map(|s| PathBuf::from(s.replace('/', "\\")))
        .or_else(|| std::env::var_os("ProgramFiles(x86)").map(|p| Path::new(&p).join("Steam")));
    let Some(steam) = steam else { return Vec::new() };
    let mut libs = vec![steam.clone()];
    if let Ok(t) = std::fs::read_to_string(steam.join("steamapps\\libraryfolders.vdf")) {
        for p in vdf_values(&t, "path") {
            let p = PathBuf::from(p);
            if !libs.iter().any(|l| same_path(l, &p)) {
                libs.push(p);
            }
        }
    }
    let mut out = Vec::new();
    for lib in libs {
        let Ok(rd) = std::fs::read_dir(lib.join("steamapps")) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_ascii_lowercase();
            if !(name.starts_with("appmanifest_") && name.ends_with(".acf")) {
                continue;
            }
            let Ok(t) = std::fs::read_to_string(e.path()) else { continue };
            let first = |k| vdf_values(&t, k).into_iter().next();
            let (Some(id), Some(title)) = (first("appid"), first("name")) else { continue };
            out.push(Program {
                name: title,
                publisher: "Steam".into(),
                source: Source::Steam,
                size: first("SizeOnDisk").and_then(|s| s.parse().ok()).unwrap_or(0),
                measured: true,
                shared: false,
                folder_guessed: false,
                folder: first("installdir").map(|d| lib.join("steamapps\\common").join(d)),
                uninstall: id.chars().all(|c| c.is_ascii_digit()).then(|| format!("steam://uninstall/{id}")),
            });
        }
    }
    out
}

fn epic_games() -> Vec<Program> {
    let Some(pd) = std::env::var_os("ProgramData") else { return Vec::new() };
    let Ok(rd) = std::fs::read_dir(Path::new(&pd).join("Epic\\EpicGamesLauncher\\Data\\Manifests")) else { return Vec::new() };
    rd.flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("item")))
        .filter_map(|e| serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(e.path()).ok()?).ok())
        .filter_map(|v| {
            Some(Program {
                name: v["DisplayName"].as_str()?.to_string(),
                publisher: "Epic Games".into(),
                source: Source::Epic,
                size: v["InstallSize"].as_u64().unwrap_or(0),
                measured: true,
                shared: false,
                folder_guessed: false,
                folder: v["InstallLocation"].as_str().map(PathBuf::from),
                uninstall: None,
            })
        })
        .collect()
}

fn registry_programs() -> Vec<Program> {
    let mut out: Vec<Program> = Vec::new();
    let mut msi: Vec<(usize, String)> = Vec::new(); // Windows Installer products still without a folder
    for (root, path) in [
        (reg::LOCAL_MACHINE, "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall"),
        (reg::LOCAL_MACHINE, "SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall"),
        (reg::CURRENT_USER, "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall"),
    ] {
        for key in reg::subkeys(root, path) {
            let k = format!("{path}\\{key}");
            let s = |v| reg::string(root, &k, v).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            let d = |v| reg::dword(root, &k, v);
            // the same filters as Windows' own list: no components, updates or entries without an uninstaller
            if key.starts_with("Steam App ") || d("SystemComponent") == Some(1) || s("ParentKeyName").is_some() || s("ReleaseType").is_some_and(|t| t.contains("Update") || t == "Hotfix") {
                continue;
            }
            let (Some(name), Some(uninstall)) = (s("DisplayName"), s("UninstallString")) else { continue };
            if out.iter().any(|p| p.name == name && p.uninstall.as_deref() == Some(uninstall.as_str())) {
                continue;
            }
            let folder = s("InstallLocation").map(|f| PathBuf::from(f.trim_matches('"').trim_end_matches('\\'))).filter(|f| f.is_dir());
            let guess = || {
                // the folder of the program's icon, else of its uninstaller
                let icon = s("DisplayIcon").map(|i| i.split(',').next().unwrap_or("").trim().trim_matches('"').to_string());
                let exe = Some(split_command(&uninstall).0);
                [icon, exe].into_iter().flatten().filter_map(|f| Path::new(&f).parent().map(Path::to_path_buf)).find(|d| own_folder(d))
            };
            let folder_guessed = folder.is_none();
            if folder_guessed && d("WindowsInstaller") == Some(1) {
                msi.push((out.len(), key.clone()));
            }
            out.push(Program {
                name,
                publisher: s("Publisher").unwrap_or_default(),
                source: Source::Program,
                size: d("EstimatedSize").map_or(0, |kb| kb as u64 * 1024),
                measured: false,
                shared: false,
                folder_guessed,
                folder: folder.or_else(guess),
                uninstall: Some(uninstall),
            });
        }
    }
    let found = msi_folders(&msi.iter().map(|m| m.1.clone()).collect::<Vec<_>>());
    for (i, code) in msi {
        if out[i].folder.is_none() {
            out[i].folder = found.get(&code).cloned();
        }
    }
    out
}

/// Starts a program's uninstaller (or opens a `steam://` link). Windows asks
/// for administrator rights when the uninstaller needs them.
pub fn uninstall(p: &Program) -> std::io::Result<()> {
    let cmd = p.uninstall.as_deref().ok_or_else(|| std::io::Error::other("no uninstaller registered"))?;
    if cmd.starts_with("steam://") {
        return reg::shell_open(cmd, "");
    }
    let (exe, args) = split_command(cmd);
    reg::shell_open(&exe, &args)
}

#[cfg(windows)]
mod reg {
    use std::ffi::c_void;
    use windows_sys::Win32::System::Registry::*;
    pub use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER as CURRENT_USER, HKEY_LOCAL_MACHINE as LOCAL_MACHINE};

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    pub fn subkeys(root: HKEY, path: &str) -> Vec<String> {
        let mut h: HKEY = std::ptr::null_mut();
        if unsafe { RegOpenKeyExW(root, w(path).as_ptr(), 0, KEY_READ, &mut h) } != 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut buf = [0u16; 256];
        for i in 0.. {
            let mut len = buf.len() as u32;
            let r = unsafe { RegEnumKeyExW(h, i, buf.as_mut_ptr(), &mut len, std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) };
            if r != 0 {
                break;
            }
            out.push(String::from_utf16_lossy(&buf[..len as usize]));
        }
        unsafe { RegCloseKey(h) };
        out
    }

    fn get(root: HKEY, path: &str, name: &str, flags: REG_ROUTINE_FLAGS, buf: &mut [u8]) -> Option<usize> {
        let mut len = buf.len() as u32;
        let r = unsafe { RegGetValueW(root, w(path).as_ptr(), w(name).as_ptr(), flags, std::ptr::null_mut(), buf.as_mut_ptr() as *mut c_void, &mut len) };
        (r == 0).then_some(len as usize)
    }

    /// A REG_SZ or REG_EXPAND_SZ value (expanded).
    pub fn string(root: HKEY, path: &str, name: &str) -> Option<String> {
        let mut buf = vec![0u8; 4096];
        let len = get(root, path, name, RRF_RT_REG_SZ, &mut buf)?;
        let u: Vec<u16> = buf[..len].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&c| c != 0).collect();
        Some(String::from_utf16_lossy(&u))
    }

    /// Every string value of a key, as (name, data).
    pub fn values(root: HKEY, path: &str) -> Vec<(String, String)> {
        let mut h: HKEY = std::ptr::null_mut();
        if unsafe { RegOpenKeyExW(root, w(path).as_ptr(), 0, KEY_READ, &mut h) } != 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        let (mut name, mut data) = ([0u16; 256], vec![0u8; 2048]);
        for i in 0.. {
            let (mut nl, mut dl, mut ty) = (name.len() as u32, data.len() as u32, 0u32);
            let r = unsafe { RegEnumValueW(h, i, name.as_mut_ptr(), &mut nl, std::ptr::null(), &mut ty, data.as_mut_ptr(), &mut dl) };
            if r == 234 {
                continue; // ERROR_MORE_DATA: a value too long to be a path we want
            }
            if r != 0 {
                break;
            }
            if ty == REG_SZ {
                let u: Vec<u16> = data[..dl as usize].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&c| c != 0).collect();
                out.push((String::from_utf16_lossy(&name[..nl as usize]), String::from_utf16_lossy(&u)));
            }
        }
        unsafe { RegCloseKey(h) };
        out
    }

    pub fn dword(root: HKEY, path: &str, name: &str) -> Option<u32> {
        let mut buf = [0u8; 4];
        get(root, path, name, RRF_RT_REG_DWORD, &mut buf)?;
        Some(u32::from_le_bytes(buf))
    }

    pub fn shell_open(file: &str, args: &str) -> std::io::Result<()> {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let r = unsafe { ShellExecuteW(std::ptr::null_mut(), w("open").as_ptr(), w(file).as_ptr(), w(args).as_ptr(), std::ptr::null(), SW_SHOWNORMAL) };
        // values up to 32 are errors; 5 is "access denied", also when the UAC prompt was refused
        if r as usize > 32 { Ok(()) } else { Err(std::io::Error::other(format!("could not start {file} (code {})", r as usize))) }
    }
}

#[cfg(not(windows))]
mod reg {
    pub const CURRENT_USER: usize = 0;
    pub const LOCAL_MACHINE: usize = 0;
    pub fn subkeys(_: usize, _: &str) -> Vec<String> {
        Vec::new()
    }
    pub fn string(_: usize, _: &str, _: &str) -> Option<String> {
        None
    }
    pub fn dword(_: usize, _: &str, _: &str) -> Option<u32> {
        None
    }
    pub fn values(_: usize, _: &str) -> Vec<(String, String)> {
        Vec::new()
    }
    pub fn shell_open(file: &str, _: &str) -> std::io::Result<()> {
        Err(std::io::Error::other(format!("cannot start {file} on this platform")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_and_vdf() {
        assert_eq!(split_command("\"C:\\Program Files\\X\\unins000.exe\" /S"), ("C:\\Program Files\\X\\unins000.exe".into(), "/S".into()));
        assert_eq!(split_command("MsiExec.exe /X{1234}"), ("MsiExec.exe".into(), "/X{1234}".into()));
        assert_eq!(split_command("C:\\Program Files\\Y\\remove.exe --all"), ("C:\\Program Files\\Y\\remove.exe".into(), "--all".into()));
        let vdf = "\"libraryfolders\" { \"0\" { \"path\" \"C:\\\\Steam\" \"apps\" { \"10\" \"5\" } } \"1\" { \"path\" \"D:\\\\Games\" } }";
        assert_eq!(vdf_values(vdf, "path"), vec!["C:\\Steam".to_string(), "D:\\Games".to_string()]);
        assert!(!measurable(Path::new("C:\\")));
        assert_eq!(pack_guid("{8A475757-96AE-3E2E-980D-7AB16A6A4BCD}").as_deref(), Some("757574A8EA69E2E389D0A71BA6A6B4DC"));
        if let Some(pf) = std::env::var_os("ProgramFiles") {
            assert!(!measurable(Path::new(&pf)));
        }
    }

    #[test]
    #[ignore = "reads this machine's installed programs"]
    fn lists_this_machine() {
        let l = list();
        println!("without a folder: {}", l.iter().filter(|p| !p.folder.as_ref().is_some_and(|f| f.is_dir())).map(|p| p.name.as_str()).collect::<Vec<_>>().join(" | "));
        for p in l.iter().filter(|p| p.folder_guessed && p.folder.is_some()).take(12) {
            println!("guessed {} -> {:?} ({} measured {})", p.name, p.folder, p.size, p.measured);
        }
        for p in l.iter().take(15) {
            println!("{:>12} {:?} {} {:?}", p.size, p.source, p.name, p.folder);
        }
        assert!(!l.is_empty());
    }
}
