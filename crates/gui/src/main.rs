//! SizeCraft desktop app.
#![windows_subsystem = "windows"]

mod dialogs;
mod help;
mod sorting;
mod home;
mod photos_tab;
mod thumbs;
mod tree;
mod treemap;

use eframe::egui;
use egui::{Align, Color32, Layout, RichText, Sense, Ui, Vec2};
use egui_extras::{Column, TableBuilder};
use sizecraft_core::dupes::{self, DupeGroup, DupeOptions, DupeProgress};
use sizecraft_core::format::{self, is_under};
use sizecraft_core::settings::Settings;
use sizecraft_core::node::{Node, SortKey, join};
use sizecraft_core::snapshot::{self, Change, Snapshot, Totals};
use sizecraft_core::stats::{self, Bucket, FileRef};
use sizecraft_core::{ScanOptions, ScanProgress, search};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{Receiver, channel};
use std::sync::Arc;
use std::time::Instant;
use tree::{Action, Metric};

fn main() -> eframe::Result {
    let start = std::env::args().nth(1);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 800.0])
            .with_title("SizeCraft")
            // window and taskbar icon; the .exe's own icon comes from build.rs
            .with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../../../assets/icon.png")).unwrap_or_default()),
        ..Default::default()
    };
    eframe::run_native("SizeCraft", options, Box::new(move |cc| {
        // Plain-text labels would take the click (and show a text cursor) in table rows.
        cc.egui_ctx.all_styles_mut(|s| s.interaction.selectable_labels = false);
        let app = App::new(start);
        cc.egui_ctx.set_theme(theme_pref(&app.settings.theme));
        Ok(Box::new(app))
    }))
}

