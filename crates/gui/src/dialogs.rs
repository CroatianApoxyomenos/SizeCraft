//! Windows of the app other than the main view: scheduled scans, export
//! options, settings, connecting to a share, plus the chart widgets.

use crate::SizeInput;
use eframe::egui;
use egui::{Color32, Pos2, RichText, Sense, Shape, Stroke, Ui, Vec2};
use sizecraft_core::export::{self, ReportScope, col};
use sizecraft_core::format;
use sizecraft_core::schedule::{self, Info, Task, Trigger, WEEKDAYS};
use sizecraft_core::settings::{GroupDef, Settings, default_groups};
use sizecraft_core::snapshot::Totals;
use sizecraft_core::stats::Bucket;
use sizecraft_core::treemap::PALETTE;
use std::sync::mpsc::{Receiver, channel};

fn rgb((r, g, b): (u8, u8, u8)) -> Color32 {
    Color32::from_rgb(r, g, b)
}

// ---------------------------------------------------------------- schedule

pub struct ScheduleForm {
    pub open: bool,
    name: String,
    pub folders: String,
    kind: usize,
    time: String,
    days: [bool; 7],
    month_day: String,
    date: String,
    idle: String,
    mft: bool,
    report: usize,
    report_path: String,
    msg: String,
    tasks: Option<Result<Vec<Info>, String>>,
    loading: Option<Receiver<Result<Vec<Info>, String>>>,
}

const KINDS: [&str; 7] = ["Daily", "Weekly", "Monthly", "Once", "When I log on", "When the computer starts", "When idle"];
const REPORTS: [(&str, &str); 6] = [("No report", ""), ("Web page", "html"), ("PDF", "pdf"), ("Excel", "xlsx"), ("CSV", "csv"), ("XML", "xml")];

impl Default for ScheduleForm {
    fn default() -> Self {
        ScheduleForm {
            open: false,
            name: String::new(),
            folders: String::new(),
            kind: 1,
            time: "02:00".into(),
            days: [true, false, false, false, false, false, false],
            month_day: "1".into(),
            date: String::new(),
            idle: "10".into(),
            mft: false,
            report: 0,
            report_path: String::new(),
            msg: String::new(),
            tasks: None,
            loading: None,
        }
    }
}

