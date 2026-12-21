//! `sizecraft`: command-line disk usage analysis.

use clap::{Args, Parser, Subcommand, ValueEnum};
use sizecraft_core::export::{self, ReportScope, col};
use sizecraft_core::format::{self, parse_size};
use sizecraft_core::node::SortKey;
use sizecraft_core::schedule::{self, Trigger};
use sizecraft_core::settings::Settings;
use sizecraft_core::{Node, ScanOptions, ScanProgress, dupes, expr, search, snapshot, stats};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

#[derive(Parser)]
#[command(name = "sizecraft", version, about = "Find out what uses your disk space")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Args, Clone)]
struct ScanArgs {
    /// Folder or drive to scan, e.g. C:\ or D:\Data; several separated by ';' are shown as one view
    path: String,
    /// Leave out files and folders whose name (or full path, if the pattern has a '\') matches; repeatable.
    /// The global exclude filter from the app's settings always applies too.
    #[arg(long, short = 'x')]
    exclude: Vec<String>,
    /// Descend into junctions and symbolic links
    #[arg(long)]
    follow_links: bool,
    /// Count alternate data streams and split allocation across hard links (opens every file)
    #[arg(long)]
    links_and_streams: bool,
    /// Read the NTFS master file table (much faster on whole drives; needs admin)
    #[arg(long)]
    mft: bool,
    /// Connect to the network share as this account (DOMAIN\user); the password is
    /// read from SIZECRAFT_PASSWORD or asked for, and never stored
    #[arg(long)]
    user: Option<String>,
    /// No progress output on stderr
    #[arg(long, short)]
    quiet: bool,
}

#[derive(Args)]
struct ReportArgs {
    /// Folder levels to show
    #[arg(long, short, default_value_t = 1)]
    depth: usize,
    /// List files too, not only folders
    #[arg(long)]
    files: bool,
    #[arg(long, value_enum, default_value_t = Sort::Size)]
    sort: Sort,
    #[arg(long, short, value_enum, default_value_t = Fmt::Text)]
    format: Fmt,
    /// Write the report to a file instead of stdout; {date} in the name becomes the date and time
    #[arg(long, short)]
    output: Option<String>,
    /// Report title (default: the scanned path)
    #[arg(long)]
    title: Option<String>,
    /// Columns, e.g. size,allocated,files (all: type,percent,size,allocated,files,folders,modified,attributes)
    #[arg(long)]
    columns: Option<String>,
    /// Hide items smaller than this, e.g. 100M
    #[arg(long)]
    hide_smaller: Option<String>,
    /// Exact byte counts instead of KB/MB/GB
    #[arg(long)]
    no_units: bool,
    /// Charts in HTML, PDF and Excel reports: all, none, or a list of
    /// treemap, folders, groups, extensions, age, largest
    #[arg(long, default_value = "all")]
    charts: String,
    /// Also write a treemap picture (SVG) of the scanned folder
    #[arg(long)]
    treemap: Option<String>,
    /// Also save a snapshot to the history folder
    #[arg(long)]
    snapshot: bool,
    /// Also save the whole scan, files included, to open later (`sizecraft report FILE` or the app's Open…)
    #[arg(long)]
    save: Option<String>,
}

#[derive(Clone, Copy, ValueEnum)]
enum Fmt {
    Text,
    Csv,
    Json,
    /// Web page with bars; print it from a browser for a PDF
    Html,
    /// Excel workbook (needs -o)
    Xlsx,
    /// PDF document (needs -o)
    Pdf,
    Xml,
    /// SQLite database (needs -o)
    Sqlite,
}

#[derive(Clone, Copy, ValueEnum)]
enum Sort {
    Size,
    Allocated,
    Files,
    Name,
    Date,
}