fn theme_pref(name: &str) -> egui::ThemePreference {
    match name {
        "dark" => egui::ThemePreference::Dark,
        "light" => egui::ThemePreference::Light,
        _ => egui::ThemePreference::System,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Drives,
    Cleanup,
    Programs,
    Basket,
    Tree,
    Top,
    Types,
    Groups,
    Age,
    Owners,
    Duplicates,
    Photos,
    Search,
    History,
}

struct ScanJob {
    progress: Arc<ScanProgress>,
    rx: Receiver<Result<Node, String>>,
    started: Instant,
}

struct DupeJob {
    progress: Arc<DupeProgress>,
    rx: Receiver<Vec<DupeGroup>>,
}

struct OwnersJob {
    cancel: Arc<std::sync::atomic::AtomicBool>,
    rx: Receiver<Option<Vec<Bucket>>>,
}

/// A change on disk waiting for the user's confirmation.
struct PendingOp {
    paths: Vec<String>,
    kind: OpKind,
}

enum OpKind {
    Recycle,
    Move(String),
    Compress(bool),
    Delete,
    /// Account name typed in the dialog.
    Owner(String),
    Copy(String),
    /// `paths[0]` is kept; the others become hard links to it.
    Link(String),
}

/// Result of work done on a background thread.
enum BgDone {
    /// Done: a status line, and folders scanned again (None: gone) to put in the tree.
    Message { text: String, refresh: Vec<(String, Option<Node>)> },
    Shares(String, Result<Vec<String>, String>),
    Opened(std::path::PathBuf, Result<Snapshot, String>),
    Connected(String, Result<(), String>),
}

#[derive(Default)]
struct StatsCache {
    types: Vec<Bucket>,
    groups: Vec<Bucket>,
    age: Vec<Bucket>,
    top: Vec<FileRef>,
}

struct App {
    basket: Vec<String>,
    cleanup: home::CleanupState,
    drives_view: home::DrivesState,
    programs: home::ProgramsState,
    photos: photos_tab::PhotosState,
    thumbs: thumbs::Thumbs,
    help_open: bool,
    about_open: bool,
    path_input: String,
    exclude_input: String,
    follow_links: bool,
    links_streams: bool,
    use_mft: bool,
    tree: Option<Arc<Node>>,
    scan: Option<ScanJob>,
    last_scan_secs: f64,
    tab: Tab,
    metric: Metric,
    sort: SortKey,
    /// The tree order is reversed (smallest, Z to A or oldest first).
    sort_rev: bool,
    expanded: HashSet<String>,
    rows: Option<Vec<tree::Row>>,
    selected: Option<String>,
    selected_idx: Vec<u32>,
    scroll_to: Option<usize>,
    stats: Option<StatsCache>,
    drives: Vec<String>,
    status: String,
    // duplicates
    dupe_min: SizeInput,
    dupe_pattern: String,
    dupe_job: Option<DupeJob>,
    dupe_result: Option<Vec<DupeGroup>>,
    owners_job: Option<OwnersJob>,
    owners: Option<Vec<Bucket>>,
    pending: Option<PendingOp>,
    /// Ctrl+click multi-selection (full paths).
    checked: Vec<String>,
    bg: Option<(String, Receiver<BgDone>)>,
    shares: Option<(String, Vec<String>)>,
    settings: Settings,
    schedule: dialogs::ScheduleForm,
    export: dialogs::ExportForm,
    settings_form: dialogs::SettingsForm,
    connect: dialogs::ConnectForm,
    /// Where the current tree came from when it was opened from a file.
    opened_from: Option<String>,
    // search
    q_filter: String,
    deepest: Option<(usize, String)>,
    q_name: String,
    q_min: SizeInput,
    q_older: String,
    q_newer: String,
    q_result: Vec<FileRef>,
    /// A quick find running in the background: its name and result.
    q_job: Option<(&'static str, Receiver<Vec<FileRef>>)>,
    // history
    history: Vec<PathBuf>,
    history_pick: Option<usize>,
    changes: Vec<Change>,
    totals: Vec<Totals>,
}

/// A number box with a unit dropdown (binary units, as everywhere in the app).
struct SizeInput {
    num: String,
    unit: usize,
}

impl SizeInput {
    const UNITS: [&str; 5] = ["Bytes", "KB", "MB", "GB", "TB"];

    fn new(num: &str, unit: usize) -> Self {
        Self { num: num.into(), unit }
    }

    fn ui(&mut self, ui: &mut Ui, id: &str, hint: &str) {
        ui.add(egui::TextEdit::singleline(&mut self.num).hint_text(hint).desired_width(50.0));
        egui::ComboBox::from_id_salt(id).width(64.0).selected_text(Self::UNITS[self.unit]).show_ui(ui, |ui| {
            for (i, u) in Self::UNITS.iter().enumerate() {
                ui.selectable_value(&mut self.unit, i, *u);
            }
        });
    }

    /// None when the box is empty or not a number.
    fn bytes(&self) -> Option<u64> {
        let n: f64 = self.num.trim().replace(',', ".").parse().ok()?;
        (n >= 0.0).then(|| (n * (1u64 << (10 * self.unit)) as f64) as u64)
    }
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

fn drives() -> Vec<String> {
    (b'A'..=b'Z')
        .map(|c| format!("{}:\\", c as char))
        .filter(|d| std::path::Path::new(d).exists())
        .collect()
}

/// Scans `paths` again after a change: a file stands for its folder, folders
/// inside another listed one are left to it, and a path that is gone is None.
fn measure(paths: Vec<String>, opts: &ScanOptions) -> Vec<(String, Option<Node>)> {
    let mut dirs: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for p in paths {
        let path = std::path::Path::new(&p);
        if !path.exists() {
            out.push((p, None));
        } else if path.is_dir() {
            dirs.push(p);
        } else if let Some(d) = path.parent() {
            dirs.push(d.to_string_lossy().into_owned());
        }
    }
    dirs.sort_by_key(|d| d.len());
    let mut kept: Vec<String> = Vec::new();
    for d in dirs {
        if !kept.iter().any(|k| is_under(&d, k)) {
            kept.push(d);
        }
    }
    for d in kept {
        let n = sizecraft_core::scan(std::path::Path::new(&d), opts, &ScanProgress::default());
        out.push((d, Some(n)));
    }
    out
}

/// Opens Explorer on the item's folder with the item selected, in the
/// background so a slow Explorer does not hold up the window. Falls back to
/// `explorer /select` (started directly, not through a shell; Windows paths
/// cannot contain `"`).
fn reveal(path: &str) {
    let path = path.to_string();
    std::thread::spawn(move || {
        if sizecraft_core::show_in_explorer(std::path::Path::new(&path)).is_ok() {
            return;
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let _ = std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{path}\"")).spawn();
        }
    });
}

impl App {
    fn new(start: Option<String>) -> Self {
        let settings = Settings::load();
        let mut app = App {
            basket: Vec::new(),
            cleanup: Default::default(),
            drives_view: Default::default(),
            programs: Default::default(),
            photos: Default::default(),
            thumbs: Default::default(),
            help_open: false,
            about_open: false,
            path_input: start.clone().unwrap_or_else(|| "C:\\".into()),
            exclude_input: settings.exclude.join("; "),
            follow_links: false,
            links_streams: false,
            use_mft: false,
            tree: None,
            scan: None,
            last_scan_secs: 0.0,
            tab: if start.is_some() { Tab::Tree } else { Tab::Drives },
            metric: Metric::Size,
            sort: SortKey::Size,
            sort_rev: false,
            expanded: HashSet::new(),
            rows: None,
            selected: None,
            selected_idx: Vec::new(),
            scroll_to: None,
            stats: None,
            drives: drives(),
            status: "Choose a folder or drive and press Scan.".into(),
            dupe_min: SizeInput::new("1", 2),
            dupe_pattern: String::new(),
            dupe_job: None,
            dupe_result: None,
            owners_job: None,
            owners: None,
            pending: None,
            checked: Vec::new(),
            bg: None,
            shares: None,
            settings,
            schedule: Default::default(),
            export: Default::default(),
            settings_form: Default::default(),
            connect: Default::default(),
            opened_from: None,
            q_filter: String::new(),
            deepest: None,
            q_name: String::new(),
            q_min: SizeInput::new("", 2),
            q_older: String::new(),
            q_newer: String::new(),
            q_result: Vec::new(),
            q_job: None,
            history: Vec::new(),
            history_pick: None,
            changes: Vec::new(),
            totals: Vec::new(),
        };
        if start.is_some() {
            app.start_scan();
        }
        app
    }

    fn start_scan(&mut self) {
        if self.scan.is_some() {
            return;
        }
        if matches!(self.tab, Tab::Drives | Tab::Cleanup | Tab::Programs | Tab::Basket) {
            self.tab = Tab::Tree;
        }
        let roots = sizecraft_core::split_roots(&self.path_input);
        if roots.is_empty() {
            self.status = "Type a folder, a drive or several separated by ';'.".into();
            return;
        }
        let input = roots[0].to_string_lossy().trim_end_matches('\\').to_string();
        if roots.len() == 1 && input.starts_with("\\\\") && !input[2..].contains('\\') {
            if self.bg.is_none() {
                let (tx, rx) = channel();
                let server = input.clone();
                std::thread::spawn(move || {
                    let r = sizecraft_core::list_shares(&server).map_err(|e| e.to_string());
                    let _ = tx.send(BgDone::Shares(server, r));
                });
                self.bg = Some((format!("Listing shares on {input}…"), rx));
            }
            return;
        }
        self.save_exclude();
        let opts = ScanOptions { use_mft: self.use_mft, ..self.scan_options() };
        let progress = Arc::new(ScanProgress::default());
        let (tx, rx) = channel();
        let p = progress.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Ok(sizecraft_core::scan_many(&roots, &opts, &p)));
        });
        self.scan = Some(ScanJob { progress, rx, started: Instant::now() });
        self.opened_from = None;
        self.status = "Scanning...".into();
    }

    /// The exclude box is the global exclude filter: keep it in the settings.
    fn save_exclude(&mut self) {
        let list: Vec<String> = self.exclude_input.split(';').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect();
        if list != self.settings.exclude {
            self.settings.exclude = list;
            let _ = self.settings.save();
        }
    }

    /// The options of a scan from the folder box (without the MFT reader,
    /// which reads whole drives: for updating single folders).
    fn scan_options(&self) -> ScanOptions {
        ScanOptions {
            follow_reparse_points: self.follow_links,
            track_hard_links_and_ads: self.links_streams,
            exclude: self.settings.exclude.clone(),
            ..Default::default()
        }
    }

    /// Scans folders again in the background after a change, then shows `text`.
    fn refresh_later(&mut self, paths: Vec<String>, text: String) {
        let opts = self.scan_options();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let refresh = measure(paths, &opts);
            let _ = tx.send(BgDone::Message { text, refresh });
        });
        self.bg = Some(("Updating sizes…".into(), rx));
    }

    /// Puts folders scanned again into the tree, instead of scanning everything again.
    fn apply_refresh(&mut self, list: Vec<(String, Option<Node>)>) {
        if list.is_empty() {
            return;
        }
        for (p, n) in list {
            let Some(mut n) = n else {
                self.forget(&p);
                continue;
            };
            let Some(t) = &mut self.tree else { return };
            let Some(parts) = t.rel_parts(&p) else { continue };
            if self.sort != SortKey::Size || self.sort_rev {
                n.sort_dir(self.sort, self.sort_rev);
            }
            let t = Arc::make_mut(t);
            if parts.is_empty() {
                n.name = t.name.clone();
                *t = n;
            } else {
                t.replace(&parts, n);
            }
        }
        self.select_path_keep();
        self.rows = None;
        self.stats = None;
        self.owners = None;
    }

    fn set_tree(&mut self, mut node: Node) {
        if self.sort != SortKey::Size || self.sort_rev {
            node.sort_dir(self.sort, self.sort_rev);
        }
        self.selected = Some(node.name.clone());
        self.selected_idx.clear();
        self.expanded.clear();
        // the first level is shown open
        self.tree = Some(Arc::new(node));
        self.rows = None;
        self.stats = None;
        self.dupe_result = None;
        self.checked.clear();
        if let Some(j) = self.owners_job.take() {
            j.cancel.store(true, Relaxed);
        }
        self.owners = None;
        self.q_result.clear();
        self.deepest = None;
        self.changes.clear();
        self.refresh_history();
    }

    fn refresh_history(&mut self) {
        let root = self.tree.as_ref().map(|t| t.display_name()).unwrap_or_default();
        self.history = if root.is_empty() { Vec::new() } else { snapshot::list_history(&root, &snapshot::history_dir()) };
        self.totals = if root.is_empty() { Vec::new() } else { snapshot::history_totals(&root, &snapshot::history_dir()) };
        self.history_pick = None;
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(job) = &self.scan {
            if let Ok(res) = job.rx.try_recv() {
                let node = match res {
                    Ok(n) => n,
                    Err(e) => {
                        self.status = if job.progress.cancelled() { "Stopped.".into() } else { format!("Scan failed: {e}") };
                        self.scan = None;
                        return;
                    }
                };
                self.last_scan_secs = job.started.elapsed().as_secs_f64();
                let cancelled = job.progress.cancelled();
                let notice = job.progress.notice.lock().map(|n| n.clone()).unwrap_or_default();
                self.status = format!(
                    "{}{} files, {} folders, {} ({} allocated) in {:.1} s{}",
                    if cancelled { "Stopped: partial result. " } else { "" },
                    node.files,
                    node.dirs,
                    format::size(node.size),
                    format::size(node.allocated),
                    self.last_scan_secs,
                    if node.errors > 0 { format!(", {} folders not readable", node.errors) } else { String::new() }
                );
                if !notice.is_empty() {
                    self.status = format!("{notice}. {}", self.status);
                }
                self.scan = None;
                self.set_tree(node);
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
        if let Some((_, rx)) = &self.bg {
            match rx.try_recv() {
                Ok(BgDone::Message { text, refresh }) => {
                    self.bg = None;
                    self.basket.retain(|p| std::path::Path::new(p).exists());
                    self.owners = None; // owners may have changed
                    self.status = text;
                    self.apply_refresh(refresh);
                }
                Ok(BgDone::Opened(file, r)) => {
                    self.bg = None;
                    match r {
                        Ok(snap) => {
                            self.status = format!(
                                "Opened {}: scan of {} from {}{}. Press Scan to scan it again.",
                                file.display(),
                                snap.root,
                                format::date(snap.taken_at),
                                if snap.format < 2 { " (folders only)" } else { "" }
                            );
                            self.set_tree(snap.tree);
                            self.path_input = self.tree.as_ref().map(|t| t.display_name()).unwrap_or_default();
                            self.opened_from = Some(file.display().to_string());
                        }
                        Err(e) => self.status = format!("Could not open {}: {e}", file.display()),
                    }
                }
                Ok(BgDone::Connected(path, r)) => {
                    self.bg = None;
                    match r {
                        Ok(()) => {
                            self.path_input = path;
                            self.start_scan();
                        }
                        Err(e) => self.status = format!("Could not connect to {path}: {e}"),
                    }
                }
                Ok(BgDone::Shares(server, r)) => {
                    self.bg = None;
                    match r {
                        Ok(list) => {
                            self.status = if list.is_empty() {
                                format!("No disk shares visible on {server}.")
                            } else {
                                format!("{} shares on {server}. Click one to scan it.", list.len())
                            };
                            self.shares = Some((server, list));
                        }
                        Err(e) => {
                            self.status = format!("Could not list shares on {server}: {e}. Try File → Connect to a share as….");
                            self.connect.path = server;
                        }
                    }
                }
                Err(_) => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
            }
        }
        if let Some(job) = &self.owners_job {
            if let Ok(r) = job.rx.try_recv() {
                self.owners = r;
                self.owners_job = None;
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
        if let Some(job) = &self.dupe_job {
            if let Ok(groups) = job.rx.try_recv() {
                self.dupe_result = Some(groups);
                self.dupe_job = None;
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
    }

    fn apply(&mut self, actions: Vec<Action>, ctx: &egui::Context) {
        for a in actions {
            match a {
                Action::Toggle(p) => {
                    let k = tree::key(&p);
                    if !self.expanded.remove(&k) {
                        self.expanded.insert(k);
                    }
                    self.rows = None;
                }
                Action::Select(p, idx) => {
                    self.selected = Some(p);
                    self.selected_idx = idx;
                    self.checked.clear();
                }
                Action::Check(p) => {
                    if self.checked.is_empty() {
                        // like Explorer: the current selection joins the multi-selection
                        if let (Some(sel), Some(t)) = (&self.selected, &self.tree) {
                            if !sel.eq_ignore_ascii_case(&t.name) && !sel.eq_ignore_ascii_case(&p) {
                                self.checked.push(sel.clone());
                            }
                        }
                    }
                    match self.checked.iter().position(|c| c.eq_ignore_ascii_case(&p)) {
                        Some(i) => {
                            self.checked.remove(i);
                        }
                        None => self.checked.push(p),
                    }
                }
                Action::Delete(p) => self.pend(&p, OpKind::Delete),
                Action::Owner(p) => self.pend(&p, OpKind::Owner(sizecraft_core::schedule::current_user())),
                Action::Compress(p, on) => self.pend(&p, OpKind::Compress(on)),
                Action::CopyTo(p) => {
                    if let Some(d) = rfd::FileDialog::new().set_title("Copy to folder").pick_folder() {
                        self.pend(&p, OpKind::Copy(d.to_string_lossy().into_owned()));
                    }
                }
                Action::Lock(p, on) => {
                    self.settings.locked.retain(|l| !l.eq_ignore_ascii_case(&p));
                    if on {
                        self.settings.locked.push(p.clone());
                    }
                    self.status = match self.settings.save() {
                        Ok(()) if on => format!("Locked {p}: file operations will skip it and the folders it is in."),
                        Ok(()) => format!("Unlocked {p}."),
                        Err(e) => format!("Could not save the lock: {e}"),
                    };
                }
                Action::SelectAll(dir) => {
                    if let Some(t) = &self.tree {
                        if let Some(n) = t.rel_parts(&dir).and_then(|parts| t.find(&parts)) {
                            self.checked = n.children.iter().map(|c| join(&dir, &c.name)).collect();
                        }
                    }
                }
                Action::ClearSelection => self.checked.clear(),
                Action::Basket(p) => self.add_to_basket(&p),
                Action::Sort(s) => {
                    // the same column again reverses the order
                    self.sort_rev = s == self.sort && !self.sort_rev;
                    self.sort = s;
                    if let Some(t) = &mut self.tree {
                        Arc::make_mut(t).sort_dir(s, self.sort_rev);
                    }
                    self.rows = None;
                    self.select_path_keep();
                }
                Action::Reveal(p) => reveal(&p),
                Action::Copy(p) => ctx.copy_text(p),
                Action::Rescan(p) => {
                    self.path_input = p;
                    self.start_scan();
                }
                Action::Recycle(p) => self.pend(&p, OpKind::Recycle),
                Action::MoveTo(p) => {
                    if let Some(d) = rfd::FileDialog::new().set_title("Move to folder").pick_folder() {
                        self.pend(&p, OpKind::Move(d.to_string_lossy().into_owned()));
                    }
                }
            }
        }
    }

    /// The items an action on `path` applies to: the multi-selection when
    /// `path` is part of it (minus items inside other selected folders), else `path`.
    fn targets(&self, path: &str) -> Vec<String> {
        if !self.checked.iter().any(|c| c.eq_ignore_ascii_case(path)) {
            return vec![path.to_string()];
        }
        self.checked
            .iter()
            .filter(|p| !self.checked.iter().any(|q| q.len() < p.len() && is_under(p, q)))
            .cloned()
            .collect()
    }

    /// Queues `kind` for the confirmation dialog, leaving out locked items.
    fn pend(&mut self, path: &str, kind: OpKind) {
        let all = self.targets(path);
        let n = all.len();
        let paths: Vec<String> = all.into_iter().filter(|p| !self.settings.touches_locked(p)).collect();
        if paths.len() < n {
            self.status = format!("{} locked item(s) left out (a locked item, or a folder with one inside).", n - paths.len());
        }
        if !paths.is_empty() {
            self.pending = Some(PendingOp { paths, kind });
        }
    }

    /// Asks before changing anything on disk, then runs the operation.
    fn confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some(op) = &mut self.pending else { return };
        let (mut yes, mut no) = (false, false);
        let (title, button, note) = match &op.kind {
            OpKind::Recycle => ("Move to Recycle Bin", "Move to Recycle Bin".to_string(),
                "You can restore items from the Recycle Bin. Windows asks first if an item is too big for the bin.".to_string()),
            OpKind::Move(d) => ("Move", "Move".to_string(), format!("Into {d}. You can undo this in Explorer (Ctrl+Z).")),
            OpKind::Copy(d) => ("Copy", "Copy".to_string(), format!("Into {d}. Windows asks before replacing anything there.")),
            OpKind::Compress(true) => ("Compress with NTFS", "Compress".to_string(),
                "Folders are compressed with everything in them. Files stay readable; the folder is scanned again afterwards.".to_string()),
            OpKind::Compress(false) => ("Uncompress", "Uncompress".to_string(), "The folder is scanned again afterwards.".to_string()),
            OpKind::Delete => ("Delete permanently", "Delete permanently".to_string(),
                "These items are deleted for good. They do not go to the Recycle Bin and cannot be restored. \
                 Junctions and links inside folders are removed themselves; what they point to is kept.".to_string()),
            OpKind::Owner(_) => ("Change owner", "Change owner".to_string(),
                "Folders change with everything in them. Needs administrator rights for items you do not own.".to_string()),
            OpKind::Link(_) => ("Replace copies with hard links", "Replace with hard links".to_string(),
                format!("The first file is kept. Each other copy is checked again and then replaced by a hard link to it, \
                    so all {} names share one file: changing one changes them all. Each copy loses its own dates and attributes.", op.paths.len())),
        };
        egui::Modal::new(egui::Id::unique("confirm")).show(ctx, |ui| {
            ui.set_max_width(560.0);
            ui.heading(title);
            ui.add_space(4.0);
            egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                for (i, p) in op.paths.iter().enumerate() {
                    let t = RichText::new(p).monospace();
                    ui.label(if matches!(op.kind, OpKind::Link(_)) && i == 0 { t.strong() } else { t });
                }
            });
            if matches!(op.kind, OpKind::Delete | OpKind::Recycle | OpKind::Move(_)) {
                // a look at what goes, before it goes
                ui.horizontal_wrapped(|ui| {
                    for p in op.paths.iter().take(8) {
                        self.thumbs.show(ui, p, 72.0);
                    }
                    if op.paths.len() > 8 {
                        ui.label(RichText::new(format!("and {} more", op.paths.len() - 8)).weak());
                    }
                });
            }
            ui.add_space(4.0);
            ui.label(note);
            if let OpKind::Owner(acct) = &mut op.kind {
                ui.horizontal(|ui| {
                    ui.label("New owner:");
                    ui.add(egui::TextEdit::singleline(acct).desired_width(260.0));
                    if ui.small_button("Administrators").clicked() {
                        *acct = "BUILTIN\\Administrators".into();
                    }
                });
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                yes = ui.button(RichText::new(button).strong()).clicked();
                no = ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape));
            });
        });
        if no {
            self.pending = None;
        }
        if !yes {
            return;
        }
        let op = self.pending.take().unwrap();
        match op.kind {
            OpKind::Delete => {
                let failed = sizecraft_core::delete_permanently(&op.paths);
                let gone: Vec<&String> = op.paths.iter().filter(|p| !std::path::Path::new(p).exists()).collect();
                for p in &gone {
                    self.forget(p);
                }
                self.checked.clear();
                self.status = format!("{} of {} items deleted permanently.", gone.len(), op.paths.len());
                if let Some((p, e)) = failed.first() {
                    self.status += &format!(" {} items could not be deleted, e.g. {p}: {e}", failed.len());
                    // Folders that were partly deleted changed size: look at them again.
                    let left: Vec<String> = op.paths.iter().filter(|p| !gone.contains(p)).cloned().collect();
                    if !left.is_empty() {
                        let text = self.status.clone();
                        self.refresh_later(left, text);
                    }
                }
            }
            OpKind::Owner(acct) => {
                let (tx, rx) = channel();
                let paths = op.paths;
                std::thread::spawn(move || {
                    let failed: Vec<_> = paths.iter().flat_map(|p| sizecraft_core::set_owner(std::path::Path::new(p), &acct)).collect();
                    let text = match failed.first() {
                        None => format!("Owner changed to {acct}."),
                        Some((p, e)) => format!("{} items could not be changed, e.g. {p}: {e}", failed.len()),
                    };
                    let _ = tx.send(BgDone::Message { text, refresh: Vec::new() });
                });
                self.owners = None;
                self.bg = Some(("Changing owner…".into(), rx));
            }
            OpKind::Recycle | OpKind::Move(_) => {
                let res = match &op.kind {
                    OpKind::Move(d) => sizecraft_core::move_to(&op.paths, d),
                    _ => sizecraft_core::recycle(&op.paths),
                };
                // Forget whatever is gone, even if the shell stopped part way.
                let gone: Vec<&String> = op.paths.iter().filter(|p| !std::path::Path::new(p).exists()).collect();
                for p in &gone {
                    self.forget(p);
                }
                self.checked.clear();
                self.status = format!(
                    "{} of {} items {}.",
                    gone.len(),
                    op.paths.len(),
                    if let OpKind::Move(d) = &op.kind { format!("moved to {d}; scan again to see them there") } else { "moved to the Recycle Bin".into() }
                );
                if let Err(e) = res {
                    if e.kind() != std::io::ErrorKind::Interrupted {
                        rfd::MessageDialog::new().set_title("Could not complete the operation").set_description(e.to_string()).show();
                    }
                }
            }
            OpKind::Copy(dest) => {
                let r = sizecraft_core::copy_to(&op.paths, &dest);
                self.checked.clear();
                self.status = match r {
                    Ok(()) => format!("{} items copied to {dest}.", op.paths.len()),
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => "Copying was cancelled.".into(),
                    Err(e) => format!("Copying failed: {e}"),
                };
                if self.tree.as_ref().is_some_and(|t| t.rel_parts(&dest).is_some()) {
                    self.status += " The copies are inside the scanned folder: scan again to count them.";
                }
            }
            OpKind::Compress(on) => {
                let (tx, rx) = channel();
                let paths = op.paths;
                let opts = self.scan_options();
                std::thread::spawn(move || {
                    let failed: Vec<_> = paths.iter().flat_map(|p| sizecraft_core::set_compression(std::path::Path::new(p), on)).collect();
                    let text = match failed.first() {
                        None => format!("{} done.", if on { "Compression" } else { "Uncompression" }),
                        Some((p, e)) => format!("{} items could not be changed, e.g. {p}: {e}", failed.len()),
                    };
                    let refresh = measure(paths, &opts);
                    let _ = tx.send(BgDone::Message { text, refresh });
                });
                self.bg = Some((if on { "Compressing…".into() } else { "Uncompressing…".into() }, rx));
            }
            OpKind::Link(hash) => {
                let (tx, rx) = channel();
                let paths = op.paths;
                if let Some(groups) = &mut self.dupe_result {
                    groups.retain(|g| g.hash != hash);
                }
                std::thread::spawn(move || {
                    let res = dupes::replace_with_links(&paths[0], &paths[1..], &hash);
                    let ok = res.iter().filter(|(_, r)| r.is_ok()).count();
                    let mut text = format!("{ok} of {} copies replaced with hard links to {}.", res.len(), paths[0]);
                    if let Some((p, Err(e))) = res.iter().find(|(_, r)| r.is_err()) {
                        text += &format!(" Not replaced: {p}: {e}");
                    }
                    let _ = tx.send(BgDone::Message { text, refresh: Vec::new() });
                });
                self.bg = Some(("Checking and linking copies…".into(), rx));
            }
        }
    }

    /// Drops a path that no longer exists from the tree and from results that list it.
    fn forget(&mut self, path: &str) {
        self.basket.retain(|b| !is_under(b, path));
        let Some(t) = &mut self.tree else { return };
        let Some(parts) = t.rel_parts(path) else { return };
        if parts.is_empty() || Arc::make_mut(t).remove(&parts).is_none() {
            return;
        }
        let under = |p: &str| is_under(p, path);
        if let Some(groups) = &mut self.dupe_result {
            for g in groups.iter_mut() {
                g.paths.retain(|p| !under(p));
            }
            groups.retain(|g| g.paths.len() > 1);
        }
        self.q_result.retain(|f| !under(&f.path));
        if let Some(groups) = &mut self.photos.result {
            for g in groups.iter_mut() {
                g.retain(|f| !under(&f.0));
            }
            groups.retain(|g| g.len() > 1);
        }
        self.checked.retain(|p| !under(p));
        if self.selected.as_deref().is_some_and(under) {
            self.selected = path.rfind('\\').map(|i| path[..i].to_string());
        }
        self.select_path_keep();
        self.rows = None;
        self.stats = None;
        self.owners = None;
    }

    /// After a re-sort the index path of the selection changes; find it again by path.
    fn select_path_keep(&mut self) {
        let (Some(t), Some(sel)) = (&self.tree, &self.selected) else { return };
        let mut idx = Vec::new();
        let mut n: &Node = t;
        for part in t.rel_parts(sel).unwrap_or_default() {
            match n.children.iter().position(|c| c.name.eq_ignore_ascii_case(part)) {
                Some(i) => {
                    idx.push(i as u32);
                    n = &n.children[i];
                }
                None => break,
            }
        }
        self.selected_idx = idx;
    }

    /// Selects a node from the treemap and expands the tree down to it.
    fn select_from_map(&mut self, base_idx: &[u32], rel: &[u32]) {
        let Some(t) = &self.tree else { return };
        let mut idx = base_idx.to_vec();
        idx.extend_from_slice(rel);
        let mut path = t.name.clone();
        let mut n: &Node = t;
        for &i in &idx {
            n = &n.children[i as usize];
            path = join(&path, &n.name);
            if n.is_dir {
                self.expanded.insert(tree::key(&path));
            }
        }
        // a file's own key is never used; a folder's own expansion is kept
        self.selected = Some(path.clone());
        self.selected_idx = idx;
        self.rows = None;
        let rows = tree::rows(t, &self.expanded);
        self.scroll_to = rows.iter().position(|r| r.path.eq_ignore_ascii_case(&path));
        self.rows = Some(rows);
    }

    fn menus(&mut self, ui: &mut Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.button("Open saved scan…").clicked() {
                    ui.close();
                    if let Some(f) = rfd::FileDialog::new().add_filter("SizeCraft scan", &["json"]).pick_file() {
                        let (tx, rx) = channel();
                        let file = f.clone();
                        std::thread::spawn(move || {
                            let r = Snapshot::load(&file).map_err(|e| e.to_string());
                            let _ = tx.send(BgDone::Opened(file, r));
                        });
                        self.bg = Some((format!("Opening {}…", f.display()), rx));
                    }
                }
                let have = self.tree.is_some();
                if ui.add_enabled(have, egui::Button::new("Save scan…")).on_hover_text("The whole scan, files included, to open again later").clicked() {
                    ui.close();
                    if let (Some(t), Some(f)) = (self.tree.clone(), rfd::FileDialog::new().add_filter("SizeCraft scan", &["json"]).set_file_name("scan.json").save_file()) {
                        let (tx, rx) = channel();
                        std::thread::spawn(move || {
                            let text = match Snapshot::full(&t, now()).save(&f) {
                                Ok(()) => format!("Scan saved to {}.", f.display()),
                                Err(e) => format!("Could not save {}: {e}", f.display()),
                            };
                            let _ = tx.send(BgDone::Message { text, refresh: Vec::new() });
                        });
                        self.bg = Some(("Saving the scan…".into(), rx));
                    }
                }
                if ui.add_enabled(have, egui::Button::new("Export or print…")).clicked() {
                    ui.close();
                    self.export.open = true;
                    self.export.msg.clear();
                }
                ui.separator();
                if ui.button("Connect to a share as…").clicked() {
                    ui.close();
                    if self.connect.path.is_empty() && self.path_input.starts_with("\\\\") {
                        self.connect.path = self.path_input.clone();
                    }
                    self.connect.open = true;
                }
            });
            ui.menu_button("Tools", |ui| {
                if ui.button("Scheduled scans…").clicked() {
                    ui.close();
                    self.schedule.open = true;
                    if self.schedule.folders.is_empty() {
                        self.schedule.folders = self.tree.as_ref().map_or(self.path_input.clone(), |t| t.display_name());
                    }
                    self.schedule.reload();
                }
                if ui.add_enabled(self.bg.is_none(), egui::Button::new("Empty Recycle Bin…")).clicked() {
                    ui.close();
                    let (tx, rx) = channel();
                    std::thread::spawn(move || {
                        let before = sizecraft_core::recycle_bin_size();
                        let text = match sizecraft_core::empty_recycle_bin() {
                            Ok(()) => {
                                let freed = before.zip(sizecraft_core::recycle_bin_size()).map_or(0, |(b, a)| b.0.saturating_sub(a.0));
                                if freed > 0 { format!("Recycle Bin emptied: {} freed.", format::size(freed)) } else { "The Recycle Bin was not emptied.".into() }
                            }
                            Err(e) => e.to_string(),
                        };
                        let _ = tx.send(BgDone::Message { text, refresh: Vec::new() });
                    });
                    self.bg = Some(("Emptying the Recycle Bin…".into(), rx));
                }
                ui.separator();
                ui.menu_button("Theme", |ui| {
                    for (key, label) in [("system", "Like Windows"), ("light", "Light"), ("dark", "Dark")] {
                        if ui.radio(self.settings.theme == key, label).clicked() {
                            self.settings.theme = key.into();
                            ui.ctx().set_theme(theme_pref(key));
                            if let Err(e) = self.settings.save() {
                                self.status = format!("Could not save the theme: {e}");
                            }
                            ui.close();
                        }
                    }
                });
                if ui.button("Settings…").clicked() {
                    ui.close();
                    self.settings_form.open_with(&self.settings);
                }
            });
            if ui.button("Help").clicked() {
                self.help_open = true;
            }
            if ui.button("About").clicked() {
                self.about_open = true;
            }
            if let Some(f) = &self.opened_from {
                ui.label(RichText::new(format!("Saved scan: {f}")).weak());
            }
        });
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label("Folder:");
            let resp = ui.add(egui::TextEdit::singleline(&mut self.path_input).desired_width(360.0))
                .on_hover_text("A folder, a drive, a share (\\\\server\\share), or just \\\\server to list its shares. Several folders separated by ';' are shown as one view.");
            let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.button("Browse…").clicked() {
                if let Some(p) = rfd::FileDialog::new().pick_folder() {
                    self.path_input = p.to_string_lossy().into_owned();
                    self.start_scan();
                }
            }
            if self.scan.is_some() {
                if ui.button("⏹ Stop").clicked() {
                    if let Some(j) = &self.scan {
                        j.progress.cancel();
                    }
                }
            } else if ui.button(RichText::new("▶ Scan").strong()).clicked() || enter {
                self.start_scan();
            }
            ui.separator();
            for d in self.drives.clone() {
                if ui.small_button(&d).on_hover_text(format!("Scan {d}")).clicked() {
                    self.path_input = d;
                    self.start_scan();
                }
            }
        });
        if let Some((server, list)) = self.shares.clone() {
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("Shares on {server}:"));
                if list.is_empty() {
                    ui.label(RichText::new("none visible").weak());
                }
                for s in list {
                    if ui.small_button(s.rsplit('\\').next().unwrap_or(&s)).on_hover_text(format!("Scan {s}")).clicked() {
                        self.path_input = s;
                        self.start_scan();
                    }
                }
                if ui.small_button("✕").clicked() {
                    self.shares = None;
                }
            });
        }
        ui.horizontal(|ui| {
            ui.label("Show:");
            ui.selectable_value(&mut self.metric, Metric::Size, "Size");
            ui.selectable_value(&mut self.metric, Metric::Allocated, "Allocated");
            ui.selectable_value(&mut self.metric, Metric::Files, "File count");
            ui.separator();
            ui.label("Always exclude:");
            let ex = ui
                .add(egui::TextEdit::singleline(&mut self.exclude_input).hint_text("e.g. node_modules; *.tmp; C:\\Windows\\WinSxS").desired_width(200.0))
                .on_hover_text("Global exclude filter, kept for every scan (also scheduled ones). Names with * and ?, or full paths when the pattern has a '\\'.");
            if ex.lost_focus() {
                self.save_exclude();
            }
            ui.checkbox(&mut self.follow_links, "Follow junctions and links");
            ui.checkbox(&mut self.links_streams, "Hard links and streams")
                .on_hover_text("Add alternate data streams to allocated size and split it across hard links. Opens every file, so scans are slower.");
            ui.checkbox(&mut self.use_mft, "Fast NTFS scan (MFT)").on_hover_text(
                "Read the drive's master file table in one pass. Much faster for whole drives; slower for small folders. \
                 Needs SizeCraft to run as administrator and a local NTFS drive, otherwise the normal scan is used.",
            );
        });
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            if let Some(job) = &self.scan {
                ui.spinner();
                let cur = job.progress.current.lock().map(|c| c.clone()).unwrap_or_default();
                ui.label(format!(
                    "{} files, {} folders, {} — {:.0} s — {}",
                    job.progress.files.load(Relaxed),
                    job.progress.dirs.load(Relaxed),
                    format::size(job.progress.bytes.load(Relaxed)),
                    job.started.elapsed().as_secs_f64(),
                    cur
                ));
            } else if let Some((label, _)) = &self.bg {
                ui.spinner();
                ui.label(label);
            } else {
                ui.label(&self.status);
            }
            if !self.checked.is_empty() {
                ui.separator();
                ui.label(format!("{} selected (Ctrl+click)", self.checked.len()));
            }
        });
    }

    fn tabs(&mut self, ui: &mut Ui) {
        let basket = if self.basket.is_empty() { "Delete basket".to_string() } else { format!("Delete basket ({})", self.basket.len()) };
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.tab, Tab::Drives, "Drives");
            ui.selectable_value(&mut self.tab, Tab::Cleanup, "Clean up");
            ui.selectable_value(&mut self.tab, Tab::Programs, "Programs & games");
            ui.separator();
            for (t, label) in [
                (Tab::Tree, "Folder tree"),
                (Tab::Top, "Largest files"),
                (Tab::Types, "Extensions"),
                (Tab::Groups, "File groups"),
                (Tab::Age, "Age of files"),
                (Tab::Owners, "Owners"),
                (Tab::Duplicates, "Duplicates"),
                (Tab::Photos, "Similar photos"),
                (Tab::Search, "Search"),
                (Tab::History, "History"),
            ] {
                ui.selectable_value(&mut self.tab, t, label);
            }
            ui.separator();
            ui.selectable_value(&mut self.tab, Tab::Basket, basket);
        });
        ui.separator();
    }

    fn stats(&mut self) -> &StatsCache {
        if self.stats.is_none() {
            let t = self.tree.as_ref().unwrap();
            self.stats = Some(StatsCache {
                types: stats::extensions(t),
                groups: stats::groups(t, &self.settings.groups),
                age: stats::age(t, now()),
                top: stats::top_files(t, &t.name, 200),
            });
        }
        self.stats.as_ref().unwrap()
    }
}