impl ScheduleForm {
    pub fn reload(&mut self) {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(schedule::list());
        });
        self.loading = Some(rx);
    }

    /// The task the form describes.
    fn task(&self) -> Result<Task, String> {
        let program = std::env::current_exe().map_err(|e| e.to_string())?.with_file_name("sizecraft.exe");
        if !program.exists() {
            return Err(format!("the command-line program is missing: {}", program.display()));
        }
        if self.folders.trim().is_empty() {
            return Err("choose a folder to scan".into());
        }
        let trigger = match self.kind {
            0 => Trigger::Daily,
            1 => Trigger::Weekly((0..7u8).filter(|d| self.days[*d as usize]).collect()),
            2 => Trigger::Monthly(self.month_day.trim().parse().map_err(|_| "the day of the month must be 1 to 31")?),
            3 => Trigger::Once(self.date.trim().to_string()),
            4 => Trigger::AtLogon,
            5 => Trigger::AtStartup,
            _ => Trigger::OnIdle(self.idle.trim().parse().map_err(|_| "idle minutes must be a whole number")?),
        };
        let mut args: Vec<String> = ["scan", self.folders.trim(), "--snapshot", "-q"].map(String::from).to_vec();
        if self.mft {
            args.push("--mft".into());
        }
        if self.report > 0 {
            if self.report_path.trim().is_empty() {
                return Err("choose where the report goes".into());
            }
            args.extend(["-d", "3", "-f", REPORTS[self.report].1, "-o", self.report_path.trim()].map(String::from));
        }
        Ok(Task { name: self.name.trim().to_string(), trigger, time: self.time.trim().to_string(), program, args, elevated: self.mft })
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.loading {
            match rx.try_recv() {
                Ok(r) => {
                    self.tasks = Some(r);
                    self.loading = None;
                }
                Err(_) => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
            }
        }
        let mut open = self.open;
        egui::Window::new("Scheduled scans").open(&mut open).default_width(560.0).show(ctx, |ui| {
            ui.label(
                RichText::new(
                    "Windows Task Scheduler runs the scan as you, while you are logged on. Each run saves a snapshot, \
                     so the History tab shows growth over time.",
                )
                .weak(),
            );
            egui::Grid::new("sched").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                ui.label("Name:");
                ui.add(egui::TextEdit::singleline(&mut self.name).hint_text("e.g. Weekly D drive").desired_width(240.0));
                ui.end_row();
                ui.label("Folder:");
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.folders).desired_width(300.0)).on_hover_text("Several folders: separate them with ';'");
                    if ui.button("Browse…").clicked() {
                        if let Some(p) = rfd::FileDialog::new().pick_folder() {
                            self.folders = p.to_string_lossy().into_owned();
                        }
                    }
                });
                ui.end_row();
                ui.label("When:");
                egui::ComboBox::from_id_salt("sched_kind").selected_text(KINDS[self.kind]).show_ui(ui, |ui| {
                    for (i, k) in KINDS.iter().enumerate() {
                        ui.selectable_value(&mut self.kind, i, *k);
                    }
                });
                ui.end_row();
                if self.kind <= 3 {
                    ui.label("");
                    ui.horizontal(|ui| {
                        match self.kind {
                            1 => {
                                for (i, d) in WEEKDAYS.iter().enumerate() {
                                    ui.checkbox(&mut self.days[i], &d[..3]);
                                }
                            }
                            2 => {
                                ui.label("Day:");
                                ui.add(egui::TextEdit::singleline(&mut self.month_day).desired_width(30.0));
                            }
                            3 => {
                                ui.label("Date:");
                                ui.add(egui::TextEdit::singleline(&mut self.date).hint_text("YYYY-MM-DD").desired_width(90.0));
                            }
                            _ => {}
                        }
                        ui.label("at");
                        ui.add(egui::TextEdit::singleline(&mut self.time).hint_text("HH:MM").desired_width(50.0));
                    });
                    ui.end_row();
                } else if self.kind == 6 {
                    ui.label("");
                    ui.horizontal(|ui| {
                        ui.label("after");
                        ui.add(egui::TextEdit::singleline(&mut self.idle).desired_width(40.0));
                        ui.label("minutes idle");
                    });
                    ui.end_row();
                }
                ui.label("Report:");
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("sched_rep").selected_text(REPORTS[self.report].0).show_ui(ui, |ui| {
                        for (i, (l, _)) in REPORTS.iter().enumerate() {
                            ui.selectable_value(&mut self.report, i, *l);
                        }
                    });
                    if self.report > 0 {
                        ui.add(egui::TextEdit::singleline(&mut self.report_path).hint_text("D:\\Reports\\data-{date}.html").desired_width(240.0))
                            .on_hover_text("{date} becomes the date and time of the run");
                    }
                });
                ui.end_row();
                ui.label("");
                ui.checkbox(&mut self.mft, "Fast NTFS scan (MFT): runs with highest privileges, adding the task needs administrator rights");
                ui.end_row();
            });
            ui.horizontal(|ui| {
                if ui.button(RichText::new("Add task").strong()).clicked() {
                    self.msg = match self.task().and_then(|t| t.create().map(|_| t.name)) {
                        Ok(n) => {
                            self.reload();
                            format!("Task \"{n}\" added.")
                        }
                        Err(e) => format!("Not added: {e}"),
                    };
                }
                ui.label(&self.msg);
            });
            ui.separator();
            ui.horizontal(|ui| {
                ui.strong("Tasks");
                if ui.small_button("⟳").on_hover_text("Refresh").clicked() {
                    self.reload();
                }
                if self.loading.is_some() {
                    ui.spinner();
                }
            });
            let mut act: Option<(bool, String)> = None;
            match &self.tasks {
                Some(Ok(list)) if list.is_empty() => {
                    ui.label(RichText::new("No scheduled scans yet.").weak());
                }
                Some(Ok(list)) => {
                    egui::Grid::new("tasks").striped(true).num_columns(5).show(ui, |ui| {
                        for t in list {
                            ui.label(&t.name);
                            ui.label(&t.next_run);
                            ui.label(&t.status);
                            ui.label(RichText::new(&t.command).monospace().small()).on_hover_text(&t.command);
                            ui.horizontal(|ui| {
                                if ui.small_button("Run now").clicked() {
                                    act = Some((true, t.name.clone()));
                                }
                                if ui.small_button("Delete").clicked() {
                                    act = Some((false, t.name.clone()));
                                }
                            });
                            ui.end_row();
                        }
                    });
                }
                Some(Err(e)) => {
                    ui.colored_label(crate::tree::ink(ui, Color32::from_rgb(230, 120, 80)), e);
                }
                None => {}
            }
            if let Some((run, name)) = act {
                let r = if run { schedule::run_now(&name) } else { schedule::delete(&name) };
                self.msg = match r {
                    Ok(()) if run => format!("\"{name}\" started."),
                    Ok(()) => format!("\"{name}\" deleted."),
                    Err(e) => e,
                };
                self.reload();
            }
        });
        self.open = open;
    }
}

