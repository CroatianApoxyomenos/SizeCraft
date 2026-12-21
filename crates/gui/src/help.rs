//! Help and About windows.

use eframe::egui::{self, RichText, Ui};

pub const GITHUB: &str = "https://github.com/CroatianApoxyomenos/SizeCraft";

/// (title, paragraphs). Lines starting with "• " are list items, lines in `backticks` are examples.
const SECTIONS: &[(&str, &[&str])] = &[
    (
        "Getting started",
        &[
            "SizeCraft shows what is using the space on your disks, so you can decide what to keep and what to remove.",
            "• The Drives tab shows every drive and how full it is. Press Analyse on a drive to see what uses its space.",
            "• Or type a folder or drive in the Folder box (or click Browse…) and press Scan.",
            "• To look at several places together, separate them with a semicolon: `C:\\Users; D:\\Photos`",
            "• Nothing on your disk is changed by scanning. Files are only changed when you choose an action such as Recycle or Move, and you are always asked first.",
        ],
    ),
    (
        "Reading the folder tree",
        &[
            "The largest items are listed first. Each row shows the size, the space actually taken on disk (Allocated), the number of files and folders, and the date of the last change.",
            "• Click the ▶ arrow, or double-click a folder, to open it.",
            "• Click a column title to sort by that column; click it again to reverse the order. This works in every table.",
            "• Show: Size, Allocated or File count changes what the bars and the treemap measure.",
            "• The treemap on the right draws every file as a box sized by how much space it uses, coloured by file group (the key is above it). Point at a box for its size and share. Click a box to open it; right-click the map, press ⬆ or click a folder in the path above the map to go back up.",
            "• Right-click any row for more actions.",
            "• A coloured ℹ next to a name means SizeCraft knows what that item is (for example pagefile.sys, WinSxS or Windows.old). Point at it, or select the row, to read what it is and whether it is safe to remove. Green: safe to clean. Amber: can be made smaller with a Windows setting. Blue: check before deleting. Red: keep.",
        ],
    ),
    (
        "Clean up",
        &[
            "The Clean up tab finds the usual space-wasters and removes them safely: temporary files, web browser caches, the thumbnail cache, crash dumps, old installers in Downloads and the Recycle Bin.",
            "• Tick what you want to remove and press Clean selected. You see a summary and confirm before anything is removed.",
            "• Temporary files and caches are deleted; Windows and programs recreate what they need. Old installers go to the Recycle Bin, and you can see the list first.",
            "• Files that are in use are skipped. Close your web browsers first to clean their caches completely.",
            "• Windows update leftovers and a previous Windows installation can only be removed by Windows: the button opens the right page in Settings.",
            "• Run SizeCraft as administrator to include the Windows folders.",
        ],
    ),
    (
        "Programs & games",
        &[
            "The Programs & games tab lists installed programs and Steam and Epic games, biggest first, so you can see which ones are worth removing.",
            "• Uninstall starts the program's own uninstaller (or Steam's), which asks before it removes anything. Press Refresh afterwards.",
            "• Sizes are measured on disk where the program says where it is installed; otherwise they are the installer's estimate. Point at a size to see which.",
            "• Store apps are not listed: Windows Installed apps… opens the Windows page that lists them.",
        ],
    ),
    (
        "The delete basket",
        &[
            "Collect what you want to remove while you look around, and delete it all at once at the end.",
            "• Right-click a file or folder in Folder tree, Largest files or Search and choose Add to delete basket. Ctrl+click several items first to add them together.",
            "• The Delete basket tab lists everything with its size and the total you will free. Remove anything you changed your mind about.",
            "• Move all to Recycle Bin is the safe choice: you can still restore the items. Delete all permanently cannot be undone.",
        ],
    ),
    (
        "Statistics tabs",
        &[
            "• Largest files: the biggest files anywhere in the scan. Double-click one to show it in Explorer.",
            "• Extensions and File groups: how much space each kind of file uses (videos, pictures, documents…). Each tab has a pie chart you can save as a picture.",
            "• Age of files: how much space is used by files you have not changed in months or years. These are often good candidates for an archive or an external disk.",
            "• Owners: which user account owns the files.",
        ],
    ),
    (
        "Finding duplicate files",
        &[
            "Open the Duplicates tab, choose a minimum size (small files rarely matter) and press Find duplicates. Files are compared by their content, so two files with different names can still be duplicates.",
            "• Each group shows the content fingerprint (hash) and every copy.",
            "• Keep one copy, then recycle the others, or replace them with hard links so they share one copy on disk.",
        ],
    ),
    (
        "Similar photos",
        &[
            "The Similar photos tab finds pictures that look the same although the files differ: resized or re-saved copies, copies saved from chat apps, burst shots.",
            "• Choose how close a match must be: Strict finds only copies of the same picture, Normal also resized ones, Loose also pictures taken a moment apart.",
            "• Each group shows the pictures side by side, biggest first. Keep the biggest, add the others to the basket adds all but the first to the delete basket; you still review and confirm there.",
            "• It uses the thumbnails Windows makes, so it works for every picture type Explorer can show.",
        ],
    ),
    (
        "Previews",
        &[
            "• Select a file in the folder tree to see a preview under the tree, with buttons to open it, show it in Explorer or add it to the delete basket.",
            "• Point at a file in Largest files, Search or the delete basket to see a preview.",
            "• Before anything is deleted or moved, the confirmation shows previews of the first items.",
        ],
    ),
    (
        "Searching",
        &[
            "The Search tab finds files by name, size and age. Recently created and Deepest folder are one-click searches.",
            "• Quick finds: Empty folders, Empty files (0 bytes) and Broken shortcuts (their file or folder is gone). Right-click a result to add it to the delete basket.",
            "For precise searches, type a filter in the Filter box. Combine conditions with and, or, not and brackets:",
            "`size > 1GB and modified < 1y ago`",
            "`ext = mp4 or ext = mkv`",
            "`name = *backup* and not attr = hidden`",
            "`content = \"invoice\" and ext = txt`",
            "• Fields: name, path, ext, group, owner, type (file or folder), attr (readonly, hidden, system, compressed), size, allocated, depth, modified, created, accessed, content.",
            "• Comparisons: =  !=  <  <=  >  >=. Text may use * and ? as wildcards and ignores upper or lower case.",
            "• Dates: a day such as 2025-01-31, or an age such as 30d, 6w, 3m or 2y followed by ago. \"modified < 6m ago\" means \"not changed for more than six months\".",
            "• content reads the files, so it is slow on large folders. It finds plain text only, not text inside Word or PDF files.",
        ],
    ),
    (
        "Freeing up space safely",
        &[
            "Right-click a file or folder and choose an action. To act on several items at once, hold Ctrl and click them, then right-click one of them.",
            "• Recycle moves items to the Recycle Bin, so you can restore them. Delete removes them for good.",
            "• Move… and Copy to… send items to another folder or drive.",
            "• Compress uses Windows' built-in NTFS compression: files stay usable and take less space.",
            "• Lock protects an item: SizeCraft will never recycle, move or delete a locked item or a folder that contains one. Locks are kept between sessions and can be removed in Settings.",
            "• Tools → Empty Recycle Bin frees the space taken by items you already deleted.",
            "Tip: before deleting something you do not recognise, especially inside C:\\Windows or C:\\Program Files, leave it alone. Uninstall programs from Windows Settings instead.",
        ],
    ),
    (
        "Reports and printing",
        &[
            "File → Export or print… saves the current scan as a web page, PDF, Excel workbook, CSV, XML, SQLite database, JSON or text file, or as a treemap picture (SVG).",
            "• Choose a title, how many folder levels to include, the columns, and a size below which items are left out.",
            "• Print… opens the report in your web browser with its print dialog.",
        ],
    ),
    (
        "Saved scans and history",
        &[
            "• File → Save scan… keeps the whole scan in a file. File → Open saved scan… shows it again later, even if the disk has changed or is not connected.",
            "• The History tab shows how the size of a folder has grown over time, and can compare the current scan with any saved scan to show what grew or shrank.",
        ],
    ),
    (
        "Scheduled scans",
        &[
            "Tools → Scheduled scans… lets Windows scan a folder automatically, for example every Monday morning, and record the result in History. A report can be saved on every run.",
            "• Scheduled scans run while you are signed in to Windows.",
            "• Use Run now to try a task, and Delete to remove it.",
        ],
    ),
    (
        "Light or dark",
        &["Tools → Theme switches between Light, Dark and Like Windows (follows your Windows setting). The choice is remembered."],
    ),
    (
        "Settings and options",
        &[
            "• Always exclude: names or folders to skip in every scan, separated by semicolons, for example `node_modules; *.tmp`.",
            "• Follow junctions and links: also count folders that are only shortcuts to other places. Off by default, so nothing is counted twice.",
            "• Fast NTFS scan (MFT): much faster on whole drives. It needs SizeCraft to be run as administrator.",
            "• Tools → Settings…: edit the file groups used by the statistics and the pie charts, and unlock locked items.",
            "• File → Connect to a share as…: open a network folder with a different user name and password. The password is not saved.",
        ],
    ),
];

