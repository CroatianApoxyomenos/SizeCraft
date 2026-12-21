<p align="center">
  <img src="assets/icon.svg" width="128" height="128" alt="SizeCraft icon">
</p>

<h1 align="center">SizeCraft</h1>

<p align="center">
  A free disk space analyser for Windows home users, written in Rust.<br>
  It shows what is using the space on your drives and helps you free it up safely.
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/github/license/CroatianApoxyomenos/SizeCraft?color=blue" alt="License: MIT"></a>
  <img src="https://img.shields.io/badge/version-0.1.0-blue" alt="Version 0.1.0">
  <img src="https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-0078D6?logo=windows&logoColor=white" alt="Platform: Windows 10 | 11">
  <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/made%20with-Rust-orange?logo=rust&logoColor=white" alt="Made with Rust"></a>
  <img src="https://img.shields.io/badge/rust-1.85%2B-orange" alt="Rust 1.85 or newer">
  <a href="https://github.com/CroatianApoxyomenos/SizeCraft/commits/main"><img src="https://img.shields.io/github/last-commit/CroatianApoxyomenos/SizeCraft" alt="Last commit"></a>
  <a href="https://github.com/CroatianApoxyomenos/SizeCraft/stargazers"><img src="https://img.shields.io/github/stars/CroatianApoxyomenos/SizeCraft?style=flat" alt="GitHub stars"></a>
</p>

<p align="center"><sub>Inspired by tools such as TreeSize, WinDirStat and WizTree; SizeCraft is an independent project and shares no code with them.</sub></p>

<p align="center">
  <img src="assets/screenshots/folder-tree.png" alt="SizeCraft showing the folder tree with size bars and the treemap of C:\Windows">
</p>

## Features

**See where the space goes**
- **Drives:** every drive with a used/free bar, amber at 75 % and red at 90 % full.
- **Folder tree** with size bars, sortable by every column, and a **treemap** (shaded tiles, colour key, click to zoom in, right-click or the path to zoom out).
- **Statistics:** largest files, extensions, file groups (video, pictures, documents…), age of files and owners, each with a pie chart.
- **"What is this?"** explanations for about 45 well-known Windows and app locations (pagefile.sys, hiberfil.sys, WinSxS, Windows.old, AppData, browser profiles…): what each one is and whether it is safe to remove.
- **Programs & games:** installed programs, Steam and Epic games, biggest first, with Uninstall and Open folder.
- **History:** save scans and see which folders grew, with a growth chart.

**Free space safely**
- **Clean up:** temporary files, browser caches, the thumbnail cache, crash dumps, old installers in Downloads and the Recycle Bin, each with its size and an explanation. Nothing is removed before you confirm.
- **Delete basket:** collect items while you look around, check the list and the total, then recycle or delete them in one step.
- **Duplicates:** identical files found by content (BLAKE3), with the option to replace copies by hard links.
- **Similar photos:** resized or re-saved copies, chat app copies and burst shots, found by comparing what the pictures look like.
- **Quick finds:** empty folders, empty files and broken shortcuts.
- **Previews** of pictures, videos and documents before you delete them.
- **Safety:** confirmations before every change, locked items that are never touched, links and junctions never followed when deleting.

**More**
- Search by name, size and age, or with a filter such as `size > 1GB and modified < 1y ago`.
- Reports and printing: web page, PDF, Excel, CSV, XML, JSON, SQLite, text or a treemap picture, with charts.
- Scheduled scans through Windows Task Scheduler.
- Fast whole-drive scans by reading the NTFS master file table (needs administrator rights).
- Network shares, including connecting with another account.
- Light and dark themes.
- A command line tool for everything above.

## Screenshots

| | |
|---|---|
| <img src="assets/screenshots/drives.png" alt="Drives overview"><br>**Drives:** used and free space at a glance | <img src="assets/screenshots/clean-up.png" alt="Clean up"><br>**Clean up:** what can be removed safely, with sizes |
| <img src="assets/screenshots/similar-photos.png" alt="Similar photos"><br>**Similar photos:** resized and re-saved copies of the same picture | <img src="assets/screenshots/duplicates.png" alt="Duplicate files"><br>**Duplicates:** identical files with their BLAKE3 hash |
| <img src="assets/screenshots/file-groups.png" alt="File groups chart"><br>**File groups:** which kinds of files use the space | <img src="assets/screenshots/light-theme.png" alt="Light theme"><br>**Light theme:** or dark, or follow Windows |

## Get SizeCraft

There are two ways to get it. Both give you the same program.

### Option 1: the portable version (easiest)

1. Download `SizeCraft-<version>-portable-win64.zip` from the [Releases page](https://github.com/CroatianApoxyomenos/SizeCraft/releases).
2. Unpack it anywhere: your Documents, the desktop or a USB stick.
3. Run `SizeCraft.exe`.

Nothing is installed. Settings, locks and history stay in a `SizeCraft-data` folder next to the program, so to remove SizeCraft you simply delete its folder. `sizecraft-cli.exe` in the same folder is the command line version.

Windows SmartScreen may warn the first time, because the program is new and not signed: choose **More info → Run anyway**.

### Option 2: build it yourself

You need Windows 10 or 11 and [Rust](https://www.rust-lang.org/tools/install) (stable). Then:

```
git clone https://github.com/CroatianApoxyomenos/SizeCraft.git
cd SizeCraft
cargo build --release
```

This makes `target/release/sizecraft-gui.exe` (the app) and `target/release/sizecraft.exe` (the command line). Run the tests with `cargo test`; a few more that need administrator rights or touch the system run with `cargo test -- --ignored`. `scripts/package-portable.ps1` builds the portable zip into `dist/`.

The project is three crates:

| Crate | What it does |
|---|---|
| `crates/core` (`sizecraft-core`) | Scanning, statistics, duplicates, similar photos, search, clean-up, history, reports |
| `crates/gui` (`sizecraft-gui`) | The desktop app (egui) |
| `crates/cli` (`sizecraft`) | The command line |

## Command line

```
sizecraft scan C:\ -d 2                 # folder tree, 2 levels
sizecraft scan D:\Data -f csv -o r.csv --files
sizecraft scan D:\Data --snapshot       # also save to history
sizecraft compare D:\Data               # growth since the last snapshot
sizecraft top C:\Users -n 50
sizecraft types C:\ --groups
sizecraft age D:\Data
sizecraft owners D:\Shares
sizecraft scan C:\ --mft -d 1           # read the MFT (administrator): seconds for a whole drive
sizecraft scan D:\Data -d 3 -f html -o report.html
sizecraft scan D:\Data -d 3 -f pdf -o report.pdf
sizecraft dupes D:\Photos --min-size 1M
sizecraft search C:\ --temp
sizecraft search D:\ --name *.iso --min-size 1G --older-than 365
sizecraft search D:\ --filter "size > 100MB and modified < 2y ago"
sizecraft scan "C:\Users; D:\Data" -d 1          # one combined view
sizecraft scan D:\Data --save D:\Scans\data.json   # whole scan, open later
sizecraft report D:\Scans\data.json -f xlsx -o data.xlsx
sizecraft shares \\fileserver
sizecraft schedule add "Weekly D" --weekly mon --time 02:00 -- scan D:\Data --snapshot -q
sizecraft schedule list
```

`sizecraft-gui [path]` opens the app and scans `path` if one is given.

## Settings

Settings, locks and history are kept in `%LOCALAPPDATA%\SizeCraft`, or, in the portable version, in the `SizeCraft-data` folder next to the program (when a `portable.txt` file is there).

## License

MIT, see [LICENSE](LICENSE).