// ---------------------------------------------------------------- export

pub struct ExportForm {
    pub open: bool,
    depth: String,
    files: bool,
    columns: u32,
    charts: u32,
    title: String,
    hide: SizeInput,
    raw: bool,
    pub msg: String,
}

impl Default for ExportForm {
    fn default() -> Self {
        ExportForm { open: false, depth: "3".into(), files: false, columns: col::ALL, charts: export::chart::ALL, title: String::new(), hide: SizeInput::new("", 2), raw: false, msg: String::new() }
    }
}

impl ExportForm {
    fn scope(&self, groups: &[GroupDef]) -> ReportScope {
        ReportScope {
            max_depth: self.depth.trim().parse().unwrap_or(usize::MAX),
            include_files: self.files,
            min_size: self.hide.bytes().unwrap_or(0),
            columns: self.columns,
            raw_units: self.raw,
            title: Some(self.title.trim().to_string()).filter(|t| !t.is_empty()),
            charts: self.charts,
            groups: groups.to_vec(),
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, tree: &sizecraft_core::Node, groups: &[GroupDef]) {
        let mut open = self.open;
        egui::Window::new("Export or print").open(&mut open).resizable(false).show(ctx, |ui| {
            egui::Grid::new("exp").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                ui.label("Title:");
                ui.add(egui::TextEdit::singleline(&mut self.title).hint_text(tree.display_name()).desired_width(280.0));
                ui.end_row();
                ui.label("Folder levels:");
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.depth).hint_text("all").desired_width(40.0));
                    ui.checkbox(&mut self.files, "List files too");
                });
                ui.end_row();
                ui.label("Hide smaller than:");
                ui.horizontal(|ui| self.hide.ui(ui, "exp_hide", "0"));
                ui.end_row();
                ui.label("Columns:");
                // a grid, not horizontal_wrapped: inside the outer grid the wrap width is unknown and the boxes overlapped
                egui::Grid::new("exp_cols").num_columns(4).spacing([16.0, 4.0]).show(ui, |ui| {
                    for (i, (bit, _, head)) in col::LIST.iter().enumerate() {
                        let mut on = self.columns & bit != 0;
                        if ui.checkbox(&mut on, *head).changed() {
                            self.columns ^= bit;
                        }
                        if i % 4 == 3 {
                            ui.end_row();
                        }
                    }
                });
                ui.end_row();
                ui.label("Charts:");
                ui.vertical(|ui| {
                    egui::Grid::new("exp_charts").num_columns(3).spacing([16.0, 4.0]).show(ui, |ui| {
                        for (i, (bit, _, head)) in export::chart::LIST.iter().enumerate() {
                            let mut on = self.charts & bit != 0;
                            if ui.checkbox(&mut on, *head).changed() {
                                self.charts ^= bit;
                            }
                            if i % 3 == 2 {
                                ui.end_row();
                            }
                        }
                    });
                    ui.label(RichText::new("In web pages, PDF, Excel and printouts.").weak().small());
                });
                ui.end_row();
                ui.label("");
                ui.checkbox(&mut self.raw, "Exact byte counts instead of KB / MB / GB");
                ui.end_row();
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button(RichText::new("Save as…").strong()).clicked() {
                    self.msg = self.save(tree, groups);
                }
                if ui.button("Print…").on_hover_text("Opens the report in your browser with its print dialog").clicked() {
                    self.msg = print(tree, &self.scope(groups));
                }
            });
            if !self.msg.is_empty() {
                ui.label(&self.msg);
            }
        });
        self.open = open;
    }

    fn save(&self, tree: &sizecraft_core::Node, groups: &[GroupDef]) -> String {
        let Some(p) = rfd::FileDialog::new()
            .add_filter("Web page", &["html"])
            .add_filter("PDF", &["pdf"])
            .add_filter("Excel", &["xlsx"])
            .add_filter("CSV", &["csv"])
            .add_filter("XML", &["xml"])
            .add_filter("SQLite database", &["sqlite", "db"])
            .add_filter("JSON", &["json"])
            .add_filter("Text", &["txt"])
            .add_filter("Treemap picture (SVG)", &["svg"])
            .set_file_name("sizecraft-report.html")
            .save_file()
        else {
            return String::new();
        };
        let scope = self.scope(groups);
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        let bytes = match ext.as_str() {
            "json" => Ok(export::json(tree, &scope).into_bytes()),
            "txt" => Ok(export::text(tree, &scope).into_bytes()),
            "html" | "htm" => Ok(export::html(tree, &scope, false).into_bytes()),
            "xml" => Ok(export::xml(tree, &scope).into_bytes()),
            "xlsx" => export::xlsx(tree, &scope),
            "pdf" => Ok(export::pdf(tree, &scope)),
            "svg" => Ok(export::treemap_svg(tree, 1200.0, 800.0, &|n| n.size, groups).into_bytes()),
            "sqlite" | "db" => export::sqlite(tree, &scope, &p).map(|_| Vec::new()),
            _ => Ok(export::csv(tree, &scope).into_bytes()),
        };
        let r = bytes.and_then(|b| if b.is_empty() { Ok(()) } else { std::fs::write(&p, b).map_err(|e| e.to_string()) });
        match r {
            Ok(()) => format!("Saved {}", p.display()),
            Err(e) => format!("Export failed: {e}"),
        }
    }
}

