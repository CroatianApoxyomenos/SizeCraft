//! Thumbnails for previews, loaded from Windows in the background and kept
//! as textures.

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions, Ui, Vec2};
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

enum Slot {
    Loading,
    Ready(TextureHandle),
    Nothing,
}

#[derive(Default)]
pub struct Thumbs {
    slots: HashMap<String, Slot>,
    work: Option<(Sender<String>, Receiver<(String, Option<ColorImage>)>)>,
}

/// Pixel size thumbnails are made at; shown smaller where needed.
const SIZE: u32 = 192;
/// shortcut: the cache is simply emptied past this many pictures (about 150 MB); an LRU would keep the recent ones
const MAX: usize = 1000;

impl Thumbs {
    fn start(ctx: &egui::Context) -> (Sender<String>, Receiver<(String, Option<ColorImage>)>) {
        let (job_tx, job_rx) = channel::<String>();
        let (done_tx, done_rx) = channel();
        let jobs = Arc::new(Mutex::new(job_rx));
        for _ in 0..3 {
            let (jobs, done, ctx) = (jobs.clone(), done_tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                loop {
                    let Ok(path) = jobs.lock().map_err(|_| ()).and_then(|r| r.recv().map_err(|_| ())) else { return };
                    let img = sizecraft_core::thumbnail(std::path::Path::new(&path), SIZE, false)
                        .map(|(w, h, px)| ColorImage::from_rgba_premultiplied([w as usize, h as usize], &px));
                    if done.send((path, img)).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            });
        }
        (job_tx, done_rx)
    }

    /// Draws the thumbnail of `path` fitted in a `side`×`side` box (a spinner
    /// while it loads, nothing if Windows has no picture for it).
    pub fn show(&mut self, ui: &mut Ui, path: &str, side: f32) {
        let ctx = ui.ctx().clone();
        let (tx, rx) = self.work.get_or_insert_with(|| Self::start(&ctx));
        while let Ok((p, img)) = rx.try_recv() {
            let slot = match img {
                Some(img) => Slot::Ready(ctx.load_texture(format!("thumb:{p}"), img, TextureOptions::LINEAR)),
                None => Slot::Nothing,
            };
            self.slots.insert(p, slot);
        }
        if !self.slots.contains_key(path) {
            if self.slots.len() >= MAX {
                self.slots.retain(|_, s| matches!(s, Slot::Loading));
            }
            if tx.send(path.to_string()).is_ok() {
                self.slots.insert(path.to_string(), Slot::Loading);
            }
        }
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(side), egui::Sense::hover());
        match self.slots.get(path) {
            Some(Slot::Ready(t)) => {
                let s = t.resolution_vec2();
                let scale = (side / s.x).min(side / s.y);
                let r = egui::Rect::from_center_size(rect.center(), s * scale);
                ui.painter().image(t.id(), r, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
            }
            Some(Slot::Loading) => {
                egui::Spinner::new().paint_at(ui, egui::Rect::from_center_size(rect.center(), Vec2::splat(18.0)));
            }
            _ => {
                ui.painter().rect_stroke(rect.shrink(2.0), 4.0, ui.visuals().widgets.noninteractive.bg_stroke, egui::StrokeKind::Inside);
            }
        }
    }

}
