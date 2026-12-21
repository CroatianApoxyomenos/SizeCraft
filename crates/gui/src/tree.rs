//! The folder tree: an expandable table with bars.

use eframe::egui;
use egui::{Align, Color32, Layout, RichText, Sense, Ui, Vec2};
use egui_extras::{Column, TableBuilder};
use sizecraft_core::format;
use sizecraft_core::node::{Node, SortKey, join};
use std::collections::HashSet;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Metric {
    Size,
    Allocated,
    Files,
}

impl Metric {
    pub fn of(self, n: &Node) -> u64 {
        match self {
            Metric::Size => n.size,
            Metric::Allocated => n.allocated,
            Metric::Files => n.files,
        }
    }
}

pub struct Row {
    pub idx: Vec<u32>,
    pub depth: usize,
    pub path: String,
}

pub enum Action {
    Toggle(String),
    Select(String, Vec<u32>),
    Sort(SortKey),
    Reveal(String),
    Copy(String),
    Rescan(String),
    Recycle(String),
    MoveTo(String),
    /// Ctrl+click: add to or remove from the multi-selection.
    Check(String),
    Compress(String, bool),
    Delete(String),
    Owner(String),
    CopyTo(String),
    /// Lock (true) or unlock an item against file operations.
    Lock(String, bool),
    /// Select every item directly inside this folder.
    SelectAll(String),
    ClearSelection,
    /// Add to the delete basket (with the multi-selection).
    Basket(String),
}

/// Colour of a "What is this?" verdict.
/// A text colour readable on both themes: darker on the light one.
pub fn ink(ui: &Ui, c: Color32) -> Color32 {
    if ui.visuals().dark_mode {
        return c;
    }
    let d = |v: u8| (v as f32 * 0.6) as u8;
    Color32::from_rgb(d(c.r()), d(c.g()), d(c.b()))
}

pub fn verdict_color(v: sizecraft_core::explain::Verdict) -> Color32 {
    use sizecraft_core::explain::Verdict;
    match v {
        Verdict::Keep => Color32::from_rgb(230, 100, 90),
        Verdict::Shrink => Color32::from_rgb(230, 170, 60),
        Verdict::Safe => Color32::from_rgb(110, 190, 110),
        Verdict::Review => Color32::from_rgb(110, 160, 230),
    }
}

pub fn key(path: &str) -> String {
    path.to_lowercase()
}

/// Visible rows: the root and the children of every expanded folder.
pub fn rows(root: &Node, expanded: &HashSet<String>) -> Vec<Row> {
    fn rec(n: &Node, path: &str, idx: &mut Vec<u32>, depth: usize, expanded: &HashSet<String>, out: &mut Vec<Row>) {
        out.push(Row { idx: idx.clone(), depth, path: path.to_string() });
        if n.is_dir && (depth == 0 || expanded.contains(&key(path))) {
            for (i, c) in n.children.iter().enumerate() {
                idx.push(i as u32);
                rec(c, &join(path, &c.name), idx, depth + 1, expanded, out);
                idx.pop();
            }
        }
    }
    let mut out = Vec::new();
    rec(root, &root.name, &mut Vec::new(), 0, expanded, &mut out);
    out
}

fn resolve<'a>(root: &'a Node, idx: &[u32]) -> (&'a Node, Option<&'a Node>) {
    let mut parent = None;
    let mut n = root;
    for &i in idx {
        parent = Some(n);
        n = &n.children[i as usize];
    }
    (n, parent)
}

fn bar(ui: &mut Ui, frac: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 12.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 2.0, ui.visuals().faint_bg_color);
    let mut fill = rect;
    fill.set_width(rect.width() * frac.clamp(0.0, 1.0));
    let c = Color32::from_rgb((80.0 + 160.0 * frac) as u8, (160.0 - 60.0 * frac) as u8, 70);
    p.rect_filled(fill, 2.0, c);
}