fn bucket_table(ui: &mut Ui, id: &str, rows: &[Bucket], total: u64, label: &str) {
    let total = total.max(1);
    let heads = [label, "Share", "Size", "Allocated", "Files"];
    let order = sorting::order(ui, id, rows, |b, c| match c {
        0 => sorting::text(&b.label),
        1 | 2 => sorting::num(b.size as f64),
        3 => sorting::num(b.allocated as f64),
        _ => sorting::num(b.files as f64),
    });
    TableBuilder::new(ui)
        .id_salt(id)
        .striped(true)
        .cell_layout(Layout::left_to_right(Align::Center))
        .column(Column::initial(220.0).clip(true))
        .column(Column::initial(200.0))
        .column(Column::initial(90.0))
        .column(Column::initial(90.0))
        .column(Column::initial(80.0))
        .column(Column::remainder())
        .header(22.0, |mut h| {
            for (i, t) in heads.iter().enumerate() {
                h.col(|ui| sorting::head(ui, id, i, t, i > 0));
            }
            h.col(|_| {});
        })
        .body(|body| {
            body.rows(20.0, rows.len(), |mut row| {
                let b = &rows[order[row.index()]];
                let frac = b.size as f32 / total as f32;
                row.col(|ui| {
                    ui.label(&b.label);
                });
                row.col(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(140.0, 12.0), Sense::hover());
                    ui.painter().rect_filled(rect, 2.0, ui.visuals().faint_bg_color);
                    let mut f = rect;
                    f.set_width(rect.width() * frac);
                    ui.painter().rect_filled(f, 2.0, Color32::from_rgb(80, 140, 200));
                    ui.label(format!("{:.1}%", frac * 100.0));
                });
                row.col(|ui| {
                    ui.label(format::size(b.size));
                });
                row.col(|ui| {
                    ui.label(format::size(b.allocated));
                });
                row.col(|ui| {
                    ui.label(b.files.to_string());
                });
                row.col(|_| {});
            });
        });
}