#[derive(Subcommand)]
enum ScheduleCmd {
    /// Add (or replace) a scheduled scan; the command to run follows `--`, e.g.
    /// `sizecraft schedule add Data --weekly mon -- scan D:\Data --snapshot -q -f html -o D:\Reports\data-{date}.html`
    Add {
        /// Task name (letters, digits, spaces, - _ .)
        name: String,
        /// Every day (the default)
        #[arg(long, group = "when")]
        daily: bool,
        /// Days of the week, e.g. mon,thu
        #[arg(long, group = "when")]
        weekly: Option<String>,
        /// Day of the month (1-31)
        #[arg(long, group = "when")]
        monthly: Option<u8>,
        /// Once, on this date (YYYY-MM-DD)
        #[arg(long, group = "when")]
        once: Option<String>,
        /// When you log on
        #[arg(long, group = "when")]
        at_logon: bool,
        /// When the computer starts (registering needs admin)
        #[arg(long, group = "when")]
        at_startup: bool,
        /// After the computer has been idle this many minutes
        #[arg(long, group = "when")]
        on_idle: Option<u32>,
        /// Time of day (HH:MM) for daily, weekly, monthly and once
        #[arg(long, default_value = "02:00")]
        time: String,
        /// Run with highest privileges (needed for --mft; registering needs admin)
        #[arg(long)]
        elevated: bool,
        /// The sizecraft command to run
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
    /// List scheduled scans
    List,
    /// Remove a scheduled scan
    Remove { name: String },
    /// Run a scheduled scan now
    Run { name: String },
}

#[derive(Subcommand)]
enum Cmd {
    /// Scan and print the folder tree
    Scan {
        #[command(flatten)]
        scan: ScanArgs,
        #[command(flatten)]
        report: ReportArgs,
    },
    /// Report from a saved scan (made with --save or the app's Save scan…)
    Report {
        file: PathBuf,
        #[command(flatten)]
        report: ReportArgs,
    },
    /// The biggest files
    Top {
        #[command(flatten)]
        scan: ScanArgs,
        #[arg(long, short, default_value_t = 20)]
        n: usize,
    },
    /// Space used per file extension, or per file group with --groups
    Types {
        #[command(flatten)]
        scan: ScanArgs,
        #[arg(long)]
        groups: bool,
        #[arg(long, short, default_value_t = 30)]
        n: usize,
        /// Also write a pie chart (SVG)
        #[arg(long)]
        chart: Option<String>,
    },
    /// Space used per file owner
    Owners {
        #[command(flatten)]
        scan: ScanArgs,
        /// Also write a pie chart (SVG)
        #[arg(long)]
        chart: Option<String>,
    },
    /// Space used by file age (last modified)
    Age {
        #[command(flatten)]
        scan: ScanArgs,
        /// Also write a pie chart (SVG)
        #[arg(long)]
        chart: Option<String>,
    },
    /// Find duplicate files
    Dupes {
        #[command(flatten)]
        scan: ScanArgs,
        /// Ignore files smaller than this (e.g. 1M)
        #[arg(long, default_value = "1")]
        min_size: String,
        /// Bytes hashed in the first pass
        #[arg(long, default_value = "64K")]
        partial: String,
        /// Only file names matching this wildcard
        #[arg(long, default_value = "")]
        pattern: String,
        /// Count hard links to one file as duplicates
        #[arg(long)]
        include_hard_links: bool,
        #[arg(long)]
        json: bool,
    },
    /// Search files by name, size, age or a filter expression
    Search {
        #[command(flatten)]
        scan: ScanArgs,
        /// Name wildcard; repeatable
        #[arg(long)]
        name: Vec<String>,
        #[arg(long)]
        min_size: Option<String>,
        #[arg(long)]
        max_size: Option<String>,
        /// Last modified more than N days ago
        #[arg(long)]
        older_than: Option<u32>,
        /// Last modified within the last N days
        #[arg(long)]
        newer_than: Option<u32>,
        /// Filter expression, e.g. "size > 1GB and modified < 1y ago and not attr = system"
        #[arg(long)]
        filter: Option<String>,
        /// Also list folders that match
        #[arg(long)]
        folders: bool,
        /// Built-in search: temporary and leftover files
        #[arg(long)]
        temp: bool,
        /// Built-in search: paths of 260 characters or more
        #[arg(long)]
        long_paths: bool,
        /// Built-in search: files created in the last 30 days
        #[arg(long)]
        recent: bool,
        #[arg(long, short, default_value_t = 100)]
        n: usize,
    },
    /// List the disk shares of a server, e.g. sizecraft shares \\fileserver
    Shares {
        server: String,
        /// Connect as this account first (password from SIZECRAFT_PASSWORD or asked for)
        #[arg(long)]
        user: Option<String>,
    },
    /// List saved snapshots of a folder with their totals
    History {
        path: String,
    },
    /// Scan and compare with the latest snapshot (or --with FILE)
    Compare {
        #[command(flatten)]
        scan: ScanArgs,
        #[arg(long)]
        with: Option<PathBuf>,
        #[arg(long, short, default_value_t = 2)]
        depth: usize,
        #[arg(long, short, default_value_t = 30)]
        n: usize,
    },
    /// Scheduled scans in Windows Task Scheduler
    Schedule {
        #[command(subcommand)]
        cmd: ScheduleCmd,
    },
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// Connects to the share in `path` as `user`, when one was given.
fn connect(path: &str, user: &Option<String>) -> Result<(), String> {
    let Some(user) = user else { return Ok(()) };
    let password = match std::env::var("SIZECRAFT_PASSWORD") {
        Ok(p) => p,
        Err(_) => {
            eprint!("Password for {user}: ");
            sizecraft_core::read_password().map_err(|e| e.to_string())?
        }
    };
    sizecraft_core::connect_share(path, user, &password).map_err(|e| format!("could not connect to {path} as {user}: {e}"))
}

fn run_scan(a: &ScanArgs) -> Result<Node, String> {
    let roots = sizecraft_core::split_roots(&a.path);
    if roots.is_empty() {
        return Err("no folder to scan".into());
    }
    for r in &roots {
        connect(&r.to_string_lossy(), &a.user)?;
    }
    let mut exclude = Settings::load().exclude;
    exclude.extend(a.exclude.iter().cloned());
    let opts = ScanOptions {
        follow_reparse_points: a.follow_links,
        exclude,
        track_hard_links_and_ads: a.links_and_streams,
        use_mft: a.mft,
        ..Default::default()
    };
    let progress = ScanProgress::default();
    let start = Instant::now();
    let tree = std::thread::scope(|s| {
        let job = s.spawn(|| sizecraft_core::scan_many(&roots, &opts, &progress));
        while !job.is_finished() {
            std::thread::sleep(Duration::from_millis(250));
            if !a.quiet {
                eprint!(
                    "\rScanning... {} files, {} folders, {}      ",
                    progress.files.load(Relaxed),
                    progress.dirs.load(Relaxed),
                    format::size(progress.bytes.load(Relaxed))
                );
            }
        }
        job.join().expect("scan thread panicked")
    });
    let notice = progress.notice.lock().map(|n| n.clone()).unwrap_or_default();
    if !notice.is_empty() {
        eprintln!("\r{notice}");
    }
    if !a.quiet {
        eprintln!(
            "\rScanned {} files in {} folders, {} ({} allocated) in {:.1} s{}",
            tree.files,
            tree.dirs,
            format::size(tree.size),
            format::size(tree.allocated),
            start.elapsed().as_secs_f64(),
            if tree.errors > 0 { format!(", {} folders not readable", tree.errors) } else { String::new() }
        );
    }
    Ok(tree)
}

fn size_arg(s: &str) -> Result<u64, String> {
    parse_size(s).ok_or_else(|| format!("not a size: {s}"))
}

/// An output file name with {date} replaced by the current local date and time.
fn out_path(s: &str) -> PathBuf {
    let stamp = format::date(now()).replace(' ', "_").replace(':', "");
    PathBuf::from(s.replace("{date}", &stamp))
}

fn write_file(p: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(p, bytes).map_err(|e| format!("{}: {e}", p.display()))
}

/// Prints right-aligned columns; the last column (a path or label) is left-aligned.
fn table(heads: &[&str], rows: Vec<Vec<String>>) {
    let n = heads.len();
    let mut w: Vec<usize> = heads.iter().map(|h| h.len()).collect();
    for r in &rows {
        for (i, c) in r.iter().enumerate().take(n - 1) {
            w[i] = w[i].max(c.len());
        }
    }
    let line = |cells: Vec<&str>| {
        let mut s = String::new();
        for (i, c) in cells.iter().enumerate() {
            if i + 1 == n { s.push_str(c) } else { s.push_str(&format!("{c:>width$}  ", width = w[i])) }
        }
        println!("{s}");
    };
    line(heads.to_vec());
    for r in &rows {
        line(r.iter().map(String::as_str).collect());
    }
}

/// Prints buckets as a table, and writes a pie chart when asked.
fn buckets(title: &str, label: &str, b: Vec<stats::Bucket>, total: u64, n: usize, chart: &Option<String>) -> Result<(), String> {
    if let Some(c) = chart {
        write_file(&out_path(c), export::pie_svg(title, &b).as_bytes())?;
    }
    let total = total.max(1);
    let rows: Vec<_> = b
        .into_iter()
        .take(n)
        .map(|b| vec![format::size(b.size), b.files.to_string(), format!("{:.1}%", b.size as f64 * 100.0 / total as f64), b.label])
        .collect();
    table(&["Size", "Files", "Share", label], rows);
    Ok(())
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn report(mut tree: Node, r: &ReportArgs) -> Result<(), String> {
    tree.sort(match r.sort {
        Sort::Size => SortKey::Size,
        Sort::Allocated => SortKey::Allocated,
        Sort::Files => SortKey::Files,
        Sort::Name => SortKey::Name,
        Sort::Date => SortKey::Modified,
    });
    let scope = ReportScope {
        max_depth: r.depth,
        include_files: r.files,
        min_size: r.hide_smaller.as_deref().map(size_arg).transpose()?.unwrap_or(0),
        columns: r.columns.as_deref().map(col::parse).transpose()?.unwrap_or(col::ALL),
        raw_units: r.no_units,
        title: r.title.clone(),
        charts: export::chart::parse(&r.charts)?,
        groups: Settings::load().groups,
    };
    let output = r.output.as_deref().map(out_path);
    let need = |ext: &str| output.clone().ok_or(format!("-f {ext} needs -o FILE.{ext}"));
    let text = match r.format {
        Fmt::Text => export::text(&tree, &scope),
        Fmt::Csv => export::csv(&tree, &scope),
        Fmt::Json => export::json(&tree, &scope),
        Fmt::Html => export::html(&tree, &scope, false),
        Fmt::Xml => export::xml(&tree, &scope),
        Fmt::Xlsx => {
            write_file(&need("xlsx")?, &export::xlsx(&tree, &scope)?)?;
            String::new()
        }
        Fmt::Pdf => {
            write_file(&need("pdf")?, &export::pdf(&tree, &scope))?;
            String::new()
        }
        Fmt::Sqlite => {
            export::sqlite(&tree, &scope, &need("sqlite")?)?;
            String::new()
        }
    };
    match &output {
        Some(_) if matches!(r.format, Fmt::Xlsx | Fmt::Pdf | Fmt::Sqlite) => {}
        Some(p) => write_file(p, text.as_bytes())?,
        None => std::io::stdout().write_all(text.as_bytes()).map_err(|e| e.to_string())?,
    }
    if let Some(t) = &r.treemap {
        let groups = Settings::load().groups;
        write_file(&out_path(t), export::treemap_svg(&tree, 1200.0, 800.0, &|n| n.size, &groups).as_bytes())?;
    }
    if r.snapshot {
        let p = snapshot::save_to_history(&snapshot::Snapshot::new(&tree, now()), &snapshot::history_dir()).map_err(|e| e.to_string())?;
        eprintln!("Snapshot saved: {}", p.display());
    }
    if let Some(f) = &r.save {
        let p = out_path(f);
        snapshot::Snapshot::full(&tree, now()).save(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        eprintln!("Scan saved: {}", p.display());
    }
    Ok(())
}

fn schedule_cmd(cmd: ScheduleCmd) -> Result<(), String> {
    match cmd {
        ScheduleCmd::Add { name, daily: _, weekly, monthly, once, at_logon, at_startup, on_idle, time, elevated, command } => {
            // catch mistakes now rather than when the task runs
            if let Err(e) = Cli::try_parse_from(std::iter::once("sizecraft".to_string()).chain(command.iter().cloned())) {
                return Err(format!("the command after -- is not valid:\n{e}"));
            }
            let trigger = if let Some(w) = weekly {
                let days = w
                    .split(',')
                    .map(|d| {
                        let d = d.trim().to_ascii_lowercase();
                        schedule::WEEKDAYS
                            .iter()
                            .position(|n| d.len() >= 2 && n.to_ascii_lowercase().starts_with(&d))
                            .map(|i| i as u8)
                            .ok_or(format!("not a day of the week: {d}"))
                    })
                    .collect::<Result<Vec<u8>, String>>()?;
                Trigger::Weekly(days)
            } else if let Some(d) = monthly {
                Trigger::Monthly(d)
            } else if let Some(d) = once {
                Trigger::Once(d)
            } else if at_logon {
                Trigger::AtLogon
            } else if at_startup {
                Trigger::AtStartup
            } else if let Some(m) = on_idle {
                Trigger::OnIdle(m)
            } else {
                Trigger::Daily
            };
            let program = std::env::current_exe().map_err(|e| e.to_string())?;
            schedule::Task { name: name.clone(), trigger, time, program, args: command, elevated }.create()?;
            println!("Scheduled task {}{name} created.", schedule::FOLDER);
        }
        ScheduleCmd::List => {
            let rows: Vec<_> = schedule::list()?.into_iter().map(|i| vec![i.name, i.next_run, i.status, i.command]).collect();
            if rows.is_empty() {
                println!("No scheduled scans. Add one with: sizecraft schedule add NAME --weekly mon -- scan D:\\Data --snapshot -q");
            } else {
                table(&["Name", "Next run", "Status", "Command"], rows);
            }
        }
        ScheduleCmd::Remove { name } => schedule::delete(&name)?,
        ScheduleCmd::Run { name } => schedule::run_now(&name)?,
    }
    Ok(())
}

/// The history key of a folder argument: the absolute path, or for several
/// paths the combined view's name ("C:\; D:\Data").
fn history_root(path: &str) -> String {
    let abs: Vec<String> = sizecraft_core::split_roots(path)
        .into_iter()
        .map(|p| std::path::absolute(&p).unwrap_or(p).to_string_lossy().into_owned())
        .collect();
    abs.join("; ")
}

fn run(cli: Cli) -> Result<(), String> {
    match cli.cmd {
        Cmd::Scan { scan, report: r } => report(run_scan(&scan)?, &r)?,
        Cmd::Report { file, report: r } => {
            let s = snapshot::Snapshot::load(&file).map_err(|e| format!("{}: {e}", file.display()))?;
            eprintln!("Scan of {} from {}{}", s.root, format::date(s.taken_at), if s.format < 2 { " (folders only)" } else { "" });
            report(s.tree, &r)?
        }
        Cmd::Top { scan, n } => {
            let tree = run_scan(&scan)?;
            let rows: Vec<_> = stats::top_files(&tree, &tree.name, n)
                .into_iter()
                .map(|f| vec![format::size(f.size), format::size(f.allocated), f.path])
                .collect();
            table(&["Size", "Allocated", "Path"], rows);
        }
        Cmd::Types { scan, groups, n, chart } => {
            let tree = run_scan(&scan)?;
            let b = if groups { stats::groups(&tree, &Settings::load().groups) } else { stats::extensions(&tree) };
            let title = format!("{} by file {}", tree.display_name(), if groups { "group" } else { "extension" });
            buckets(&title, if groups { "Group" } else { "Extension" }, b, tree.size, n, &chart)?;
        }
        Cmd::Owners { scan, chart } => {
            let tree = run_scan(&scan)?;
            let b = stats::owners(&tree, &tree.name, &Default::default()).unwrap_or_default();
            buckets(&format!("{} by owner", tree.display_name()), "Owner", b, tree.size, usize::MAX, &chart)?;
        }
        Cmd::Age { scan, chart } => {
            let tree = run_scan(&scan)?;
            let b = stats::age(&tree, now());
            buckets(&format!("{} by age", tree.display_name()), "Last modified", b, tree.size, usize::MAX, &chart)?;
        }
        Cmd::Dupes { scan, min_size, partial, pattern, include_hard_links, json } => {
            let opts = dupes::DupeOptions {
                min_size: size_arg(&min_size)?.max(1),
                partial_bytes: size_arg(&partial)?,
                ignore_hard_links: !include_hard_links,
                pattern,
            };
            let tree = run_scan(&scan)?;
            let groups = dupes::find(&tree, &tree.name, &opts, &dupes::DupeProgress::default());
            if json {
                println!("{}", serde_json::to_string_pretty(&groups).unwrap_or_default());
            } else {
                let wasted: u64 = groups.iter().map(|g| g.wasted()).sum();
                for g in &groups {
                    println!("{} x {} (wasted {})", g.paths.len(), format::size(g.size), format::size(g.wasted()));
                    println!("    {} {}", g.algorithm, g.hash);
                    for p in &g.paths {
                        println!("    {p}");
                    }
                }
                println!("{} groups, {} could be freed", groups.len(), format::size(wasted));
            }
        }
        Cmd::Search { scan, name, min_size, max_size, older_than, newer_than, filter, folders, temp, long_paths, recent, n } => {
            let mut q = if temp {
                search::Query::temporary()
            } else if long_paths {
                search::Query::long_paths()
            } else if recent {
                search::Query::recently_created(now())
            } else {
                search::Query::default()
            };
            q.names.extend(name);
            q.min_size = min_size.as_deref().map(size_arg).transpose()?;
            q.max_size = max_size.as_deref().map(size_arg).transpose()?;
            q.older_than_days = older_than;
            q.newer_than_days = newer_than;
            q.include_folders |= folders;
            if let Some(f) = filter {
                if q.filter.is_some() {
                    return Err("--filter cannot be combined with --recent; add `created > 30d ago` to the filter instead".into());
                }
                q.filter = Some(Arc::new(expr::Filter::parse(&f, now(), &Settings::load().groups)?));
            }
            q.limit = Some(n);
            let tree = run_scan(&scan)?;
            let rows: Vec<_> = search::run(&tree, &tree.name, &q, now())
                .into_iter()
                .map(|f| vec![format::size(f.size), format::date(f.modified), f.path])
                .collect();
            table(&["Size", "Modified", "Path"], rows);
        }
        Cmd::Shares { server, user } => {
            let unc = format!("\\\\{}", server.trim_start_matches('\\'));
            connect(&unc, &user)?;
            for s in sizecraft_core::list_shares(&server).map_err(|e| format!("{server}: {e}"))? {
                println!("{s}");
            }
        }
        Cmd::History { path } => {
            let root = history_root(&path);
            let list = snapshot::history_totals(&root, &snapshot::history_dir());
            if list.is_empty() {
                println!("No snapshots for {root}. Create one with: sizecraft scan --snapshot \"{root}\"");
                return Ok(());
            }
            let rows: Vec<_> =
                list.iter().map(|t| vec![format::size(t.size), format::size(t.allocated), t.files.to_string(), format::date(t.taken_at)]).collect();
            table(&["Size", "Allocated", "Files", "Taken"], rows);
        }
        Cmd::Compare { scan, with, depth, n } => {
            let file = match with {
                Some(f) => f,
                None => snapshot::list_history(&history_root(&scan.path), &snapshot::history_dir())
                    .pop()
                    .ok_or("no snapshot to compare with; run `sizecraft scan --snapshot <path>` first")?,
            };
            let old = snapshot::Snapshot::load(Path::new(&file)).map_err(|e| format!("{}: {e}", file.display()))?;
            let tree = run_scan(&scan)?;
            println!("Compared with snapshot of {}", format::date(old.taken_at));
            let rows: Vec<_> = snapshot::compare(&old.tree, &tree, &tree.name, depth)
                .into_iter()
                .take(n)
                .map(|c| {
                    let d = c.delta();
                    let sign = if d < 0 { "-" } else { "+" };
                    vec![format!("{sign}{}", format::size(d.unsigned_abs())), format::size(c.new_size), format!("{:+}", c.new_files as i64 - c.old_files as i64), c.path]
                })
                .collect();
            table(&["Change", "Now", "Files", "Path"], rows);
        }
        Cmd::Schedule { cmd } => schedule_cmd(cmd)?,
    }
    Ok(())
}
