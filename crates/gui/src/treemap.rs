//! Treemap view of a folder; the layout lives in `sizecraft_core::treemap`.

use eframe::egui;
use egui::{Color32, Mesh, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, Vec2};
use sizecraft_core::settings::GroupDef;
use sizecraft_core::treemap::{self as tm, layout};
use sizecraft_core::Node;

pub use tm::resolve;

fn rect(r: tm::Rect) -> Rect {
    Rect::from_min_size(Pos2::new(r.x, r.y), Vec2::new(r.w, r.h))
}

pub fn rgb((r, g, b): (u8, u8, u8)) -> Color32 {
    Color32::from_rgb(r, g, b)
}

fn shade(c: Color32, f: f32) -> Color32 {
    let s = |v: u8| (v as f32 * f).clamp(0.0, 255.0) as u8;
    Color32::from_rgb(s(c.r()), s(c.g()), s(c.b()))
}

pub enum MapEvent {
    None,
    /// A tile was clicked: child index path below the drawn folder.
    Pick(Vec<u32>),
    /// Right-click: go up one folder.
    Up,
}

/// Draws the map with lit, cushion-like tiles and reports clicks.
pub fn show(ui: &mut Ui, node: &Node, value: &dyn Fn(&Node) -> u64, groups: &[GroupDef]) -> MapEvent {
    let (resp, painter) = ui.allocate_painter(ui.available_size(), Sense::click());
    let area = resp.rect.shrink(2.0);
    painter.rect_filled(resp.rect, 0.0, ui.visuals().extreme_bg_color);
    let tiles = layout(node, tm::Rect { x: area.min.x, y: area.min.y, w: area.width(), h: area.height() }, 3, value);
    // one mesh for all tiles: light from the top left, darker to the bottom right
    let mut mesh = Mesh::default();
    for t in &tiles {
        let r = rect(t.rect);
        let c = rgb(tm::color(resolve(node, &t.idx), t.depth, groups));
        let i = mesh.vertices.len() as u32;
        for (p, f) in [(r.left_top(), 1.3), (r.right_top(), 1.0), (r.right_bottom(), 0.7), (r.left_bottom(), 1.0)] {
            mesh.colored_vertex(p, shade(c, f));
        }
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i, i + 2, i + 3);
    }
    painter.add(Shape::mesh(mesh));
    let hover = resp.hover_pos();
    let mut hovered = None;
    for t in &tiles {
        let n = resolve(node, &t.idx);
        let r = rect(t.rect);
        painter.rect_stroke(r, 0.0, Stroke::new(1.0, Color32::from_black_alpha(140)), StrokeKind::Inside);
        if r.width() > 40.0 && r.height() > 14.0 {
            let galley = painter.layout_no_wrap(n.name.clone(), egui::FontId::proportional(11.0), Color32::WHITE);
            painter.with_clip_rect(r.shrink(1.0)).galley(r.min + Vec2::new(3.0, 1.0), galley, Color32::WHITE);
        }
        if hover.is_some_and(|p| r.contains(p)) {
            hovered = Some((t, r)); // deepest tile wins: children come after parents
        }
    }
    if resp.secondary_clicked() {
        return MapEvent::Up;
    }
    if let Some((t, r)) = hovered {
        painter.rect_stroke(r, 0.0, Stroke::new(2.0, Color32::WHITE), StrokeKind::Inside);
        let n = resolve(node, &t.idx);
        let share = if value(node) > 0 { value(n) as f64 * 100.0 / value(node) as f64 } else { 0.0 };
        let text = format!(
            "{}{}\n{}  ({} allocated)\n{} files · {share:.1}% of {}\n\nClick to open · right-click to go up",
            n.name,
            if n.is_dir { "\\" } else { "" },
            sizecraft_core::format::size(n.size),
            sizecraft_core::format::size(n.allocated),
            n.files,
            node.name
        );
        resp.clone().on_hover_text_at_pointer(text);
        if resp.clicked() {
            return MapEvent::Pick(t.idx.clone());
        }
    }
    MapEvent::None
}

/// The colour key: file groups in settings order, other files and folders.
pub fn legend(ui: &mut Ui, groups: &[GroupDef]) {
    // one label per entry, so the swatch and its name wrap together
    let swatch = |ui: &mut Ui, c: (u8, u8, u8), name: &str| {
        let mut job = egui::text::LayoutJob::default();
        let font = egui::FontId::proportional(12.0);
        job.append("■ ", 0.0, egui::TextFormat { font_id: egui::FontId::proportional(15.0), color: rgb(c), valign: egui::Align::Center, ..Default::default() });
        job.append(name, 0.0, egui::TextFormat { font_id: font, color: ui.visuals().text_color(), valign: egui::Align::Center, ..Default::default() });
        ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Extend));
    };
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        let folder = Node { is_dir: true, ..Default::default() };
        swatch(ui, tm::color(&folder, 0, groups), "Folders");
        for (i, g) in groups.iter().enumerate() {
            swatch(ui, tm::PALETTE[i % (tm::PALETTE.len() - 1)], &g.name);
        }
        swatch(ui, tm::PALETTE[tm::PALETTE.len() - 1], "Other files");
    });
}