/// Writes the report as a web page that opens the print dialog, and opens it.
pub fn print(tree: &sizecraft_core::Node, scope: &ReportScope) -> String {
    let p = std::env::temp_dir().join(format!("sizecraft-print-{}.html", std::process::id()));
    match std::fs::write(&p, export::html(tree, scope, true)) {
        Ok(()) => {
            open_file(&p);
            "The report opened in your browser.".into()
        }
        Err(e) => format!("Could not write {}: {e}", p.display()),
    }
}

/// Opens a file with its default program (Explorer started directly, no shell).
pub fn open_file(p: &std::path::Path) {
    let _ = std::process::Command::new("explorer.exe").arg(p).spawn();
}

// ---------------------------------------------------------------- settings

#[derive(Default)]
pub struct SettingsForm {
    pub open: bool,
    groups: Vec<(String, String)>,
    msg: String,
}

impl SettingsForm {
    pub fn open_with(&mut self, s: &Settings) {
        self.open = true;
        self.groups = s.groups.iter().map(|g| (g.name.clone(), g.extensions.join(" "))).collect();
        self.msg.clear();
    }

    /// Returns true when the settings were changed and saved.
    pub fn show(&mut self, ctx: &egui::Context, s: &mut Settings) -> bool {
        let mut open = self.open;
        let mut saved = false;
        egui::Window::new("Settings").open(&mut open).default_width(900.0).min_width(640.0).resizable(true).show(ctx, |ui| {
            ui.strong("File groups");
            ui.label(RichText::new("Extensions without dots, separated by spaces. The first group that lists an extension wins.").weak());
            let mut remove = None;
            egui::ScrollArea::vertical().max_height(420.0).auto_shrink([false, true]).show(ui, |ui| {
                for (i, (name, exts)) in self.groups.iter_mut().enumerate() {
                    ui.horizontal_top(|ui| {
                        ui.add(egui::TextEdit::singleline(name).desired_width(200.0));
                        // wraps instead of scrolling sideways, so the whole list stays readable
                        let w = (ui.available_width() - 36.0).max(200.0);
                        ui.add(egui::TextEdit::multiline(exts).desired_rows(1).desired_width(w));
                        if ui.small_button("✕").on_hover_text("Remove this group").clicked() {
                            remove = Some(i);
                        }
                    });
                }
            });
            if let Some(i) = remove {
                self.groups.remove(i);
            }
            ui.horizontal(|ui| {
                if ui.button("Add group").clicked() {
                    self.groups.push(("New group".into(), String::new()));
                }
                if ui.button("Reset to defaults").clicked() {
                    self.groups = default_groups().into_iter().map(|g| (g.name, g.extensions.join(" "))).collect();
                }
            });
            if !s.locked.is_empty() {
                ui.separator();
                ui.strong("Locked items");
                let mut unlock = None;
                for (i, p) in s.locked.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(p).monospace());
                        if ui.small_button("Unlock").clicked() {
                            unlock = Some(i);
                        }
                    });
                }
                if let Some(i) = unlock {
                    s.locked.remove(i);
                    let _ = s.save();
                    saved = true;
                }
            }
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button(RichText::new("Save").strong()).clicked() {
                    s.groups = self
                        .groups
                        .iter()
                        .filter(|(n, _)| !n.trim().is_empty())
                        .map(|(n, e)| GroupDef {
                            name: n.trim().to_string(),
                            extensions: e.split([' ', ',', ';', '\n', '\r', '\t']).map(|x| x.trim().trim_start_matches('.').to_lowercase()).filter(|x| !x.is_empty()).collect(),
                        })
                        .collect();
                    self.msg = match s.save() {
                        Ok(()) => "Saved.".into(),
                        Err(e) => format!("Could not save: {e}"),
                    };
                    saved = true;
                }
                ui.label(&self.msg);
            });
            ui.label(RichText::new(format!("Stored in {}", Settings::path().display())).weak().small());
        });
        self.open = open;
        saved
    }
}

