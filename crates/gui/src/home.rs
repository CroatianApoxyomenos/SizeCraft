//! Drive overview, clean-up assistant and delete basket.

use crate::{App, OpKind, PendingOp, Tab, reveal};
use eframe::egui::{self, Color32, RichText, Ui};
use egui_extras::{Column, TableBuilder};
use sizecraft_core::cleanup::{self, Found, How};
use sizecraft_core::programs::{self, Program, Source};
use sizecraft_core::{DriveInfo, format};
use std::sync::mpsc::{Receiver, channel};

#[derive(Default)]
pub struct CleanupState {
    finding: Option<Receiver<Vec<Found>>>,
    found: Option<Vec<Found>>,
    ticked: Vec<bool>,
    confirm: bool,
    /// The message, and the scanned folders it touched, scanned again.
    cleaning: Option<Receiver<(String, Vec<(String, Option<sizecraft_core::Node>)>)>>,
    pub msg: String,
}

#[derive(Default)]
pub struct DrivesState {
    rx: Option<Receiver<Vec<DriveInfo>>>,
    list: Option<Vec<DriveInfo>>,
}

#[derive(Default)]
pub struct ProgramsState {
    rx: Option<Receiver<Vec<Program>>>,
    list: Option<Vec<Program>>,
    games_only: bool,
    msg: String,
}

const RED: Color32 = Color32::from_rgb(230, 100, 90);
const AMBER: Color32 = Color32::from_rgb(230, 170, 60);
const GREEN: Color32 = Color32::from_rgb(110, 190, 110);

impl DrivesState {
    pub fn refresh(&mut self) {
        let (tx, rx) = channel();
        // a disconnected network drive can take seconds to answer
        std::thread::spawn(move || {
            let _ = tx.send(sizecraft_core::drives());
        });
        self.rx = Some(rx);
    }
}

