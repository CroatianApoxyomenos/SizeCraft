//! The Similar photos tab: pictures that look alike, with thumbnails.

use crate::{App, SizeInput, reveal};
use eframe::egui::{self, RichText, Ui};
use sizecraft_core::format;
use sizecraft_core::photos::{self, Group, Progress};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{Receiver, channel};

pub struct PhotosState {
    min: SizeInput,
    /// Bits two pictures' fingerprints may differ in: 2 strict, 4 normal, 6 loose.
    distance: u32,
    job: Option<(Arc<Progress>, Receiver<Vec<Group>>)>,
    pub result: Option<Vec<Group>>,
}

impl Default for PhotosState {
    fn default() -> Self {
        PhotosState { min: SizeInput::new("50", 1), distance: 4, job: None, result: None }
    }
}

impl App {
    pub(crate) fn photos_tab(&mut self, ui: &mut Ui) {
        let Some(t) = self.tree.clone() else { return };
        let st = &mut self.photos;
        if let Some(r) = st.job.as_ref().and_then(|(_, rx)| rx.try_recv().ok()) {
            st.result = Some(r);
            st.job = None;
        }
        ui.label(
            RichText::new(
                "Finds pictures that look the same even when the files differ: resized or re-saved copies, copies from chat apps, burst shots. \
                 It uses the thumbnails Windows makes, so it works for every picture type Explorer can show.",
            )
            .weak(),
        );
        ui.horizontal(|ui| {
            ui.label("Pictures of at least");
            st.min.ui(ui, "photo_min_unit", "50");
            ui.separator();
            ui.label("Match:");
            for (d, label, tip) in [
                (2, "Strict", "Only copies of the same picture"),
                (4, "Normal", "Copies, also resized or re-saved"),
                (6, "Loose", "Also pictures taken a moment apart"),
            ] {
                ui.selectable_value(&mut st.distance, d, label).on_hover_text(tip);
            }
            ui.separator();
            if st.job.is_none() && ui.button(RichText::new("Find similar photos").strong()).clicked() {
                let items = photos::pictures(&t, &t.name, st.min.bytes().unwrap_or(0));
                let progress = Arc::new(Progress::default());
                let (tx, rx) = channel();
                let (p, d) = (progress.clone(), st.distance);
                std::thread::spawn(move || {
                    let _ = tx.send(photos::find(&items, d, &p));
                });
                st.job = Some((progress, rx));
                st.result = None;
            }
        });
        if let Some((p, _)) = &st.job {
            let (done, total) = (p.done.load(Relaxed), p.total.load(Relaxed).max(1));
            ui.horizontal(|ui| {
                ui.add(egui::ProgressBar::new(done as f32 / total as f32).text(format!("{done} of {total} pictures")).desired_width(360.0));
                if ui.button("Stop").clicked() {
                    p.cancel.store(true, Relaxed);
                }
            });
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(150));
            return;
        }
        let Some(groups) = &st.result else { return };
        let gain: u64 = groups.iter().map(|g| g[1..].iter().map(|f| f.1).sum::<u64>()).sum();
        ui.label(format!("{} groups. Keeping only the biggest picture of each would free {}.", groups.len(), format::size(gain)));
        if groups.is_empty() {
            return;
        }
        let in_basket = |p: &str| self.basket.iter().any(|b| format::is_under(p, b));
        let mut add: Vec<String> = Vec::new();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for (gi, g) in groups.iter().enumerate() {
                egui::Frame::group(ui.style()).inner_margin(8.0).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.strong(format!("{} similar pictures", g.len()));
                        ui.label(RichText::new(format!("· {} could be freed", format::size(g[1..].iter().map(|f| f.1).sum()))).weak());
                        if ui.button("Keep the biggest, add the others to the basket").clicked() {
                            add.extend(g[1..].iter().map(|f| f.0.clone()));
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        for (i, (path, size)) in g.iter().enumerate() {
                            ui.push_id((gi, i), |ui| {
                                ui.vertical(|ui| {
                                    ui.set_width(170.0);
                                    self.thumbs.show(ui, path, 160.0);
                                    let name = path.rsplit('\\').next().unwrap_or(path);
                                    ui.label(RichText::new(name).strong()).on_hover_text(path.as_str());
                                    ui.label(format!("{}{}", format::size(*size), if i == 0 { " · biggest" } else { "" }));
                                    ui.horizontal(|ui| {
                                        if in_basket(path) {
                                            ui.label(RichText::new("In the basket").weak());
                                        } else if ui.small_button("Add to basket").clicked() {
                                            add.push(path.clone());
                                        }
                                        if ui.small_button("Show").on_hover_text("Show in Explorer").clicked() {
                                            reveal(path);
                                        }
                                    });
                                });
                            });
                        }
                    });
                });
                ui.add_space(4.0);
            }
        });
        for p in add {
            self.add_to_basket(&p);
        }
    }
}
