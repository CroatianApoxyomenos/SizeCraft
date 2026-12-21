//! "What is this?": plain explanations of large system and app folders a home
//! user finds in a scan, with advice on whether and how to free the space.

use crate::format::wildcard;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Needed: do not delete.
    Keep,
    /// Needed, but Windows has a setting that makes it smaller.
    Shrink,
    /// Safe to clean (with the right tool).
    Safe,
    /// Your own files or apps: look before deleting.
    Review,
}

impl Verdict {
    pub fn label(self) -> &'static str {
        match self {
            Verdict::Keep => "Keep",
            Verdict::Shrink => "Can be made smaller",
            Verdict::Safe => "Safe to clean",
            Verdict::Review => "Check before deleting",
        }
    }
}

#[derive(Debug)]
pub struct Info {
    pub title: &'static str,
    pub what: &'static str,
    pub advice: &'static str,
    pub verdict: Verdict,
}

macro_rules! info {
    ($pat:expr, $v:ident, $title:expr, $what:expr, $advice:expr) => {
        ($pat, Info { title: $title, what: $what, advice: $advice, verdict: Verdict::$v })
    };
}

/// Patterns are matched against the full lower-case path; `?` is the drive
/// letter. The first match wins, so specific entries come before general ones.
static KNOWN: &[(&str, Info)] = &[
    info!("?:\\pagefile.sys", Keep, "Page file (virtual memory)",
        "Windows uses this file as extra memory when the RAM is full. Its size is managed by Windows.",
        "Do not delete it. Windows recreates it, and programs can crash without it. Leave the size on automatic unless you know you need something else."),
    info!("?:\\hiberfil.sys", Shrink, "Hibernation file",
        "Holds the contents of the memory while the PC hibernates. Windows Fast Startup uses it too. It is usually 40% of the RAM size.",
        "To remove it, open Command Prompt as administrator and run: powercfg /hibernate off. This also turns off hibernation and Fast Startup. To only make it smaller, run: powercfg /h /type reduced."),
    info!("?:\\swapfile.sys", Keep, "Swap file for Store apps",
        "A small companion of the page file used by apps from the Microsoft Store.",
        "Do not delete it. Windows manages it."),
    info!("?:\\$recycle.bin", Safe, "Recycle Bin",
        "Items you deleted, kept so they can be restored.",
        "Empty it with Tools → Empty Recycle Bin, or from the Clean up tab, once you are sure you don't need anything in it."),
    info!("?:\\system volume information", Shrink, "System Restore points",
        "Restore points and shadow copies that let Windows roll back system changes. SizeCraft usually cannot look inside this folder.",
        "Do not delete it by hand. To limit its size, search Start for \"Create a restore point\", choose the drive, click Configure and lower the maximum usage."),
    info!("?:\\windows.old", Safe, "Previous Windows installation",
        "A copy of your old Windows, kept after a major upgrade so you can go back. Windows removes it by itself after about 10 days.",
        "Remove it in Settings → System → Storage → Temporary files → Previous Windows installation(s). Afterwards you can no longer go back to the old version."),
    info!("?:\\$windows.~bt", Safe, "Windows upgrade files",
        "Temporary files from a Windows upgrade or installation.",
        "Remove them in Settings → System → Storage → Temporary files, not by deleting the folder."),
    info!("?:\\$windows.~ws", Safe, "Windows upgrade files",
        "Temporary files from a Windows upgrade or installation.",
        "Remove them in Settings → System → Storage → Temporary files, not by deleting the folder."),
    info!("?:\\$winreagent", Safe, "Windows upgrade files",
        "Temporary files left by a Windows feature update.",
        "Remove them in Settings → System → Storage → Temporary files."),
    info!("?:\\windows\\winsxs", Shrink, "Windows component store",
        "Every version of Windows' own components, needed for updates and repairs. It looks bigger than it is: most files are shared with C:\\Windows through hard links, so they are counted twice.",
        "Never delete anything here: Windows can stop starting. To clean it safely, use Settings → System → Storage → Temporary files → Windows Update Cleanup."),
    info!("?:\\windows\\installer", Keep, "Installer cache",
        "Copies of the installers of your programs. Windows needs them to repair, update or uninstall those programs.",
        "Do not delete anything here: programs could no longer be updated or removed."),
    info!("?:\\windows\\softwaredistribution", Safe, "Windows Update files",
        "Updates Windows downloaded, and the history of what it installed.",
        "Clean it with Settings → System → Storage → Temporary files → Windows Update Cleanup / Delivery Optimization files, not by deleting the folder."),
    info!("?:\\windows\\system32\\driverstore", Keep, "Driver store",
        "The installed drivers for your hardware, and older versions of them.",
        "Do not delete anything here: devices could stop working."),
    info!("?:\\windows\\temp", Safe, "Windows temporary files",
        "Temporary files made by Windows and installers.",
        "The Clean up tab removes the old ones safely (needs SizeCraft run as administrator)."),
    info!("?:\\windows\\memory.dmp", Safe, "Crash dump",
        "A copy of the memory written when Windows crashed (blue screen). Only useful for diagnosing that crash.",
        "Safe to remove. The Clean up tab does it (needs administrator)."),
    info!("?:\\windows\\minidump", Safe, "Crash dumps",
        "Small reports written when Windows crashed (blue screen).",
        "Safe to remove. The Clean up tab does it (needs administrator)."),
    info!("?:\\windows\\livekernelreports", Safe, "Crash reports",
        "Reports written when a driver stopped responding.",
        "Safe to remove. The Clean up tab does it (needs administrator)."),
    info!("?:\\windows\\prefetch", Keep, "Prefetch",
        "Helps programs start faster. Small.",
        "Leave it: Windows manages it and deleting it makes programs start slower for a while."),
    info!("?:\\windows", Keep, "Windows",
        "The Windows operating system.",
        "Do not delete anything here by hand. Use the Clean up tab and Windows Storage settings to free space safely."),
    info!("?:\\recovery", Keep, "Recovery tools",
        "Tools Windows uses to repair or reset the PC.",
        "Do not delete."),
    info!("?:\\program files", Review, "Installed programs",
        "The programs installed on this PC.",
        "Do not delete program folders. To free space, uninstall programs you don't use in Settings → Apps → Installed apps."),
    info!("?:\\program files (x86)", Review, "Installed programs (32-bit)",
        "Older 32-bit programs installed on this PC.",
        "Do not delete program folders. Uninstall programs you don't use in Settings → Apps → Installed apps."),
    info!("?:\\programdata\\package cache", Keep, "Installer package cache",
        "Installers kept by Visual Studio, .NET, Visual C++ runtimes and similar software so they can repair or uninstall themselves.",
        "Do not delete: uninstalling or updating those programs can fail. Uninstall what you don't need instead."),
    info!("?:\\programdata\\microsoft\\windows\\wer", Safe, "Windows error reports",
        "Error reports about programs that crashed.",
        "Safe to remove. The Clean up tab does it."),
    info!("?:\\programdata", Keep, "Program data (all users)",
        "Settings and data that programs share between all users.",
        "Do not delete folders here unless the program they belong to is uninstalled."),
    info!("?:\\msocache", Keep, "Microsoft Office installer cache",
        "Installer files of an older Microsoft Office, used for repairs and updates.",
        "Leave it unless Office is uninstalled."),
    info!("?:\\amd", Review, "AMD driver installer files",
        "Files unpacked when an AMD graphics driver was installed.",
        "Usually safe to delete once the driver is installed."),
    info!("?:\\nvidia", Review, "NVIDIA driver installer files",
        "Files unpacked when an NVIDIA driver was installed.",
        "Usually safe to delete once the driver is installed."),
    info!("?:\\intel", Review, "Intel driver installer files",
        "Files left by Intel driver installers and logs.",
        "Usually safe to delete once the drivers are installed."),
    info!("*\\appdata\\local\\temp", Safe, "Your temporary files",
        "Temporary files made by programs you use.",
        "The Clean up tab removes the old ones safely. Files that are in use are skipped."),
    info!("*\\appdata\\local\\crashdumps", Safe, "Program crash dumps",
        "Memory copies written when a program crashed.",
        "Safe to remove. The Clean up tab does it."),
    info!("*\\appdata\\local\\microsoft\\windows\\wer", Safe, "Error reports",
        "Error reports about programs that crashed.",
        "Safe to remove. The Clean up tab does it."),
    info!("*\\appdata\\local\\google\\chrome\\user data", Review, "Google Chrome profile",
        "Your Chrome bookmarks, passwords, history and its cache.",
        "Do not delete this folder: you would lose your browser data. The Clean up tab empties only the cache."),
    info!("*\\appdata\\local\\microsoft\\edge\\user data", Review, "Microsoft Edge profile",
        "Your Edge favourites, passwords, history and its cache.",
        "Do not delete this folder: you would lose your browser data. The Clean up tab empties only the cache."),
    info!("*\\appdata\\local\\mozilla\\firefox", Review, "Firefox cache",
        "Firefox's cache (your bookmarks and passwords are in AppData\\Roaming).",
        "The Clean up tab empties the cache safely."),
    info!("*\\appdata\\local\\packages", Review, "Store app data",
        "Data of apps from the Microsoft Store.",
        "Do not delete folders here. Uninstall or reset an app in Settings → Apps → Installed apps."),
    info!("*\\appdata", Review, "App settings and data",
        "Settings, caches and data of the programs you use. Hidden by default in Explorer.",
        "Do not delete this folder. Uninstall programs you don't use, or clean caches with the Clean up tab."),
    info!("*\\steamapps", Review, "Steam games",
        "Games installed by Steam.",
        "Uninstall games from the Steam library, so Steam knows they are gone."),
    info!("*\\epic games", Review, "Epic Games",
        "Games installed by the Epic Games Launcher.",
        "Uninstall games from the launcher."),
    info!("*\\node_modules", Safe, "Node.js packages",
        "Libraries downloaded for a JavaScript project.",
        "Safe to delete if you are not working on the project: npm install downloads them again."),
    info!("?:\\users\\*\\onedrive*", Review, "OneDrive folder",
        "Files synced with your OneDrive cloud storage.",
        "Careful: deleting a file here also deletes it from OneDrive on all your devices. To only free space on this PC, right-click it in Explorer and choose \"Free up space\"."),
    info!("?:\\users\\*\\downloads", Review, "Downloads",
        "Files you downloaded from the internet.",
        "Often full of old installers and archives you no longer need. The Clean up tab lists old installers."),
];

