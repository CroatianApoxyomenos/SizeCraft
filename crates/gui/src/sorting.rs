//! Click-to-sort column titles for the flat tables. Each table keeps its
//! sorted column and direction in egui's memory under its own id.

use eframe::egui::{self, Id, RichText, Sense, Ui};
use std::cmp::Ordering;

/// A cell's value for sorting.
pub enum Key {
    Num(f64),
    Text(String),
    Path(String),
}

impl Key {
    fn cmp(&self, o: &Key) -> Ordering {
        match (self, o) {
            (Key::Num(a), Key::Num(b)) => a.total_cmp(b),
            (Key::Text(a), Key::Text(b)) => sizecraft_core::format::natural_cmp(a, b),
            (Key::Path(a), Key::Path(b)) => sizecraft_core::format::path_cmp(a, b),
            (Key::Num(_), _) => Ordering::Less,
            (_, Key::Num(_)) => Ordering::Greater,
            _ => Ordering::Equal,
        }
    }
}

pub fn num(v: f64) -> Key {
    Key::Num(v)
}

pub fn text(s: &str) -> Key {
    Key::Text(s.to_string())
}

/// A file or folder path: sorted folder by folder.
pub fn path(s: &str) -> Key {
    Key::Path(s.to_string())
}

/// (column, descending), or None while the table keeps its own order.
fn state(ui: &Ui, table: &str) -> Option<(usize, bool)> {
    ui.ctx().data(|d| d.get_temp(Id::unique(("sort", table))))
}

/// A column title: click to sort by it, click again to reverse.
/// Numbers start biggest first, text from A to Z.
pub fn head(ui: &mut Ui, table: &str, col: usize, label: &str, numeric: bool) {
    let cur = state(ui, table);
    let arrow = match cur {
        Some((c, true)) if c == col => " ▼",
        Some((c, false)) if c == col => " ▲",
        _ => "",
    };
    let r = ui.add(egui::Label::new(RichText::new(format!("{label}{arrow}")).strong()).sense(Sense::click()));
    if r.clicked() {
        let next = match cur {
            Some((c, desc)) if c == col => (col, !desc),
            _ => (col, numeric),
        };
        ui.ctx().data_mut(|d| d.insert_temp(Id::unique(("sort", table)), next));
    }
    r.on_hover_text("Click to sort, click again to reverse");
}

/// The row order to show `items` in, by the table's current sort.
pub fn order<T>(ui: &Ui, table: &str, items: &[T], key: impl Fn(&T, usize) -> Key) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..items.len()).collect();
    if let Some((col, desc)) = state(ui, table) {
        let keys: Vec<Key> = items.iter().map(|t| key(t, col)).collect();
        idx.sort_by(|&a, &b| {
            let o = keys[a].cmp(&keys[b]);
            if desc { o.reverse() } else { o }
        });
    }
    idx
}