pub fn show(
    ui: &mut Ui,
    root: &Node,
    rows: &[Row],
    expanded: &HashSet<String>,
    selected: Option<&str>,
    checked: &HashSet<String>,
    locked: &HashSet<String>,
    metric: Metric,
    (sort, reverse): (SortKey, bool),
    scroll_to: Option<usize>,
) -> Vec<Action> {
    let by_metric = match metric {
        Metric::Size => SortKey::Size,
        Metric::Allocated => SortKey::Allocated,
        Metric::Files => SortKey::Files,
    };
    let mut actions = Vec::new();
    let row_h = 20.0;
    let mut table = TableBuilder::new(ui)
        .striped(true)
        .resizable(true)
        .sense(Sense::click())
        .cell_layout(Layout::left_to_right(Align::Center))
        .column(Column::initial(260.0).at_least(120.0).clip(true))
        .column(Column::initial(90.0).at_least(40.0))
        .column(Column::initial(72.0).at_least(50.0))
        .column(Column::initial(72.0).at_least(50.0))
        .column(Column::initial(56.0).at_least(40.0))
        .column(Column::initial(52.0).at_least(40.0))
        .column(Column::initial(44.0).at_least(36.0))
        .column(Column::remainder().at_least(110.0).clip(true));
    if let Some(r) = scroll_to {
        table = table.scroll_to_row(r, Some(Align::Center));
    }
    table
        .header(22.0, |mut h| {
            let mut head = |h: &mut egui_extras::TableRow, label: &str, key: SortKey| {
                h.col(|ui| {
                    // the arrow shows the order on screen: Name normally runs A to Z (▲)
                    let up = (key == SortKey::Name) != reverse;
                    let arrow = if key == sort { if up { " ▲" } else { " ▼" } } else { "" };
                    let r = ui.add(egui::Label::new(RichText::new(format!("{label}{arrow}")).strong()).sense(Sense::click()));
                    if r.clicked() {
                        actions.push(Action::Sort(key));
                    }
                    r.on_hover_text("Click to sort, click again to reverse");
                });
            };
            head(&mut h, "Name", SortKey::Name);
            head(&mut h, "% of parent", by_metric);
            head(&mut h, "Size", SortKey::Size);
            head(&mut h, "Allocated", SortKey::Allocated);
            head(&mut h, "Files", SortKey::Files);
            head(&mut h, "Folders", SortKey::Folders);
            head(&mut h, "%", by_metric);
            head(&mut h, "Last change", SortKey::Modified);
        })
        .body(|body| {
            body.rows(row_h, rows.len(), |mut row| {
                let r = &rows[row.index()];
                let (n, parent) = resolve(root, &r.idx);
                let is_sel = selected.is_some_and(|s| s.eq_ignore_ascii_case(&r.path));
                let is_checked = checked.contains(&key(&r.path));
                row.set_selected(is_sel || is_checked);
                let parent_v = parent.map_or(metric.of(n), |p| metric.of(p)).max(1);
                let frac = metric.of(n) as f32 / parent_v as f32;
                let open = r.depth == 0 || expanded.contains(&key(&r.path));
                row.col(|ui| {
                    ui.add_space(r.depth as f32 * 14.0);
                    if n.is_dir && !n.children.is_empty() && r.depth > 0 {
                        if ui.small_button(if open { "▼" } else { "▶" }).clicked() {
                            actions.push(Action::Toggle(r.path.clone()));
                        }
                    } else {
                        ui.add_space(18.0);
                    }
                    let is_locked = locked.contains(&key(&r.path));
                    let icon = if is_locked {
                        "🔒"
                    } else if !n.is_dir {
                        "📄"
                    } else if n.is_reparse_point() {
                        "🔗"
                    } else {
                        "📁"
                    };
                    let label = match r.depth {
                        0 if r.path.is_empty() => format!("Combined: {}", root.display_name()),
                        0 => r.path.clone(),
                        _ => n.name.clone(),
                    };
                    let mut text = RichText::new(format!("{icon} {label}"));
                    if n.errors > 0 && n.is_dir {
                        text = text.color(ink(ui, Color32::from_rgb(220, 120, 60)));
                    }
                    ui.label(text);
                    if let Some(info) = sizecraft_core::explain::explain(&r.path) {
                        ui.label(RichText::new("ℹ").color(ink(ui, verdict_color(info.verdict)))).on_hover_ui(|ui| {
                            ui.set_max_width(420.0);
                            ui.strong(info.title);
                            ui.colored_label(ink(ui, verdict_color(info.verdict)), info.verdict.label());
                            ui.label(info.what);
                            ui.label(info.advice);
                        });
                    }
                });
                row.col(|ui| bar(ui, frac));
                row.col(|ui| {
                    ui.label(format::size(n.size));
                });
                row.col(|ui| {
                    ui.label(format::size(n.allocated));
                });
                row.col(|ui| {
                    ui.label(n.files.to_string());
                });
                row.col(|ui| {
                    ui.label(if n.is_dir { n.dirs.to_string() } else { String::new() });
                });
                row.col(|ui| {
                    ui.label(format!("{:.1}", frac * 100.0));
                });
                row.col(|ui| {
                    ui.label(format::date(if n.is_dir { n.newest } else { n.modified }));
                });
                let resp = row.response();
                if resp.clicked() {
                    if resp.ctx.input(|i| i.modifiers.command) && r.depth > 0 {
                        actions.push(Action::Check(r.path.clone()));
                    } else {
                        actions.push(Action::Select(r.path.clone(), r.idx.clone()));
                    }
                }
                if resp.double_clicked() && n.is_dir && r.depth > 0 {
                    actions.push(Action::Toggle(r.path.clone()));
                }
                let mut tip = String::new();
                if n.errors > 0 {
                    tip = format!("{} folder(s) could not be read", n.errors);
                }
                if !tip.is_empty() {
                    resp.clone().on_hover_text(tip);
                }
                resp.context_menu(|ui| {
                    if r.path.is_empty() {
                        ui.label("Combined view of several folders");
                        return;
                    }
                    if ui.button("Copy path").clicked() {
                        actions.push(Action::Copy(r.path.clone()));
                        ui.close();
                    }
                    if ui.button("Open in Explorer").clicked() {
                        actions.push(Action::Reveal(r.path.clone()));
                        ui.close();
                    }
                    if n.is_dir && ui.button("Scan this folder").clicked() {
                        actions.push(Action::Rescan(r.path.clone()));
                        ui.close();
                    }
                    ui.separator();
                    if n.is_dir && !n.children.is_empty() && ui.button("Select everything in this folder").clicked() {
                        actions.push(Action::SelectAll(r.path.clone()));
                        ui.close();
                    }
                    if !checked.is_empty() && ui.button(format!("Clear selection ({})", checked.len())).clicked() {
                        actions.push(Action::ClearSelection);
                        ui.close();
                    }
                    let is_locked = locked.contains(&key(&r.path));
                    if ui.button(if is_locked { "🔓 Unlock" } else { "🔒 Lock (protect from file operations)" }).clicked() {
                        actions.push(Action::Lock(r.path.clone(), !is_locked));
                        ui.close();
                    }
                    if r.depth > 0 {
                        ui.separator();
                        let what = if is_checked && checked.len() > 1 { format!(" {} items", checked.len()) } else { String::new() };
                        if ui.button(format!("Add{what} to delete basket")).clicked() {
                            actions.push(Action::Basket(r.path.clone()));
                            ui.close();
                        }
                        if ui.button(format!("Copy{what} to…")).clicked() {
                            actions.push(Action::CopyTo(r.path.clone()));
                            ui.close();
                        }
                        if ui.button(format!("Move{what} to…")).clicked() {
                            actions.push(Action::MoveTo(r.path.clone()));
                            ui.close();
                        }
                        if ui.button(format!("Move{what} to Recycle Bin…")).clicked() {
                            actions.push(Action::Recycle(r.path.clone()));
                            ui.close();
                        }
                        if ui.button(RichText::new(format!("Delete{what} permanently…")).color(ink(ui, Color32::from_rgb(230, 90, 80)))).clicked() {
                            actions.push(Action::Delete(r.path.clone()));
                            ui.close();
                        }
                    }
                    ui.separator();
                    if ui.button("Change owner…").clicked() {
                        actions.push(Action::Owner(r.path.clone()));
                        ui.close();
                    }
                    if ui.button("Compress (NTFS)…").clicked() {
                        actions.push(Action::Compress(r.path.clone(), true));
                        ui.close();
                    }
                    if n.attributes & sizecraft_core::attr::COMPRESSED != 0 || n.is_dir {
                        if ui.button("Uncompress (NTFS)…").clicked() {
                            actions.push(Action::Compress(r.path.clone(), false));
                            ui.close();
                        }
                    }
                });
            });
        });
    actions
}