// ---------------------------------------------------------------- connect

#[derive(Default)]
pub struct ConnectForm {
    pub open: bool,
    pub path: String,
    user: String,
    password: String,
}

impl ConnectForm {
    /// Returns (path, user, password) when the user pressed Connect.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<(String, String, String)> {
        let mut open = self.open;
        let mut go = None;
        egui::Window::new("Connect to a share as…").open(&mut open).resizable(false).show(ctx, |ui| {
            egui::Grid::new("conn").num_columns(2).show(ui, |ui| {
                ui.label("Share or server:");
                ui.add(egui::TextEdit::singleline(&mut self.path).hint_text("\\\\server\\share or \\\\server").desired_width(240.0));
                ui.end_row();
                ui.label("User:");
                ui.add(egui::TextEdit::singleline(&mut self.user).hint_text("DOMAIN\\user").desired_width(240.0));
                ui.end_row();
                ui.label("Password:");
                let r = ui.add(egui::TextEdit::singleline(&mut self.password).password(true).desired_width(240.0));
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    go = Some(());
                }
                ui.end_row();
            });
            ui.label(RichText::new("The connection lasts until you log off. The password is not stored.").weak());
            if ui.button(RichText::new("Connect and scan").strong()).clicked() {
                go = Some(());
            }
        });
        self.open = open;
        go.map(|_| {
            self.open = false;
            (self.path.trim().to_string(), self.user.trim().to_string(), std::mem::take(&mut self.password))
        })
    }
}

// ---------------------------------------------------------------- charts