pub fn show_help(ctx: &egui::Context, open: &mut bool) {
    egui::Window::new("SizeCraft Help").open(open).default_size([760.0, 640.0]).resizable(true).show(ctx, |ui| {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for (i, (title, body)) in SECTIONS.iter().enumerate() {
                egui::CollapsingHeader::new(RichText::new(*title).strong().size(16.0)).default_open(i == 0).show(ui, |ui| {
                    for p in *body {
                        paragraph(ui, p);
                    }
                });
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label("More information and updates:");
                ui.hyperlink_to("github.com/CroatianApoxyomenos/SizeCraft", GITHUB);
            });
        });
    });
}

fn paragraph(ui: &mut Ui, p: &str) {
    ui.add_space(3.0);
    if let Some(item) = p.strip_prefix("• ") {
        ui.horizontal_wrapped(|ui| {
            ui.label("  •");
            text_with_code(ui, item);
        });
    } else if let Some(code) = p.strip_prefix('`').and_then(|s| s.strip_suffix('`')) {
        ui.indent("ex", |ui| ui.code(code));
    } else {
        ui.horizontal_wrapped(|ui| text_with_code(ui, p));
    }
}

/// Plain text with `inline code` spans.
fn text_with_code(ui: &mut Ui, s: &str) {
    ui.spacing_mut().item_spacing.x = 0.0;
    for (i, part) in s.split('`').enumerate() {
        if i % 2 == 1 {
            ui.code(part);
        } else {
            ui.label(part);
        }
    }
}

pub fn show_about(ctx: &egui::Context, open: &mut bool) {
    egui::Window::new("About SizeCraft").open(open).resizable(false).collapsible(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
        ui.set_width(420.0);
        ui.vertical_centered(|ui| {
            ui.heading(RichText::new("SizeCraft").size(26.0).strong());
            ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
            ui.add_space(6.0);
            ui.label("A disk space analyser for Windows home users.");
            ui.add_space(10.0);
            ui.label(RichText::new("Free software").strong());
            ui.label("Released under the MIT License: free to use, copy, change and share, at home or anywhere else, with no fees.");
            ui.add_space(10.0);
            ui.hyperlink_to("github.com/CroatianApoxyomenos/SizeCraft", GITHUB);
            ui.add_space(10.0);
            ui.label(RichText::new("Built with Rust and egui.").weak().small());
        });
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn help_backticks_are_paired() {
        for (title, body) in super::SECTIONS {
            for p in *body {
                assert_eq!(p.matches('`').count() % 2, 0, "{title}: {p}");
            }
        }
    }
}