/// Explanation for a known path, or None.
pub fn explain(path: &str) -> Option<&'static Info> {
    let p = path.trim_end_matches('\\');
    if p.len() < 3 {
        return None;
    }
    KNOWN.iter().find(|(pat, _)| wildcard(pat, p)).map(|(_, i)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_known_paths() {
        assert_eq!(explain("C:\\pagefile.sys").unwrap().title, "Page file (virtual memory)");
        assert_eq!(explain("D:\\hiberfil.sys").unwrap().verdict, Verdict::Shrink);
        assert_eq!(explain("C:\\Windows\\WinSxS\\").unwrap().title, "Windows component store");
        assert_eq!(explain("C:\\Windows").unwrap().verdict, Verdict::Keep);
        assert_eq!(explain("C:\\Users\\ann\\AppData\\Local\\Temp").unwrap().verdict, Verdict::Safe);
        assert_eq!(explain("C:\\Users\\ann\\AppData").unwrap().title, "App settings and data");
        assert_eq!(explain("C:\\Users\\ann\\OneDrive - Home").unwrap().title, "OneDrive folder");
        // only the folder itself, not what is inside it
        assert!(explain("C:\\Windows\\WinSxS\\x86_foo").is_none());
        assert!(explain("C:\\Users\\ann\\Documents").is_none());
        assert!(explain("C:\\").is_none());
        for (pat, i) in KNOWN {
            assert!(!i.what.is_empty() && !i.advice.is_empty(), "{pat}");
        }
    }
}
