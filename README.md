# SizeCraft

A free disk space analyser for Windows home users, written in Rust. It shows what is using the space on your drives and helps you free it up safely.

Inspired by tools such as TreeSize, WinDirStat and WizTree; SizeCraft is an independent project and shares no code with them.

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

## Download and build

There is no installer yet. To build it yourself you need Rust (stable) on Windows:

```
cargo build --release
```

This makes `target/release/sizecraft-gui.exe` (the app) and `target/release/sizecraft.exe` (the command line). Run the tests with `cargo test`; a few more that need administrator rights or touch the system run with `cargo test -- --ignored`.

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

Settings, locks and history are kept in `%LOCALAPPDATA%\SizeCraft`.

## License

MIT, see [LICENSE](LICENSE).