impl App {
    pub(crate) fn drives_tab(&mut self, ui: &mut Ui) {
        if let Some(list) = self.drives_view.rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.drives_view.list = Some(list);
            self.drives_view.rx = None;
        }
        if self.drives_view.list.is_none() && self.drives_view.rx.is_none() {
            self.drives_view.refresh();
        }
        ui.horizontal(|ui| {
            ui.heading("Drives");
            if ui.button("Refresh").clicked() {
                self.drives_view.refresh();
            }
        });
        ui.label(RichText::new("Pick a drive to see what is using its space, or let SizeCraft find files that are safe to remove.").weak());
        ui.add_space(8.0);
        let Some(list) = self.drives_view.list.clone() else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Reading the drives…");
            });
            return;
        };
        let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into()).to_ascii_uppercase();
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(12.0, 12.0);
                for d in &list {
                    egui::Frame::group(ui.style()).inner_margin(12.0).show(ui, |ui| ui.vertical(|ui| {
                        ui.set_width(380.0);
                        let letter = d.root.trim_end_matches('\\');
                        let name = if d.label.is_empty() { d.kind.to_string() } else { d.label.clone() };
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("{name} ({letter})")).strong().size(17.0));
                            if letter.eq_ignore_ascii_case(&system) {
                                ui.label(RichText::new("Windows").weak().small());
                            }
                        });
                        ui.label(RichText::new(if d.file_system.is_empty() { d.kind.to_string() } else { format!("{} · {}", d.kind, d.file_system) }).weak());
                        let used = d.total.saturating_sub(d.free);
                        let frac = if d.total > 0 { used as f32 / d.total as f32 } else { 0.0 };
                        let color = if frac >= 0.9 { RED } else if frac >= 0.75 { AMBER } else { Color32::from_rgb(80, 140, 210) };
                        ui.add(egui::ProgressBar::new(frac).fill(color).text(format!("{:.0}% used", frac * 100.0)));
                        ui.label(format!("{} free of {}", format::size(d.free), format::size(d.total)));
                        if frac >= 0.9 {
                            ui.colored_label(crate::tree::ink(ui, RED), "Almost full: Windows and programs may slow down or fail to update.");
                        }
                        ui.horizontal(|ui| {
                            if ui.button(RichText::new("Analyse").strong()).on_hover_text("Scan the drive and show what uses the space").clicked() {
                                self.path_input = d.root.clone();
                                self.start_scan();
                            }
                            if letter.eq_ignore_ascii_case(&system) && ui.button("Clean up…").on_hover_text("Find temporary files, caches and other things safe to remove").clicked() {
                                self.tab = Tab::Cleanup;
                            }
                            if ui.button("Open").on_hover_text("Open in Explorer").clicked() {
                                reveal(&d.root);
                            }
                        });
                    }));
                }
            });
            if list.is_empty() {
                ui.label("No drives found.");
            }
        });
    }

    pub(crate) fn programs_tab(&mut self, ui: &mut Ui) {
        let st = &mut self.programs;
        if let Some(list) = st.rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            st.list = Some(list);
            st.rx = None;
        }
        if st.list.is_none() && st.rx.is_none() {
            let (tx, rx) = channel();
            std::thread::spawn(move || {
                let _ = tx.send(programs::list());
            });
            st.rx = Some(rx);
        }
        ui.horizontal(|ui| {
            ui.heading("Programs & games");
            if ui.add_enabled(st.rx.is_none(), egui::Button::new("Refresh")).on_hover_text("Look again, for example after uninstalling").clicked() {
                st.list = None;
                st.msg.clear();
            }
            ui.checkbox(&mut st.games_only, "Games only");
            if ui.button("Windows Installed apps…").on_hover_text("Store apps are listed there, and Windows can uninstall everything from there too").clicked() {
                let _ = std::process::Command::new("explorer.exe").arg("ms-settings:appsfeatures").spawn();
            }
        });
        ui.label(RichText::new("What is installed on this PC, biggest first. Uninstall starts the program's own uninstaller, which asks before it removes anything.").weak());
        if !st.msg.is_empty() {
            ui.colored_label(crate::tree::ink(ui, AMBER), &st.msg);
        }
        ui.add_space(6.0);
        let Some(list) = &st.list else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Reading the installed programs and measuring their folders…");
            });
            return;
        };
        let shown: Vec<&Program> = list.iter().filter(|p| !st.games_only || p.source != Source::Program).collect();
        let total: u64 = shown.iter().filter(|p| !p.shared).map(|p| p.size).sum();
        ui.label(format!("{} items, {} in total.", shown.len(), format::size(total)));
        let mut msg = None;
        let order = crate::sorting::order(ui, "programs", &shown, |p, c| match c {
            0 => crate::sorting::num(p.size as f64),
            1 => crate::sorting::text(&p.name),
            2 => crate::sorting::text(&p.publisher),
            _ => crate::sorting::text(p.source.label()),
        });
        TableBuilder::new(ui)
            .id_salt("programs")
            .striped(true)
            .resizable(true)
            .auto_shrink([false, false])
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .column(Column::initial(100.0).at_least(70.0))
            .column(Column::remainder().at_least(200.0).clip(true))
            .column(Column::initial(220.0).at_least(80.0).clip(true))
            .column(Column::initial(110.0).at_least(70.0))
            .column(Column::initial(260.0).at_least(180.0))
            .header(24.0, |mut h| {
                for (i, t) in ["Size", "Name", "Publisher", "Type"].into_iter().enumerate() {
                    h.col(|ui| crate::sorting::head(ui, "programs", i, t, i == 0));
                }
                h.col(|ui| {
                    ui.strong("Actions");
                });
            })
            .body(|body| {
                body.rows(26.0, shown.len(), |mut row| {
                    let p = shown[order[row.index()]];
                    row.col(|ui| {
                        let size = if p.size == 0 { "?".to_string() } else { format::size(p.size) };
                        let tip = match (p.size, p.measured, p.shared) {
                            (0, ..) => "The size is unknown: the program did not say where it is installed.",
                            (_, _, true) => "Shares its folder with another program in the list: counted once in the total.",
                            (_, true, _) => "Measured on disk.",
                            _ => "The size the program's installer reported; it can be out of date.",
                        };
                        ui.label(RichText::new(size).strong()).on_hover_text(tip);
                    });
                    row.col(|ui| {
                        ui.label(&p.name).on_hover_text(&p.name);
                    });
                    row.col(|ui| {
                        ui.label(RichText::new(&p.publisher).weak());
                    });
                    row.col(|ui| {
                        ui.label(RichText::new(p.source.label()).weak());
                    });
                    row.col(|ui| {
                        if p.uninstall.is_some() && ui.button("Uninstall…").clicked() {
                            if let Err(e) = programs::uninstall(p) {
                                msg = Some(format!("{}: {e}", p.name));
                            }
                        }
                        if p.source == Source::Epic {
                            ui.label(RichText::new("Uninstall in Epic Games Launcher").weak().small());
                        }
                        if let Some(f) = p.folder.as_ref().filter(|f| f.is_dir()) {
                            if ui.button("Open folder").clicked() {
                                reveal(&f.to_string_lossy());
                            }
                        }
                    });
                });
            });
        if let Some(m) = msg {
            self.programs.msg = m;
        }
    }

    pub(crate) fn cleanup_tab(&mut self, ui: &mut Ui) {
        if let Some((msg, refresh)) = self.cleanup.cleaning.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.cleanup.msg = msg;
            self.cleanup.cleaning = None;
            self.cleanup.found = None; // look again to show what is left
            self.apply_refresh(refresh);
        }
        let c = &mut self.cleanup;
        if let Some(found) = c.finding.as_ref().and_then(|rx| rx.try_recv().ok()) {
            c.ticked = found.iter().map(|f| f.recommended && f.size > 0).collect();
            c.found = Some(found);
            c.finding = None;
        }
        if c.found.is_none() && c.finding.is_none() && c.cleaning.is_none() {
            let (tx, rx) = channel();
            std::thread::spawn(move || {
                let _ = tx.send(cleanup::find_all());
            });
            c.finding = Some(rx);
        }
        ui.heading("Clean up");
        ui.label(
            RichText::new(
                "SizeCraft looks in the places where Windows, browsers and programs leave files you don't need. \
                 Nothing is removed until you press Clean and confirm. Locked items are never touched.",
            )
            .weak(),
        );
        if !c.msg.is_empty() {
            ui.colored_label(crate::tree::ink(ui, GREEN), &c.msg);
        }
        ui.add_space(6.0);
        if c.cleaning.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Cleaning…");
            });
            return;
        }
        let Some(found) = &c.found else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Looking for space to free…");
            });
            return;
        };
        let mut start = false;
        let mut again = false;
        egui::Panel::bottom("cleanup_actions").show(ui, |ui| {
            ui.add_space(6.0);
            let total: u64 = found.iter().zip(&c.ticked).filter(|(f, t)| **t && f.how != How::WindowsSettings).map(|(f, _)| f.size).sum();
            ui.horizontal(|ui| {
                let any = c.ticked.iter().zip(found).any(|(t, f)| *t && f.how != How::WindowsSettings);
                if ui.add_enabled(any, egui::Button::new(RichText::new(format!("Clean selected ({})", format::size(total))).strong())).clicked() {
                    start = true;
                }
                if ui.button("Look again").clicked() {
                    again = true;
                }
            });
            ui.add_space(4.0);
        });
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                for (i, f) in found.iter().enumerate() {
                    egui::Frame::group(ui.style()).inner_margin(10.0).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            if f.how == How::WindowsSettings {
                                ui.add_space(26.0);
                            } else {
                                ui.add_enabled(f.size > 0, egui::Checkbox::without_text(&mut c.ticked[i]));
                            }
                            ui.label(RichText::new(f.title).strong().size(16.0));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let s = if f.size == 0 { "Nothing to clean".to_string() } else { format::size(f.size) };
                                ui.label(RichText::new(s).strong().size(16.0));
                            });
                        });
                        ui.label(RichText::new(f.about).weak());
                        if f.denied > 0 {
                            ui.colored_label(crate::tree::ink(ui, AMBER), "Some places could not be read. Run SizeCraft as administrator to include them.");
                        }
                        if f.how == How::WindowsSettings && f.size > 0 && ui.button("Open Windows Storage settings").clicked() {
                            cleanup::clean(f, &|_| true);
                        }
                        if f.how == How::Recycle && !f.files.is_empty() {
                            egui::CollapsingHeader::new(format!("Show the {} files", f.files.len())).id_salt(f.id).show(ui, |ui| {
                                for (p, size) in f.files.iter().take(300) {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(format::size(*size)).monospace());
                                        let p = p.to_string_lossy();
                                        if ui.link(p.as_ref()).on_hover_text("Show in Explorer").clicked() {
                                            reveal(&p);
                                        }
                                    });
                                }
                            });
                        }
                    });
                    ui.add_space(4.0);
                }
            });
        });
        if again {
            c.found = None;
            c.msg.clear();
        }
        if start {
            c.confirm = true;
        }
        if c.confirm {
            self.cleanup_confirm(ui.ctx());
        }
    }

    fn cleanup_confirm(&mut self, ctx: &egui::Context) {
        let opts = self.scan_options();
        let c = &mut self.cleanup;
        let Some(found) = &c.found else { return };
        let chosen: Vec<Found> = found.iter().zip(&c.ticked).filter(|(f, t)| **t && f.how != How::WindowsSettings).map(|(f, _)| f.clone()).collect();
        let (mut yes, mut no) = (false, false);
        egui::Modal::new(egui::Id::unique("cleanup_confirm")).show(ctx, |ui| {
            ui.set_max_width(520.0);
            ui.heading("Clean these?");
            for f in &chosen {
                let how = match f.how {
                    How::Delete => "deleted",
                    How::Recycle => "moved to the Recycle Bin",
                    _ => "emptied (Windows asks first)",
                };
                ui.label(format!("• {}: {} — {how}", f.title, format::size(f.size)));
            }
            ui.add_space(4.0);
            ui.label(RichText::new("Temporary files and caches are deleted for good; Windows and programs recreate what they need.").weak());
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                yes = ui.button(RichText::new("Clean").strong()).clicked();
                no = ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape));
            });
        });
        if no {
            c.confirm = false;
        }
        if yes {
            c.confirm = false;
            // the folders of the scanned tree this touches, to update it afterwards
            let mut dirs: Vec<String> = chosen.iter().flat_map(|f| f.files.iter()).filter_map(|(p, _)| p.parent()).map(|d| d.to_string_lossy().into_owned()).collect();
            if chosen.iter().any(|f| f.how == How::EmptyBin) {
                dirs.extend(self.drives.iter().map(|d| format!("{d}$Recycle.Bin")));
            }
            dirs.sort_unstable_by_key(|d| d.to_ascii_lowercase());
            dirs.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
            dirs.retain(|d| self.tree.as_ref().is_some_and(|t| t.rel_parts(d).and_then(|parts| t.find(&parts)).is_some()));
            let settings = self.settings.clone();
            let (tx, rx) = channel();
            std::thread::spawn(move || {
                let skip = |p: &std::path::Path| settings.touches_locked(&p.to_string_lossy());
                let (mut freed, mut failed) = (0u64, 0usize);
                for f in &chosen {
                    let o = cleanup::clean(f, &skip);
                    freed += o.freed;
                    failed += o.failed;
                }
                let mut msg = format!("Done: {} freed.", format::size(freed));
                if failed > 0 {
                    msg += &format!(" {failed} files were in use or could not be removed and were left alone.");
                }
                let _ = tx.send((msg, crate::measure(dirs, &opts)));
            });
            c.cleaning = Some(rx);
        }
    }

    /// Adds `path` (or the multi-selection it belongs to) to the basket.
    pub(crate) fn add_to_basket(&mut self, path: &str) {
        let mut added = 0;
        for p in self.targets(path) {
            if self.basket.iter().any(|b| format::is_under(&p, b)) {
                continue; // already in, or inside a folder that is
            }
            self.basket.retain(|b| !format::is_under(b, &p));
            self.basket.push(p);
            added += 1;
        }
        self.status = format!("{added} item(s) added to the delete basket ({} in it now).", self.basket.len());
    }

    fn basket_size(&self, p: &str) -> Option<u64> {
        if let Some(t) = &self.tree {
            if let Some(n) = t.rel_parts(p).and_then(|parts| t.find(&parts)) {
                return Some(n.size);
            }
        }
        std::fs::metadata(p).ok().filter(|m| m.is_file()).map(|m| m.len())
    }

    pub(crate) fn basket_tab(&mut self, ui: &mut Ui) {
        ui.heading("Delete basket");
        if self.basket.is_empty() {
            ui.label(
                "Collect what you want to remove while you look around, then check the list and delete everything in one go.\n\n\
                 Right-click a file or folder in Folder tree, Largest files or Search and choose \"Add to delete basket\". \
                 Ctrl+click several items first to add them together.",
            );
            return;
        }
        let sizes: Vec<Option<u64>> = self.basket.iter().map(|p| self.basket_size(p)).collect();
        let total: u64 = sizes.iter().flatten().sum();
        ui.label(format!("{} items, {} in total. Nothing is deleted until you confirm.", self.basket.len(), format::size(total)));
        ui.add_space(4.0);
        let mut remove = None;
        let mut recycle = false;
        let mut delete = false;
        egui::Panel::bottom("basket_actions").show(ui, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                recycle = ui.button(RichText::new(format!("Move all to Recycle Bin ({})", format::size(total))).strong()).clicked();
                delete = ui.button(RichText::new("Delete all permanently…").color(crate::tree::ink(ui, RED))).clicked();
                if ui.button("Empty the basket").on_hover_text("Removes the list only, not the files").clicked() {
                    self.basket.clear();
                }
            });
            ui.add_space(4.0);
        });
        egui::CentralPanel::default().show(ui, |ui| {
            let rows: Vec<usize> = (0..self.basket.len()).collect();
            let order = crate::sorting::order(ui, "basket", &rows, |&i, c| match c {
                0 => crate::sorting::num(sizes[i].unwrap_or(0) as f64),
                _ => crate::sorting::path(&self.basket[i]),
            });
            TableBuilder::new(ui)
                .id_salt("basket")
                .striped(true)
                .auto_shrink([false, false])
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .column(Column::initial(100.0).at_least(70.0))
                .column(Column::remainder().clip(true))
                .column(Column::exact(80.0))
                .header(24.0, |mut h| {
                    h.col(|ui| crate::sorting::head(ui, "basket", 0, "Size", true));
                    h.col(|ui| crate::sorting::head(ui, "basket", 1, "Path", false));
                    h.col(|_| {});
                })
                .body(|body| {
                    body.rows(24.0, self.basket.len(), |mut row| {
                        let i = order[row.index()];
                        let p = &self.basket[i];
                        row.col(|ui| {
                            ui.label(sizes[i].map_or("?".into(), format::size));
                        });
                        row.col(|ui| {
                            let thumbs = &mut self.thumbs;
                            if ui.link(p).on_hover_ui(|ui| {
                                thumbs.show(ui, p, 192.0);
                                ui.label("Click to show in Explorer");
                            }).clicked() {
                                reveal(p);
                            }
                        });
                        row.col(|ui| {
                            if ui.small_button("Remove").on_hover_text("Take it out of the basket (the file stays)").clicked() {
                                remove = Some(i);
                            }
                        });
                    });
                });
        });
        if let Some(i) = remove {
            self.basket.remove(i);
        }
        if recycle || delete {
            let n = self.basket.len();
            let paths: Vec<String> = self.basket.iter().filter(|p| !self.settings.touches_locked(p)).cloned().collect();
            if paths.len() < n {
                self.status = format!("{} locked item(s) left out.", n - paths.len());
            }
            if !paths.is_empty() {
                self.pending = Some(PendingOp { paths, kind: if delete { OpKind::Delete } else { OpKind::Recycle } });
            }
        }
    }
}