/// Pie chart of buckets with a legend; at most 12 slices.
pub fn pie(ui: &mut Ui, buckets: &[Bucket]) {
    let slices = export::pie_slices(buckets);
    let total: u64 = slices.iter().map(|s| s.1).sum::<u64>().max(1);
    let side = ui.available_width().min(260.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(side), Sense::hover());
    let c = rect.center();
    let r = side / 2.0 - 4.0;
    let mut a0 = -std::f32::consts::FRAC_PI_2;
    let hover = resp.hover_pos();
    let mut tip = None;
    for (i, (label, v)) in slices.iter().enumerate() {
        let frac = *v as f32 / total as f32;
        let a1 = a0 + frac * std::f32::consts::TAU;
        let steps = ((frac * 120.0).ceil() as usize).max(2);
        let mut pts = vec![c];
        pts.extend((0..=steps).map(|k| {
            let a = a0 + (a1 - a0) * k as f32 / steps as f32;
            c + Vec2::new(a.cos(), a.sin()) * r
        }));
        let color = rgb(PALETTE[i % PALETTE.len()]);
        // one mesh per slice (a fan of triangles): slices over half a circle are not
        // convex, and separate anti-aliased triangles would show seams
        let mut mesh = egui::Mesh::default();
        for pt in &pts {
            mesh.colored_vertex(*pt, color);
        }
        for k in 1..pts.len() as u32 - 1 {
            mesh.add_triangle(0, k, k + 1);
        }
        ui.painter().add(Shape::mesh(mesh));
        if let Some(h) = hover {
            let d = h - c;
            let mut ang = d.y.atan2(d.x);
            while ang < a0 {
                ang += std::f32::consts::TAU;
            }
            if d.length() <= r && ang < a1 {
                tip = Some(format!("{label}\n{} ({:.1}%)", format::size(*v), frac * 100.0));
            }
        }
        a0 = a1;
    }
    if let Some(t) = tip {
        resp.on_hover_text_at_pointer(t);
    }
    for (i, (label, v)) in slices.iter().enumerate() {
        ui.horizontal(|ui| {
            let (sw, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
            ui.painter().rect_filled(sw, 2.0, rgb(PALETTE[i % PALETTE.len()]));
            ui.label(format!("{label}  {:.1}%", *v as f64 * 100.0 / total as f64));
        });
    }
}

/// Line chart of total size over the snapshots (and the current scan last).
pub fn growth(ui: &mut Ui, points: &[Totals]) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 180.0), Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 4.0, ui.visuals().faint_bg_color);
    if points.len() < 2 {
        p.text(rect.center(), egui::Align2::CENTER_CENTER, "Two or more snapshots show growth over time here.", egui::FontId::proportional(13.0), ui.visuals().weak_text_color());
        return;
    }
    let plot = rect.shrink2(Vec2::new(70.0, 22.0));
    let (t0, t1) = (points[0].taken_at as f64, points[points.len() - 1].taken_at.max(points[0].taken_at + 1) as f64);
    let maxv = points.iter().map(|t| t.size).max().unwrap_or(1).max(1) as f64 * 1.05;
    let pos = |t: &Totals| Pos2::new(plot.left() + ((t.taken_at as f64 - t0) / (t1 - t0)) as f32 * plot.width(), plot.bottom() - (t.size as f64 / maxv) as f32 * plot.height());
    let weak = ui.visuals().weak_text_color();
    for k in 0..=4 {
        let v = maxv * k as f64 / 4.0;
        let y = plot.bottom() - plot.height() * k as f32 / 4.0;
        p.line_segment([Pos2::new(plot.left(), y), Pos2::new(plot.right(), y)], Stroke::new(0.5, weak.gamma_multiply(0.4)));
        p.text(Pos2::new(plot.left() - 6.0, y), egui::Align2::RIGHT_CENTER, format::size(v as u64), egui::FontId::proportional(10.0), weak);
    }
    for (t, align) in [(&points[0], egui::Align2::LEFT_TOP), (&points[points.len() - 1], egui::Align2::RIGHT_TOP)] {
        p.text(Pos2::new(pos(t).x, plot.bottom() + 4.0), align, &format::date(t.taken_at)[..10], egui::FontId::proportional(10.0), weak);
    }
    let line: Vec<Pos2> = points.iter().map(pos).collect();
    p.add(Shape::line(line.clone(), Stroke::new(2.0, Color32::from_rgb(80, 140, 200))));
    let mut near: Option<(f32, &Totals)> = None;
    for (pt, t) in line.iter().zip(points) {
        p.circle_filled(*pt, 3.5, Color32::from_rgb(80, 140, 200));
        if let Some(h) = resp.hover_pos() {
            let d = (h.x - pt.x).abs();
            if near.is_none_or(|(b, _)| d < b) {
                near = Some((d, t));
            }
        }
    }
    if let Some((_, t)) = near {
        resp.on_hover_text_at_pointer(format!("{}\n{}  ({} files)", format::date(t.taken_at), format::size(t.size), t.files));
    }
}