/// A statistics tab: the table, with a pie chart on the right.
fn bucket_tab(ui: &mut Ui, id: &str, title: &str, rows: &[Bucket], total: u64, label: &str) {
    egui::Panel::right(format!("{id}_pie")).resizable(true).default_size(300.0).min_size(200.0).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.strong("Chart");
            if ui.small_button("Save as picture…").on_hover_text("SVG").clicked() {
                if let Some(p) = rfd::FileDialog::new().add_filter("SVG picture", &["svg"]).set_file_name(format!("{id}.svg")).save_file() {
                    if let Err(e) = std::fs::write(&p, sizecraft_core::export::pie_svg(title, rows)) {
                        rfd::MessageDialog::new().set_title("Could not save").set_description(e.to_string()).show();
                    }
                }
            }
        });
        dialogs::pie(ui, rows);
    });
    egui::CentralPanel::default().show(ui, |ui| bucket_table(ui, id, rows, total, label));
}

/// Table of files; returns a path the user asked to reveal.
/// Returns a path the user chose "Add to delete basket" for.
fn file_table(ui: &mut Ui, id: &str, files: &[FileRef], thumbs: &mut thumbs::Thumbs) -> Option<String> {
    let mut basket = None;
    let order = sorting::order(ui, id, files, |f, c| match c {
        0 => sorting::num(f.size as f64),
        1 => sorting::num(f.allocated as f64),
        2 => sorting::num(f.modified as f64),
        _ => sorting::path(&f.path),
    });
    TableBuilder::new(ui)
        .id_salt(id)
        .striped(true)
        .sense(Sense::click())
        .cell_layout(Layout::left_to_right(Align::Center))
        .column(Column::initial(90.0))
        .column(Column::initial(90.0))
        .column(Column::initial(130.0))
        .column(Column::remainder().clip(true))
        .header(22.0, |mut h| {
            for (i, t) in ["Size", "Allocated", "Modified", "Path"].into_iter().enumerate() {
                h.col(|ui| sorting::head(ui, id, i, t, i < 3));
            }
        })
        .body(|body| {
            body.rows(20.0, files.len(), |mut row| {
                let f = &files[order[row.index()]];
                row.col(|ui| {
                    ui.label(format::size(f.size));
                });
                row.col(|ui| {
                    ui.label(format::size(f.allocated));
                });
                row.col(|ui| {
                    ui.label(format::date(f.modified));
                });
                row.col(|ui| {
                    ui.label(&f.path);
                });
                let resp = row.response();
                if resp.double_clicked() {
                    reveal(&f.path);
                }
                let resp = resp.on_hover_ui(|ui| thumbs.show(ui, &f.path, 192.0));
                resp.context_menu(|ui| {
                    if ui.button("Open in Explorer").clicked() {
                        reveal(&f.path);
                        ui.close();
                    }
                    if ui.button("Copy path").clicked() {
                        ui.ctx().copy_text(f.path.clone());
                        ui.close();
                    }
                    if ui.button("Add to delete basket").clicked() {
                        basket = Some(f.path.clone());
                        ui.close();
                    }
                });
            });
        });
    basket
}

impl App {
    fn tree_tab(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let Some(t) = self.tree.clone() else { return };
        if self.rows.is_none() {
            self.rows = Some(tree::rows(&t, &self.expanded));
        }
        // treemap of the selected folder (or the parent of a selected file)
        let mut map_idx = self.selected_idx.clone();
        if !treemap::resolve(&t, &map_idx).is_dir {
            map_idx.pop();
        }
        let map_node = treemap::resolve(&t, &map_idx);
        let metric = self.metric;
        let mut map_click = None;
        egui::Panel::right("treemap").resizable(true).default_size(400.0).min_size(200.0).show(ui, |ui| {
            // the path and the colour key wrap instead of widening the panel
            ui.set_max_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                ui.strong("Treemap  ");
                if !map_idx.is_empty() && ui.small_button("⬆").on_hover_text("Up one folder (or right-click the map)").clicked() {
                    map_click = Some((map_idx[..map_idx.len() - 1].to_vec(), Vec::new()));
                }
                // breadcrumb: click a folder above to zoom out to it
                for k in 0..=map_idx.len() {
                    let n = treemap::resolve(&t, &map_idx[..k]);
                    let name = if k == 0 { t.display_name() } else { n.name.clone() };
                    if k > 0 {
                        ui.label(RichText::new("›").weak());
                    }
                    if k == map_idx.len() {
                        ui.label(RichText::new(name).strong());
                    } else if ui.link(name).clicked() {
                        map_click = Some((map_idx[..k].to_vec(), Vec::new()));
                    }
                }
            });
            treemap::legend(ui, &self.settings.groups);
            match treemap::show(ui, map_node, &|n| metric.of(n), &self.settings.groups) {
                treemap::MapEvent::Pick(rel) => map_click = Some((map_idx.clone(), rel)),
                treemap::MapEvent::Up if !map_idx.is_empty() => map_click = Some((map_idx[..map_idx.len() - 1].to_vec(), Vec::new())),
                _ => {}
            }
        });
        if let Some((base, rel)) = map_click {
            self.select_from_map(&base, &rel);
        }
        // preview of a selected file, to check it before deleting
        let sel_node = treemap::resolve(&t, &self.selected_idx);
        if let (false, Some(path)) = (sel_node.is_dir, self.selected.clone()) {
            egui::Panel::bottom("preview").show(ui, |ui| {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    self.thumbs.show(ui, &path, 120.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&sel_node.name).strong());
                        ui.label(format!("{} · changed {}", format::size(sel_node.size), format::date(sel_node.modified)));
                        ui.label(RichText::new(&path).weak().small());
                        ui.horizontal(|ui| {
                            if ui.button("Open").on_hover_text("Open with its usual program").clicked() {
                                let _ = std::process::Command::new("explorer.exe").arg(&path).spawn();
                            }
                            if ui.button("Show in Explorer").clicked() {
                                reveal(&path);
                            }
                            if ui.button("Add to delete basket").clicked() {
                                self.add_to_basket(&path);
                            }
                        });
                    });
                });
                ui.add_space(4.0);
            });
        }
        if let Some(info) = self.selected.as_deref().and_then(sizecraft_core::explain::explain) {
            egui::Panel::bottom("explain").show(ui, |ui| {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("ℹ What is this? {}", info.title)).strong());
                    ui.label(RichText::new(info.verdict.label()).color(tree::ink(ui, tree::verdict_color(info.verdict))).strong());
                });
                ui.label(info.what);
                ui.label(info.advice);
                ui.add_space(4.0);
            });
        }
        let rows = self.rows.take().unwrap_or_default();
        let scroll = self.scroll_to.take();
        let checked: HashSet<String> = self.checked.iter().map(|p| tree::key(p)).collect();
        let locked: HashSet<String> = self.settings.locked.iter().map(|p| tree::key(p)).collect();
        let actions = egui::CentralPanel::default()
            .show(ui, |ui| tree::show(ui, &t, &rows, &self.expanded, self.selected.as_deref(), &checked, &locked, self.metric, (self.sort, self.sort_rev), scroll))
            .inner;
        if self.rows.is_none() {
            self.rows = Some(rows);
        }
        self.apply(actions, &ctx);
    }

    fn owners_tab(&mut self, ui: &mut Ui) {
        let Some(t) = self.tree.clone() else { return };
        if self.owners.is_none() && self.owners_job.is_none() {
            let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let (tx, rx) = channel();
            let (c, t) = (cancel.clone(), t.clone());
            std::thread::spawn(move || {
                let _ = tx.send(stats::owners(&t, &t.name, &c));
            });
            self.owners_job = Some(OwnersJob { cancel, rx });
        }
        if self.owners_job.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Reading file owners…");
            });
            return;
        }
        let rows = self.owners.clone().unwrap_or_default();
        bucket_tab(ui, "owners", &format!("{} by owner", t.display_name()), &rows, t.size, "Owner");
    }

    fn duplicates_tab(&mut self, ui: &mut Ui) {
        let Some(t) = self.tree.clone() else { return };
        ui.horizontal(|ui| {
            ui.label("Minimum size:");
            self.dupe_min.ui(ui, "dupe_min_unit", "1");
            ui.label("Name pattern:");
            ui.add(egui::TextEdit::singleline(&mut self.dupe_pattern).hint_text("*.jpg").desired_width(100.0));
            if let Some(job) = &self.dupe_job {
                ui.spinner();
                ui.label(format!(
                    "Hashing: {} files, {}",
                    job.progress.hashed_files.load(Relaxed),
                    format::size(job.progress.hashed_bytes.load(Relaxed))
                ));
                if ui.button("Stop").clicked() {
                    job.progress.cancel.store(true, Relaxed);
                }
            } else if ui.button("Find duplicates").clicked() {
                let opts = DupeOptions {
                    min_size: self.dupe_min.bytes().unwrap_or(1).max(1),
                    pattern: self.dupe_pattern.trim().to_string(),
                    ..Default::default()
                };
                let progress = Arc::new(DupeProgress::default());
                let (tx, rx) = channel();
                let (p, tree) = (progress.clone(), t.clone());
                std::thread::spawn(move || {
                    let _ = tx.send(dupes::find(&tree, &tree.name, &opts, &p));
                });
                self.dupe_job = Some(DupeJob { progress, rx });
            }
        });
        ui.label(
            RichText::new("Files are compared by size, then by a hash of the first 64 KB, then by a full BLAKE3 hash. Nothing is changed on disk.")
                .weak(),
        );
        ui.separator();
        let mut recycle = None;
        let mut link = None;
        let Some(groups) = &self.dupe_result else { return };
        let wasted: u64 = groups.iter().map(|g| g.wasted()).sum();
        ui.strong(format!("{} groups of duplicates; {} could be freed", groups.len(), format::size(wasted)));
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for (i, g) in groups.iter().enumerate().take(2000) {
                egui::CollapsingHeader::new(format!(
                    "{} copies × {}  —  {} wasted  —  {}  —  {}…",
                    g.paths.len(),
                    format::size(g.size),
                    format::size(g.wasted()),
                    g.paths[0].rsplit('\\').next().unwrap_or(""),
                    &g.hash[..12]
                ))
                .id_salt(("dupe", i))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&g.algorithm).weak());
                        ui.add(egui::Label::new(RichText::new(&g.hash).monospace()).selectable(true));
                        if ui.small_button("Copy").clicked() {
                            ui.ctx().copy_text(g.hash.clone());
                        }
                    });
                    for p in &g.paths {
                        let r = ui.add(egui::Label::new(p).sense(Sense::click()));
                        if r.double_clicked() {
                            reveal(p);
                        }
                        r.on_hover_text("Double-click to show in Explorer; right-click for more").context_menu(|ui| {
                            if ui.button("Copy path").clicked() {
                                ui.ctx().copy_text(p.clone());
                                ui.close();
                            }
                            if ui.button("Open in Explorer").clicked() {
                                reveal(p);
                                ui.close();
                            }
                            if ui.button("Move to Recycle Bin…").clicked() {
                                recycle = Some(p.clone());
                                ui.close();
                            }
                            if ui.button("Keep this one, replace the others with hard links…").clicked() {
                                let mut paths = vec![p.clone()];
                                paths.extend(g.paths.iter().filter(|q| *q != p).cloned());
                                link = Some(PendingOp { paths, kind: OpKind::Link(g.hash.clone()) });
                                ui.close();
                            }
                        });
                    }
                });
            }
            if groups.len() > 2000 {
                ui.label(format!("… and {} more groups (export with the command line: sizecraft dupes --json)", groups.len() - 2000));
            }
        });
        if let Some(p) = recycle {
            if self.settings.touches_locked(&p) {
                self.status = format!("{p} is locked.");
            } else {
                self.pending = Some(PendingOp { paths: vec![p], kind: OpKind::Recycle });
            }
        }
        if let Some(mut op) = link {
            let n = op.paths.len();
            let keep = op.paths.remove(0);
            op.paths.retain(|p| !self.settings.touches_locked(p));
            if op.paths.len() < n - 1 {
                self.status = format!("{} locked copies left out.", n - 1 - op.paths.len());
            }
            if !op.paths.is_empty() {
                op.paths.insert(0, keep);
                self.pending = Some(op);
            }
        }
    }

    fn search_tab(&mut self, ui: &mut Ui) {
        let Some(t) = self.tree.clone() else { return };
        let mut run = None;
        ui.horizontal(|ui| {
            ui.label("Name:");
            ui.add(egui::TextEdit::singleline(&mut self.q_name).hint_text("*.iso; report*").desired_width(160.0));
            ui.label("Min size:");
            self.q_min.ui(ui, "q_min_unit", "100");
            ui.label("Older than (days):");
            ui.add(egui::TextEdit::singleline(&mut self.q_older).desired_width(40.0));
            ui.label("Newer than (days):");
            ui.add(egui::TextEdit::singleline(&mut self.q_newer).desired_width(40.0));
        });
        let mut go = false;
        ui.horizontal(|ui| {
            ui.label("Filter:");
            let r = ui
                .add(egui::TextEdit::singleline(&mut self.q_filter).hint_text("size > 1GB and modified < 1y ago and not attr = system").desired_width(460.0))
                .on_hover_text(
                    "Fields: name, path, ext, group, owner, type (file/folder), attr, size, allocated, depth, modified, created, accessed, content.\n\
                     Operators: = != < <= > >=; combine with and, or, not and brackets.\n\
                     Text uses * and ?; dates are YYYY-MM-DD or an age: 30d, 12h, 6w, 3m, 2y (\"modified < 30d ago\" = older than 30 days).\n\
                     content = \"text\" reads the files and finds the text in them; owner reads each file's owner. Both are slower.",
                );
            go = ui.button(RichText::new("Search").strong()).clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
            ui.separator();
            if ui.button("Temporary files").clicked() {
                run = Some(search::Query { limit: Some(5000), ..search::Query::temporary() });
            }
            if ui.button("Long paths").clicked() {
                run = Some(search::Query { limit: Some(5000), ..search::Query::long_paths() });
            }
            if ui.button("Recently created").on_hover_text("Files created in the last 30 days").clicked() {
                run = Some(search::Query { limit: Some(5000), ..search::Query::recently_created(now()) });
            }
            if ui.button("Deepest folder").clicked() {
                self.deepest = Some(search::deepest(&t, &t.name));
            }
        });
        if let Some(r) = self.q_job.as_ref().and_then(|(_, rx)| rx.try_recv().ok()) {
            self.q_result = r;
            self.q_job = None;
        }
        let mut quick: Option<(&'static str, fn(&Node, &str) -> Vec<FileRef>)> = None;
        ui.horizontal(|ui| {
            ui.label("Quick finds:");
            ui.add_enabled_ui(self.q_job.is_none(), |ui| {
                if ui.button("Empty folders").on_hover_text("Folders with no files inside; safe to remove unless a program expects them").clicked() {
                    quick = Some(("Looking for empty folders…", search::empty_folders));
                }
                if ui.button("Empty files").on_hover_text("Files of 0 bytes. Some programs use empty files as markers: check before deleting.").clicked() {
                    quick = Some(("Looking for empty files…", search::empty_files));
                }
                if ui.button("Broken shortcuts").on_hover_text("Shortcuts whose file or folder no longer exists. Each shortcut is read, so this can take a while.").clicked() {
                    quick = Some(("Reading shortcuts…", search::broken_shortcuts));
                }
            });
            if let Some((what, _)) = &self.q_job {
                ui.spinner();
                ui.label(*what);
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
            }
        });
        if let Some((what, find)) = quick {
            let (tx, rx) = channel();
            let tree = t.clone();
            std::thread::spawn(move || {
                let _ = tx.send(find(&tree, &tree.name));
            });
            self.q_job = Some((what, rx));
        }
        if go {
            let filter = if self.q_filter.trim().is_empty() {
                Ok(None)
            } else {
                sizecraft_core::expr::Filter::parse(&self.q_filter, now(), &self.settings.groups).map(|f| Some(Arc::new(f)))
            };
            match filter {
                Ok(filter) => {
                    run = Some(search::Query {
                        names: self.q_name.split(';').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect(),
                        min_size: self.q_min.bytes(),
                        older_than_days: self.q_older.trim().parse().ok(),
                        newer_than_days: self.q_newer.trim().parse().ok(),
                        include_folders: filter.is_some(),
                        filter,
                        limit: Some(5000),
                        ..Default::default()
                    })
                }
                Err(e) => self.status = format!("Filter: {e}"),
            }
        }
        if let Some(q) = run {
            self.q_result = search::run(&t, &t.name, &q, now());
        }
        self.q_result.truncate(5000);
        if let Some((d, p)) = &self.deepest {
            ui.horizontal(|ui| {
                ui.label(format!("Deepest folder: {d} levels below the scanned folder:"));
                if ui.link(p).clicked() {
                    reveal(p);
                }
            });
        }
        let total: u64 = self.q_result.iter().map(|f| f.size).sum();
        ui.label(format!("{} results, {} (at most 5000 shown)", self.q_result.len(), format::size(total)));
        if let Some(p) = file_table(ui, "search", &self.q_result, &mut self.thumbs) {
            self.add_to_basket(&p);
        }
    }

    fn history_tab(&mut self, ui: &mut Ui) {
        let Some(t) = self.tree.clone() else { return };
        ui.horizontal(|ui| {
            if ui.button("Save snapshot of this scan").clicked() {
                match snapshot::save_to_history(&Snapshot::new(&t, now()), &snapshot::history_dir()) {
                    Ok(p) => self.status = format!("Snapshot saved: {}", p.display()),
                    Err(e) => self.status = format!("Snapshot failed: {e}"),
                }
                self.refresh_history();
            }
            if ui.button("Compare with a saved scan…").clicked() {
                if let Some(f) = rfd::FileDialog::new().add_filter("SizeCraft scan", &["json"]).pick_file() {
                    match Snapshot::load(&f) {
                        Ok(s) => {
                            self.changes = snapshot::compare(&s.tree, &t, &t.name, 4);
                            self.history_pick = Some(usize::MAX);
                            self.status = format!("Compared with {} ({}).", f.display(), format::date(s.taken_at));
                        }
                        Err(e) => self.status = format!("Could not read {}: {e}", f.display()),
                    }
                }
            }
            ui.label(RichText::new(format!("Stored in {}", snapshot::history_dir().display())).weak());
        });
        ui.separator();
        let mut points = self.totals.clone();
        if self.opened_from.is_none() {
            points.push(Totals::of(&t, now()));
        }
        ui.strong("Total size over time");
        dialogs::growth(ui, &points);
        ui.separator();
        if self.history.is_empty() && self.history_pick.is_none() {
            ui.label("No snapshots of this folder yet. Save one, or add a scheduled scan (Tools → Scheduled scans).");
            return;
        }
        let mut pick = None;
        ui.horizontal_wrapped(|ui| {
            ui.label("Compare with:");
            for (i, p) in self.history.iter().enumerate().rev() {
                let label = p
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .and_then(|s| s.parse::<i64>().ok())
                    .map_or_else(|| p.display().to_string(), format::date);
                if ui.selectable_label(self.history_pick == Some(i), label).clicked() {
                    pick = Some(i);
                }
            }
        });
        if let Some(i) = pick {
            self.history_pick = Some(i);
            self.changes = match Snapshot::load(&self.history[i]) {
                Ok(s) => snapshot::compare(&s.tree, &t, &t.name, 4),
                Err(e) => {
                    self.status = format!("Could not read snapshot: {e}");
                    Vec::new()
                }
            };
        }
        if self.history_pick.is_some() {
            let changes = &self.changes;
            let order = sorting::order(ui, "changes", changes, |c, col| match col {
                0 => sorting::num(c.delta() as f64),
                1 => sorting::num(c.old_size as f64),
                2 => sorting::num(c.new_size as f64),
                3 => sorting::num(c.new_files as f64 - c.old_files as f64),
                _ => sorting::path(&c.path),
            });
            TableBuilder::new(ui)
                .id_salt("changes")
                .striped(true)
                .cell_layout(Layout::left_to_right(Align::Center))
                .column(Column::initial(100.0))
                .column(Column::initial(90.0))
                .column(Column::initial(90.0))
                .column(Column::initial(70.0))
                .column(Column::remainder().clip(true))
                .header(22.0, |mut h| {
                    for (i, s) in ["Change", "Then", "Now", "Files", "Folder"].into_iter().enumerate() {
                        h.col(|ui| sorting::head(ui, "changes", i, s, i < 4));
                    }
                })
                .body(|body| {
                    body.rows(20.0, changes.len(), |mut row| {
                        let c = &changes[order[row.index()]];
                        let d = c.delta();
                        row.col(|ui| {
                            let s = format!("{}{}", if d < 0 { "−" } else { "+" }, format::size(d.unsigned_abs()));
                            ui.label(RichText::new(s).color(if d < 0 {
                                tree::ink(ui, Color32::from_rgb(90, 170, 90))
                            } else {
                                tree::ink(ui, Color32::from_rgb(220, 110, 80))
                            }));
                        });
                        row.col(|ui| {
                            ui.label(format::size(c.old_size));
                        });
                        row.col(|ui| {
                            ui.label(format::size(c.new_size));
                        });
                        row.col(|ui| {
                            ui.label(format!("{:+}", c.new_files as i64 - c.old_files as i64));
                        });
                        row.col(|ui| {
                            ui.label(&c.path);
                        });
                    });
                });
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        self.confirm_dialog(&ctx);
        help::show_help(&ctx, &mut self.help_open);
        help::show_about(&ctx, &mut self.about_open);
        if self.schedule.open {
            self.schedule.show(&ctx);
        }
        if self.export.open {
            if let Some(t) = self.tree.clone() {
                self.export.show(&ctx, &t, &self.settings.groups);
            }
        }
        if self.settings_form.open && self.settings_form.show(&ctx, &mut self.settings) {
            self.stats = None;
        }
        if self.connect.open {
            if let Some((path, user, password)) = self.connect.show(&ctx) {
                let (tx, rx) = channel();
                let p = path.clone();
                std::thread::spawn(move || {
                    let r = sizecraft_core::connect_share(&p, &user, &password).map_err(|e| e.to_string());
                    let _ = tx.send(BgDone::Connected(p, r));
                });
                self.bg = Some((format!("Connecting to {path}…"), rx));
            }
        }
        egui::Panel::top("toolbar").show(ui, |ui| {
            self.menus(ui);
            self.toolbar(ui);
            ui.add_space(2.0);
        });
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        egui::CentralPanel::default().show(ui, |ui| {
            self.tabs(ui);
            match self.tab {
                Tab::Drives => return self.drives_tab(ui),
                Tab::Cleanup => return self.cleanup_tab(ui),
                Tab::Programs => return self.programs_tab(ui),
                Tab::Basket => return self.basket_tab(ui),
                _ => {}
            }
            if self.tree.is_none() {
                ui.centered_and_justified(|ui| {
                    ui.label(if self.scan.is_some() { "Scanning…" } else { "Choose a folder or drive and press Scan, or pick one in the Drives tab." });
                });
                return;
            }
            match self.tab {
                Tab::Drives | Tab::Cleanup | Tab::Programs | Tab::Basket => {}
                Tab::Tree => self.tree_tab(ui),
                Tab::Top => {
                    let top = self.stats().top.clone();
                    if let Some(p) = file_table(ui, "top", &top, &mut self.thumbs) {
                        self.add_to_basket(&p);
                    }
                }
                Tab::Types | Tab::Groups | Tab::Age => {
                    let (rows, id, label, what) = match self.tab {
                        Tab::Types => (self.stats().types.clone(), "types", "Extension", "file extension"),
                        Tab::Groups => (self.stats().groups.clone(), "groups", "File group", "file group"),
                        _ => (self.stats().age.clone(), "age", "Last modified", "age"),
                    };
                    let t = self.tree.clone().unwrap();
                    if self.tab == Tab::Groups && ui.button("Edit file groups…").clicked() {
                        self.settings_form.open_with(&self.settings);
                    }
                    bucket_tab(ui, id, &format!("{} by {what}", t.display_name()), &rows, t.size, label);
                }
                Tab::Owners => self.owners_tab(ui),
                Tab::Duplicates => self.duplicates_tab(ui),
                Tab::Photos => self.photos_tab(ui),
                Tab::Search => self.search_tab(ui),
                Tab::History => self.history_tab(ui),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::SizeInput;

    #[test]
    fn size_input_units() {
        assert_eq!(SizeInput::new("1", 2).bytes(), Some(1 << 20));
        assert_eq!(SizeInput::new("1,5", 3).bytes(), Some(3 << 29));
        assert_eq!(SizeInput::new("500", 0).bytes(), Some(500));
        assert_eq!(SizeInput::new("", 2).bytes(), None);
        assert_eq!(SizeInput::new("-1", 1).bytes(), None);
    }
}
