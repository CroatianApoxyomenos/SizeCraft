//! Reports: CSV, Excel, PDF, HTML, XML, SQLite, JSON and an indented text
//! tree, plus SVG pictures of the treemap and of statistics.

use crate::format;
use crate::node::Node;
use std::fmt::Write as _;

/// Report columns (the name or path column is always there).
pub mod col {
    pub const TYPE: u32 = 1;
    pub const SIZE: u32 = 2;
    pub const ALLOCATED: u32 = 4;
    pub const FILES: u32 = 8;
    pub const FOLDERS: u32 = 16;
    pub const PERCENT: u32 = 32;
    pub const MODIFIED: u32 = 64;
    pub const ATTRIBUTES: u32 = 128;
    pub const ALL: u32 = 255;
    /// Bit, command-line name, heading.
    pub const LIST: [(u32, &str, &str); 8] = [
        (TYPE, "type", "Type"),
        (PERCENT, "percent", "% of parent"),
        (SIZE, "size", "Size"),
        (ALLOCATED, "allocated", "Allocated"),
        (FILES, "files", "Files"),
        (FOLDERS, "folders", "Folders"),
        (MODIFIED, "modified", "Last change"),
        (ATTRIBUTES, "attributes", "Attributes"),
    ];

    /// "size,files,modified" to a column set.
    pub fn parse(list: &str) -> Result<u32, String> {
        list.split(',').map(str::trim).filter(|s| !s.is_empty()).try_fold(0, |acc, name| {
            LIST.iter()
                .find(|(_, n, _)| n.eq_ignore_ascii_case(name))
                .map(|(b, _, _)| acc | b)
                .ok_or_else(|| format!("unknown column '{name}' (use {})", LIST.map(|c| c.1).join(", ")))
        })
    }
}

/// Charts a report includes (HTML, PDF, Excel).
pub mod chart {
    pub const TREEMAP: u32 = 1;
    pub const FOLDERS: u32 = 2;
    pub const GROUPS: u32 = 4;
    pub const EXTENSIONS: u32 = 8;
    pub const AGE: u32 = 16;
    pub const LARGEST: u32 = 32;
    pub const ALL: u32 = 63;
    /// Bit, command-line name, heading.
    pub const LIST: [(u32, &str, &str); 6] = [
        (TREEMAP, "treemap", "Treemap"),
        (FOLDERS, "folders", "Space by folder"),
        (GROUPS, "groups", "Space by file type"),
        (EXTENSIONS, "extensions", "Top extensions"),
        (AGE, "age", "Age of files"),
        (LARGEST, "largest", "Largest files"),
    ];

    /// "treemap,groups", "all" or "none" to a chart set.
    pub fn parse(list: &str) -> Result<u32, String> {
        match list.trim().to_ascii_lowercase().as_str() {
            "all" => return Ok(ALL),
            "none" | "" => return Ok(0),
            _ => {}
        }
        list.split(',').map(str::trim).filter(|s| !s.is_empty()).try_fold(0, |acc, name| {
            LIST.iter()
                .find(|(_, n, _)| n.eq_ignore_ascii_case(name))
                .map(|(b, _, _)| acc | b)
                .ok_or_else(|| format!("unknown chart '{name}' (use all, none or {})", LIST.map(|c| c.1).join(", ")))
        })
    }
}

/// Which items a report lists and how.
#[derive(Debug, Clone)]
pub struct ReportScope {
    /// Folder levels below the root to list (0 = root only).
    pub max_depth: usize,
    /// Also list files, not only folders.
    pub include_files: bool,
    /// Leave out items smaller than this ("hide small folders").
    pub min_size: u64,
    /// `col::*` bits.
    pub columns: u32,
    /// Sizes as exact byte counts instead of "1.5 GB".
    pub raw_units: bool,
    /// Report heading; the root path when None.
    pub title: Option<String>,
    /// `chart::*` bits.
    pub charts: u32,
    /// File groups for the "file type" chart and treemap colours.
    pub groups: Vec<crate::settings::GroupDef>,
}

impl Default for ReportScope {
    fn default() -> Self {
        Self { max_depth: usize::MAX, include_files: false, min_size: 0, columns: col::ALL, raw_units: false, title: None, charts: chart::ALL, groups: crate::settings::default_groups() }
    }
}

impl ReportScope {
    fn size(&self, v: u64) -> String {
        if self.raw_units { v.to_string() } else { format::size(v) }
    }
    fn title(&self, root: &Node) -> String {
        self.title.clone().unwrap_or_else(|| root.display_name())
    }
    fn cols(&self) -> impl Iterator<Item = (u32, &'static str)> + '_ {
        col::LIST.iter().filter(|c| self.columns & c.0 != 0).map(|c| (c.0, c.2))
    }
}

fn visit<'a>(n: &'a Node, path: &str, depth: usize, scope: &ReportScope, f: &mut dyn FnMut(&str, usize, &'a Node)) {
    f(path, depth, n);
    if depth >= scope.max_depth {
        return;
    }
    for c in &n.children {
        if (c.is_dir || scope.include_files) && c.size >= scope.min_size {
            visit(c, &crate::node::join(path, &c.name), depth + 1, scope, f);
        }
    }
}

/// One CSV field: quoted when needed. Values starting with a formula
/// character get a leading apostrophe so spreadsheets do not evaluate them.
fn csv_field(s: &str) -> String {
    let s = if s.starts_with(['=', '+', '-', '@', '\t', '\r']) { format!("'{s}") } else { s.to_string() };
    if s.contains([',', '"', '\n', '\r']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s }
}

/// One line of a flat report.
pub struct ReportRow<'a> {
    pub path: String,
    pub depth: usize,
    pub node: &'a Node,
    /// Share of the parent's size in percent (100 for the root).
    pub pct: f64,
}

/// The items a report lists, depth first, with their share of the parent.
pub fn rows<'a>(root: &'a Node, scope: &ReportScope) -> Vec<ReportRow<'a>> {
    let mut out = Vec::new();
    let mut parents: Vec<u64> = Vec::new();
    visit(root, &root.name, 0, scope, &mut |path, depth, n| {
        parents.truncate(depth);
        let parent = parents.last().copied().unwrap_or(n.size);
        let pct = if parent == 0 { 0.0 } else { n.size as f64 * 100.0 / parent as f64 };
        let path = if depth == 0 { root.display_name() } else { path.to_string() };
        out.push(ReportRow { path, depth, node: n, pct });
        parents.push(n.size);
    });
    out
}

fn last_change(n: &Node) -> i64 {
    if n.is_dir { n.newest } else { n.modified }
}

/// Attribute letters as Explorer shows them: R H S A C E.
pub fn attr_letters(a: u32) -> String {
    [(0x1, 'R'), (0x2, 'H'), (0x4, 'S'), (0x20, 'A'), (0x800, 'C'), (0x4000, 'E'), (0x400, 'L'), (0x1000, 'O')]
        .iter()
        .filter(|(b, _)| a & b != 0)
        .map(|(_, c)| *c)
        .collect()
}

/// Text of one column for a row, as shown in documents.
fn cell(c: u32, r: &ReportRow, s: &ReportScope) -> String {
    let n = r.node;
    match c {
        col::TYPE => (if n.is_dir { "Folder" } else { "File" }).into(),
        col::SIZE => s.size(n.size),
        col::ALLOCATED => s.size(n.allocated),
        col::FILES => n.files.to_string(),
        col::FOLDERS => if n.is_dir { n.dirs.to_string() } else { String::new() },
        col::PERCENT => format!("{:.1}%", r.pct),
        col::MODIFIED => format::date(last_change(n)),
        _ => attr_letters(n.attributes),
    }
}

pub fn csv(root: &Node, scope: &ReportScope) -> String {
    let mut out = String::from("Path");
    for (_, h) in scope.cols() {
        out.push(',');
        out.push_str(h);
    }
    out.push('\n');
    for r in rows(root, scope) {
        out.push_str(&csv_field(&r.path));
        for (c, _) in scope.cols() {
            out.push(',');
            // data for spreadsheets: plain numbers
            let v = match c {
                col::SIZE => r.node.size.to_string(),
                col::ALLOCATED => r.node.allocated.to_string(),
                col::PERCENT => format!("{:.1}", r.pct),
                _ => cell(c, &r, scope),
            };
            out.push_str(&csv_field(&v));
        }
        out.push('\n');
    }
    out
}

/// Excel workbook with one sheet. Paths are written as text cells, so
/// nothing in a file name is evaluated as a formula.
pub fn xlsx(root: &Node, scope: &ReportScope) -> Result<Vec<u8>, String> {
    use rust_xlsxwriter::{Format, Workbook};
    let mut wb = Workbook::new();
    let ws = wb.add_worksheet();
    let e = |r: Result<&mut rust_xlsxwriter::Worksheet, rust_xlsxwriter::XlsxError>| r.map(|_| ()).map_err(|e| e.to_string());
    let bold = Format::new().set_bold();
    let pct = Format::new().set_num_format("0.0%");
    let num = Format::new().set_num_format("#,##0");
    e(ws.write_string_with_format(0, 0, scope.title(root), &bold.clone().set_font_size(14)))?;
    let head = 2u32;
    e(ws.write_string_with_format(head, 0, "Path", &bold))?;
    let cols: Vec<(u32, &str)> = scope.cols().collect();
    for (i, (_, h)) in cols.iter().enumerate() {
        e(ws.write_string_with_format(head, i as u16 + 1, *h, &bold))?;
    }
    for (i, r) in rows(root, scope).into_iter().enumerate() {
        let (row, n) = (head + 1 + i as u32, r.node);
        e(ws.write_string(row, 0, format!("{}{}", "  ".repeat(r.depth), if r.depth == 0 { &r.path } else { &n.name })))?;
        for (j, (c, _)) in cols.iter().enumerate() {
            let k = j as u16 + 1;
            match *c {
                col::SIZE => e(ws.write_number_with_format(row, k, n.size as f64, &num))?,
                col::ALLOCATED => e(ws.write_number_with_format(row, k, n.allocated as f64, &num))?,
                col::FILES => e(ws.write_number(row, k, n.files as f64))?,
                col::FOLDERS if n.is_dir => e(ws.write_number(row, k, n.dirs as f64))?,
                col::PERCENT => e(ws.write_number_with_format(row, k, r.pct / 100.0, &pct))?,
                c => e(ws.write_string(row, k, cell(c, &r, scope)))?,
            }
        }
    }
    ws.set_column_width(0, 60).map_err(|e| e.to_string())?;
    for c in 1..=cols.len() as u16 {
        ws.set_column_width(c, 16).map_err(|e| e.to_string())?;
    }
    ws.set_freeze_panes(head + 1, 0).map_err(|e| e.to_string())?;
    ws.autofilter(head, 0, head, cols.len() as u16).map_err(|e| e.to_string())?;
    let charts = charts(root, scope);
    if !charts.is_empty() {
        use rust_xlsxwriter::{Chart as XChart, ChartType};
        let cs = wb.add_worksheet();
        cs.set_name("Charts").map_err(|e| e.to_string())?;
        cs.set_column_width(0, 36).map_err(|e| e.to_string())?;
        cs.set_column_width(1, 12).map_err(|e| e.to_string())?;
        let mut row = 0u32;
        for ch in &charts {
            e(cs.write_string_with_format(row, 0, ch.title, &bold))?;
            e(cs.write_string_with_format(row, 1, "Size (MB)", &bold))?;
            let mb = Format::new().set_num_format("#,##0.0");
            for (i, (label, v)) in ch.items.iter().enumerate() {
                let r = row + 1 + i as u32;
                e(cs.write_string(r, 0, label))?;
                e(cs.write_number_with_format(r, 1, *v as f64 / 1_048_576.0, &mb))?;
            }
            let (first, last) = (row + 1, row + ch.items.len() as u32);
            let mut xc = XChart::new(if ch.kind == ChartKind::Pie { ChartType::Pie } else { ChartType::Bar });
            xc.add_series().set_categories(("Charts", first, 0, last, 0)).set_values(("Charts", first, 1, last, 1)).set_name(ch.title);
            xc.title().set_name(ch.title);
            if ch.kind == ChartKind::Bar {
                xc.legend().set_hidden();
                xc.x_axis().set_reverse(); // category axis of a bar chart: biggest at the top, as in the list
            }
            cs.insert_chart(row, 3, &xc).map_err(|e| e.to_string())?;
            row += (ch.items.len() as u32 + 2).max(17);
        }
    }
    wb.save_to_buffer().map_err(|e| e.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ChartKind {
    Pie,
    Bar,
}

/// One statistics chart of a report: labels and byte sizes, in display order.
#[derive(Debug, Clone)]
pub struct Chart {
    pub title: &'static str,
    pub kind: ChartKind,
    pub items: Vec<(String, u64)>,
}

/// The pie and bar charts `scope` asks for (the treemap is drawn separately).
/// Charts with nothing to show are left out.
pub fn charts(root: &Node, scope: &ReportScope) -> Vec<Chart> {
    use crate::stats;
    let mut out = Vec::new();
    let mut add = |bit: u32, kind, items: Vec<(String, u64)>| {
        if scope.charts & bit != 0 && items.iter().any(|i| i.1 > 0) {
            let title = chart::LIST.iter().find(|c| c.0 == bit).map_or("", |c| c.2);
            out.push(Chart { title, kind, items });
        }
    };
    let pairs = |b: Vec<stats::Bucket>| b.into_iter().map(|b| (b.label, b.size)).collect::<Vec<_>>();
    if scope.charts & chart::FOLDERS != 0 {
        add(chart::FOLDERS, ChartKind::Pie, top_slices(root.children.iter().map(|c| (c.name.clone(), c.size)).collect()));
    }
    if scope.charts & chart::GROUPS != 0 {
        add(chart::GROUPS, ChartKind::Pie, top_slices(pairs(stats::groups(root, &scope.groups))));
    }
    if scope.charts & chart::EXTENSIONS != 0 {
        let mut v = pairs(stats::extensions(root));
        v.sort_by(|a, b| b.1.cmp(&a.1));
        v.truncate(10);
        add(chart::EXTENSIONS, ChartKind::Bar, v);
    }
    if scope.charts & chart::AGE != 0 {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        add(chart::AGE, ChartKind::Bar, pairs(stats::age(root, now)));
    }
    if scope.charts & chart::LARGEST != 0 {
        let files = stats::top_files(root, "", 10);
        add(chart::LARGEST, ChartKind::Bar, files.into_iter().map(|f| (f.path.rsplit('\\').next().unwrap_or(&f.path).to_string(), f.size)).collect());
    }
    out
}

/// SVG picture of a chart.
pub fn chart_svg(c: &Chart) -> String {
    match c.kind {
        ChartKind::Pie => pie_items_svg(c.title, &c.items),
        ChartKind::Bar => bar_svg(c.title, &c.items),
    }
}

fn shorten(s: &str, max: usize) -> String {
    if s.chars().count() > max { s.chars().take(max.saturating_sub(1)).chain(['…']).collect() } else { s.to_string() }
}

/// Horizontal bar chart, items in the given order.
pub fn bar_svg(title: &str, items: &[(String, u64)]) -> String {
    let max = items.iter().map(|i| i.1).max().unwrap_or(0).max(1);
    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"640\" height=\"{}\" font-family=\"sans-serif\" font-size=\"12\">\n\
<rect width=\"100%\" height=\"100%\" fill=\"#fff\"/>\n<text x=\"16\" y=\"24\" font-size=\"15\" font-weight=\"bold\">{}</text>\n",
        50 + items.len() * 26,
        xml_escape(title)
    );
    for (i, (label, v)) in items.iter().enumerate() {
        let y = 44 + i * 26;
        let w = (*v as f64 / max as f64 * 300.0).max(if *v > 0 { 1.0 } else { 0.0 });
        let (r, g, b) = crate::treemap::PALETTE[i % crate::treemap::PALETTE.len()];
        let _ = writeln!(
            out,
            "<text x=\"16\" y=\"{}\">{}</text><rect x=\"200\" y=\"{y}\" width=\"{w:.1}\" height=\"18\" rx=\"2\" fill=\"rgb({r},{g},{b})\"><title>{}</title></rect><text x=\"{:.1}\" y=\"{}\" fill=\"#444\">{}</text>",
            y + 13, xml_escape(&shorten(label, 28)), xml_escape(label), 206.0 + w, y + 13, format::size(*v)
        );
    }
    out.push_str("</svg>\n");
    out
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Self-contained HTML report with bars; print it from a browser to get a PDF.
/// With `print`, the browser's print dialog opens when the page loads.
pub fn html(root: &Node, scope: &ReportScope, print: bool) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{t}</title><style>\
body{{font:13px system-ui,sans-serif;margin:24px;color:#222}}h1{{font-size:18px}}\
table{{border-collapse:collapse;width:100%}}th,td{{padding:3px 8px;text-align:right;border-bottom:1px solid #e5e5e5;white-space:nowrap}}\
th{{background:#f3f3f3;position:sticky;top:0}}td.n,th.n{{text-align:left}}.b{{display:inline-block;height:9px;background:#4f86c6;vertical-align:middle}}\
.bw{{display:inline-block;width:100px;background:#eee;margin-right:6px}}\
.charts{{display:flex;flex-wrap:wrap;gap:16px;margin:12px 0 24px}}.charts>div{{border:1px solid #e5e5e5;border-radius:6px;overflow:hidden;break-inside:avoid}}\
.charts svg{{display:block;max-width:100%;height:auto}}@media print{{th{{position:static}}.charts{{display:block}}.charts>div{{margin-bottom:12px}}}}</style>{p}</head><body>\
<h1>{t}</h1><p>{size} in {files} files and {dirs} folders ({alloc} allocated). Report made {now}.</p>\
<table><tr><th class=n>Name</th>",
        t = html_escape(&scope.title(root)),
        p = if print { "<script>addEventListener('load',()=>print())</script>" } else { "" },
        size = scope.size(root.size),
        alloc = scope.size(root.allocated),
        files = root.files,
        dirs = root.dirs,
        now = format::date(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)),
    );
    let charts = charts(root, scope);
    if scope.charts & chart::TREEMAP != 0 || !charts.is_empty() {
        // the table header was already opened above; charts go before it
        let table_start = out.rfind("<table>").unwrap_or(out.len());
        let mut c = String::from("<div class=charts>");
        if scope.charts & chart::TREEMAP != 0 && root.size > 0 {
            let _ = write!(c, "<div>{}</div>", treemap_svg(root, 960.0, 480.0, &|n| n.size, &scope.groups));
        }
        for ch in &charts {
            let _ = write!(c, "<div>{}</div>", chart_svg(ch));
        }
        c.push_str("</div>");
        out.insert_str(table_start, &c);
    }
    for (_, h) in scope.cols() {
        let _ = write!(out, "<th>{h}</th>");
    }
    out.push_str("</tr>");
    for r in rows(root, scope) {
        let n = r.node;
        let _ = write!(
            out,
            "<tr><td class=n style=\"padding-left:{}px\">{}</td>",
            8 + r.depth * 16,
            html_escape(if r.depth == 0 { &r.path } else { &n.name })
        );
        for (c, _) in scope.cols() {
            if c == col::PERCENT {
                let _ = write!(out, "<td><span class=bw><span class=b style=\"width:{:.0}px\"></span></span>{:.1}%</td>", r.pct.clamp(0.0, 100.0), r.pct);
            } else {
                let _ = write!(out, "<td>{}</td>", html_escape(&cell(c, &r, scope)));
            }
        }
        out.push_str("</tr>");
    }
    out.push_str("</table></body></html>\n");
    out
}

/// Text for a PDF string in WinAnsi (Latin-1 subset); other characters become '?'.
/// shortcut: no font embedding, so names outside Latin-1 print as '?'; embed a TTF if that matters.
fn pdf_text(s: &str, max: usize) -> String {
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i + 1 >= max && s.chars().count() > max {
            out.push_str("...");
            break;
        }
        match c {
            '(' | ')' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            ' '..='~' => out.push(c),
            '\u{a0}'..='\u{ff}' => out.push_str(&format!("\\{:03o}", c as u32)),
            _ => out.push('?'),
        }
    }
    out
}

/// PDF report (A4 landscape, built-in Helvetica): the same table as the HTML report.
pub fn pdf(root: &Node, scope: &ReportScope) -> Vec<u8> {
    const W: f32 = 842.0;
    const H: f32 = 595.0;
    const ROW: f32 = 13.0;
    let rows = rows(root, scope);
    let per_page = ((H - 110.0) / ROW) as usize;
    // column widths from the right edge; the name column takes the rest
    let width = |c: u32| match c {
        col::PERCENT => 100.0,
        col::MODIFIED => 76.0,
        col::TYPE | col::FILES | col::FOLDERS | col::ATTRIBUTES => 50.0,
        _ => 70.0,
    };
    let mut cols: Vec<(f32, u32, &str)> = Vec::new();
    let mut x = W - 36.0 - scope.cols().map(|(c, _)| width(c)).sum::<f32>();
    let name_w = x - 46.0;
    for (c, h) in scope.cols() {
        cols.push((x, c, h));
        x += width(c);
    }
    let mut pages = pdf_chart_pages(root, scope, W, H);
    let first_table_page = pages.len();
    let chunks: Vec<&[ReportRow]> = if rows.is_empty() { vec![&[]] } else { rows.chunks(per_page.max(1)).collect() };
    let npages = first_table_page + chunks.len();
    for (pi, chunk) in chunks.iter().enumerate() {
        let mut c = String::new();
        let text = |c: &mut String, x: f32, y: f32, size: f32, bold: bool, t: &str| {
            let _ = writeln!(c, "BT /{} {size} Tf {x:.1} {y:.1} Td ({t}) Tj ET", if bold { "F2" } else { "F1" });
        };
        let mut y = H - 40.0;
        if pi == 0 && first_table_page == 0 {
            text(&mut c, 36.0, y, 14.0, true, &pdf_text(&scope.title(root), 90));
            y -= 18.0;
            let line = format!(
                "{} in {} files and {} folders ({} allocated)",
                scope.size(root.size), root.files, root.dirs, scope.size(root.allocated)
            );
            text(&mut c, 36.0, y, 9.0, false, &pdf_text(&line, 150));
        }
        text(&mut c, W - 110.0, 20.0, 8.0, false, &format!("Page {} of {npages}", first_table_page + pi + 1));
        y = H - 85.0;
        text(&mut c, 36.0, y, 8.0, true, "Name");
        for (x, _, h) in &cols {
            text(&mut c, *x, y, 8.0, true, &pdf_text(h, 20));
        }
        let _ = writeln!(c, "0.8 G 36 {:.1} m {:.1} {:.1} l S", y - 4.0, W - 36.0, y - 4.0);
        for r in chunk.iter() {
            y -= ROW;
            let n = r.node;
            let name = if r.depth == 0 { r.path.as_str() } else { n.name.as_str() };
            let indent = (r.depth as f32 * 10.0).min(name_w / 2.0);
            text(&mut c, 36.0 + indent, y, 8.0, n.is_dir, &pdf_text(name, ((name_w - indent) / 4.4).max(4.0) as usize));
            for (x, col_bit, _) in &cols {
                if *col_bit == col::PERCENT {
                    let bar = (r.pct.clamp(0.0, 100.0) as f32) * 0.6;
                    let _ = writeln!(c, "0.92 g {x:.1} {:.1} 60 7 re f 0.31 0.53 0.78 rg {x:.1} {:.1} {bar:.1} 7 re f 0 g", y - 1.0, y - 1.0);
                    text(&mut c, x + 64.0, y, 8.0, false, &format!("{:.1}%", r.pct));
                } else {
                    text(&mut c, *x, y, 8.0, false, &pdf_text(&cell(*col_bit, r, scope), 18));
                }
            }
        }
        pages.push(c);
    }
    for p in pages.iter_mut().take(first_table_page) {
        *p = p.replace("@NPAGES@", &npages.to_string());
    }
    // Objects: 1 catalog, 2 pages, 3 F1, 4 F2, then (page, content) pairs.
    let mut objs: Vec<String> = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        format!("<< /Type /Pages /Count {} /Kids [{}] >>", pages.len(), (0..pages.len()).map(|i| format!("{} 0 R", 5 + i * 2)).collect::<Vec<_>>().join(" ")),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".into(),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>".into(),
    ];
    for (i, c) in pages.iter().enumerate() {
        objs.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {W} {H}] /Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> /Contents {} 0 R >>",
            6 + i * 2
        ));
        objs.push(format!("<< /Length {} >>\nstream\n{c}endstream", c.len()));
    }
    let mut out = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offsets.push(out.len());
        let _ = write!(out, "{} 0 obj\n{o}\nendobj\n", i + 1);
    }
    let xref = out.len();
    let _ = write!(out, "xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1);
    for o in offsets {
        let _ = write!(out, "{o:010} 00000 n \n");
    }
    let _ = write!(out, "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1);
    out.into_bytes()
}

fn pdf_put(c: &mut String, x: f32, y: f32, size: f32, bold: bool, t: &str) {
    let _ = writeln!(c, "BT /{} {size} Tf {x:.1} {y:.1} Td ({t}) Tj ET", if bold { "F2" } else { "F1" });
}

fn pdf_fill(c: &mut String, (r, g, b): (u8, u8, u8)) {
    let _ = write!(c, "{:.3} {:.3} {:.3} rg ", r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
}

/// Pages with the treemap and the statistics charts; page totals are left as `@NPAGES@`.
fn pdf_chart_pages(root: &Node, scope: &ReportScope, w: f32, h: f32) -> Vec<String> {
    use crate::treemap::{PALETTE, Rect, color, layout, resolve};
    let mut pages = Vec::new();
    let header = |c: &mut String, n: usize, first: bool| {
        if first {
            pdf_put(c, 36.0, h - 40.0, 14.0, true, &pdf_text(&scope.title(root), 90));
            let line = format!("{} in {} files and {} folders ({} allocated)", scope.size(root.size), root.files, root.dirs, scope.size(root.allocated));
            pdf_put(c, 36.0, h - 58.0, 9.0, false, &pdf_text(&line, 150));
        }
        pdf_put(c, w - 110.0, 20.0, 8.0, false, &format!("Page {n} of @NPAGES@"));
    };
    if scope.charts & chart::TREEMAP != 0 && root.size > 0 {
        let mut c = String::new();
        header(&mut c, 1, true);
        pdf_put(&mut c, 36.0, h - 84.0, 11.0, true, "Treemap");
        let top = h - 92.0;
        let area = Rect { x: 36.0, y: 0.0, w: w - 72.0, h: top - 40.0 };
        for t in layout(root, area, 3, &|n| n.size) {
            let n = resolve(root, &t.idx);
            let r = &t.rect;
            let y = top - r.y - r.h;
            pdf_fill(&mut c, color(n, t.depth, &scope.groups));
            let _ = writeln!(c, "{:.2} {y:.2} {:.2} {:.2} re B", r.x, r.w, r.h);
            if r.w > 36.0 && r.h > 11.0 {
                c.push_str("1 g ");
                pdf_put(&mut c, r.x + 2.0, y + r.h - 8.0, 6.5, false, &pdf_text(&n.name, (r.w / 3.6) as usize));
            }
        }
        pages.push(format!("0.2 G 0.3 w\n{c}"));
    }
    let charts = charts(root, scope);
    // two by two on a page
    for (pi, group) in charts.chunks(4).enumerate() {
        let mut c = String::new();
        let first = pages.is_empty() && pi == 0;
        header(&mut c, pages.len() + 1, first);
        let top0 = if first { h - 80.0 } else { h - 40.0 };
        let cell_h = (top0 - 40.0) / 2.0;
        for (i, ch) in group.iter().enumerate() {
            let x0 = 36.0 + (i % 2) as f32 * (w - 72.0) / 2.0;
            let top = top0 - (i / 2) as f32 * cell_h;
            c.push_str("0 g ");
            pdf_put(&mut c, x0, top - 12.0, 11.0, true, &pdf_text(ch.title, 50));
            match ch.kind {
                ChartKind::Pie => {
                    let total: u64 = ch.items.iter().map(|s| s.1).sum::<u64>().max(1);
                    let rad = ((cell_h - 40.0) / 2.0).min(90.0);
                    let (cx, cy) = (x0 + rad + 4.0, top - 24.0 - rad);
                    let mut a0 = std::f32::consts::FRAC_PI_2;
                    for (k, (label, v)) in ch.items.iter().enumerate() {
                        let frac = *v as f32 / total as f32;
                        let a1 = a0 - frac * std::f32::consts::TAU; // clockwise from the top
                        pdf_fill(&mut c, PALETTE[k % PALETTE.len()]);
                        let _ = write!(c, "1 G 0.8 w {cx:.2} {cy:.2} m {:.2} {:.2} l ", cx + rad * a0.cos(), cy + rad * a0.sin());
                        // Bezier arcs of at most 90 degrees
                        let segs = ((a0 - a1) / std::f32::consts::FRAC_PI_2).ceil().max(1.0) as usize;
                        let d = (a1 - a0) / segs as f32;
                        let kk = 4.0 / 3.0 * (d / 4.0).tan() * rad;
                        for sg in 0..segs {
                            let (s, e) = (a0 + d * sg as f32, a0 + d * (sg + 1) as f32);
                            let _ = write!(
                                c,
                                "{:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c ",
                                cx + rad * s.cos() - kk * s.sin(), cy + rad * s.sin() + kk * s.cos(),
                                cx + rad * e.cos() + kk * e.sin(), cy + rad * e.sin() - kk * e.cos(),
                                cx + rad * e.cos(), cy + rad * e.sin()
                            );
                        }
                        c.push_str("h B\n");
                        a0 = a1;
                        let ly = top - 30.0 - k as f32 * 12.0;
                        let lx = x0 + 2.0 * rad + 20.0;
                        let _ = writeln!(c, "{lx:.1} {:.1} 8 8 re f 0 g", ly - 1.0);
                        let line = format!("{} - {} ({:.1}%)", label, format::size(*v), frac * 100.0);
                        pdf_put(&mut c, lx + 12.0, ly, 7.5, false, &pdf_text(&line, 44));
                    }
                }
                ChartKind::Bar => {
                    let max = ch.items.iter().map(|i| i.1).max().unwrap_or(0).max(1);
                    let row = ((cell_h - 30.0) / ch.items.len().max(1) as f32).min(18.0);
                    for (k, (label, v)) in ch.items.iter().enumerate() {
                        let y = top - 30.0 - k as f32 * row;
                        c.push_str("0 g ");
                        pdf_put(&mut c, x0, y, 7.5, false, &pdf_text(label, 30));
                        let bw = (*v as f32 / max as f32 * 170.0).max(if *v > 0 { 0.5 } else { 0.0 });
                        pdf_fill(&mut c, PALETTE[k % PALETTE.len()]);
                        let _ = writeln!(c, "{:.1} {:.1} {bw:.1} {:.1} re f 0 g", x0 + 130.0, y - 2.0, row * 0.7);
                        pdf_put(&mut c, x0 + 134.0 + bw, y, 7.5, false, &format::size(*v));
                    }
                }
            }
        }
        pages.push(c);
    }
    pages
}

pub fn json(root: &Node, scope: &ReportScope) -> String {
    fn cut(n: &Node, depth: usize, scope: &ReportScope) -> Node {
        Node {
            children: if depth >= scope.max_depth {
                Vec::new()
            } else {
                n.children
                    .iter()
                    .filter(|c| (c.is_dir || scope.include_files) && c.size >= scope.min_size)
                    .map(|c| cut(c, depth + 1, scope))
                    .collect()
            },
            ..n.clone()
        }
    }
    serde_json::to_string_pretty(&cut(root, 0, scope)).unwrap_or_default()
}

/// Indented text tree: size, percentage of the parent, name.
pub fn text(root: &Node, scope: &ReportScope) -> String {
    let mut out = String::new();
    if let Some(t) = &scope.title {
        let _ = writeln!(out, "{t}\n");
    }
    for r in rows(root, scope) {
        let n = r.node;
        let _ = writeln!(
            out,
            "{:>12}  {:>5.1}%  {}{}{}",
            scope.size(n.size),
            r.pct,
            "  ".repeat(r.depth),
            if r.depth == 0 { r.path.as_str() } else { n.name.as_str() },
            if n.is_dir && r.depth > 0 { "\\" } else { "" }
        );
    }
    out
}

fn xml_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            // characters XML 1.0 cannot carry at all
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => o.push('\u{FFFD}'),
            c => o.push(c),
        }
    }
    o
}

/// XML report: nested `<folder>` and `<file>` elements with attributes.
pub fn xml(root: &Node, scope: &ReportScope) -> String {
    fn rec(n: &Node, depth: usize, scope: &ReportScope, out: &mut String) {
        let tag = if n.is_dir { "folder" } else { "file" };
        let _ = write!(
            out,
            "{}<{tag} name=\"{}\" size=\"{}\" allocated=\"{}\" files=\"{}\" folders=\"{}\" modified=\"{}\" attributes=\"{}\"",
            "  ".repeat(depth + 1),
            xml_escape(&if depth == 0 { n.display_name() } else { n.name.clone() }),
            n.size,
            n.allocated,
            n.files,
            n.dirs,
            format::date(last_change(n)),
            attr_letters(n.attributes)
        );
        let kids: Vec<&Node> = if depth >= scope.max_depth {
            Vec::new()
        } else {
            n.children.iter().filter(|c| (c.is_dir || scope.include_files) && c.size >= scope.min_size).collect()
        };
        if kids.is_empty() {
            out.push_str("/>\n");
            return;
        }
        out.push_str(">\n");
        for c in kids {
            rec(c, depth + 1, scope, out);
        }
        let _ = writeln!(out, "{}</{tag}>", "  ".repeat(depth + 1));
    }
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<sizecraft-report title=\"{}\" created=\"{}\">\n",
        xml_escape(&scope.title(root)),
        format::date(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64))
    );
    rec(root, 0, scope, &mut out);
    out.push_str("</sizecraft-report>\n");
    out
}

/// SQLite database at `path` (replaced if it exists) with one `items` row
/// per listed file or folder; `parent` links rows into the tree.
pub fn sqlite(root: &Node, scope: &ReportScope, path: &std::path::Path) -> Result<(), String> {
    use rusqlite::{Connection, params};
    let e = |e: rusqlite::Error| e.to_string();
    if path.exists() {
        std::fs::remove_file(path).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    let mut db = Connection::open(path).map_err(e)?;
    db.execute_batch(
        "CREATE TABLE report (title TEXT, root TEXT, created TEXT);
         CREATE TABLE items (id INTEGER PRIMARY KEY, parent INTEGER REFERENCES items(id), path TEXT NOT NULL, name TEXT NOT NULL,
           is_folder INTEGER NOT NULL, size INTEGER, allocated INTEGER, files INTEGER, folders INTEGER,
           percent_of_parent REAL, modified TEXT, attributes TEXT);
         CREATE INDEX items_parent ON items(parent);",
    )
    .map_err(e)?;
    let tx = db.transaction().map_err(e)?;
    tx.execute(
        "INSERT INTO report VALUES (?1, ?2, datetime('now'))",
        params![scope.title(root), root.display_name()],
    )
    .map_err(e)?;
    {
        let mut ins = tx.prepare("INSERT INTO items VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)").map_err(e)?;
        let mut parents: Vec<i64> = Vec::new();
        for (i, r) in rows(root, scope).iter().enumerate() {
            let id = i as i64 + 1;
            parents.truncate(r.depth);
            let n = r.node;
            ins.execute(params![
                id,
                parents.last(),
                r.path,
                if r.depth == 0 { &r.path } else { &n.name },
                n.is_dir,
                n.size as i64,
                n.allocated as i64,
                n.files as i64,
                n.dirs as i64,
                r.pct,
                format::date(last_change(n)),
                attr_letters(n.attributes)
            ])
            .map_err(e)?;
            parents.push(id);
        }
    }
    tx.commit().map_err(e)
}

/// SVG picture of the treemap of `node`, `levels` deep, coloured by file group.
pub fn treemap_svg(node: &Node, w: f32, h: f32, value: &dyn Fn(&Node) -> u64, groups: &[crate::settings::GroupDef]) -> String {
    use crate::treemap::{Rect, color, layout, resolve};
    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{}\" font-family=\"sans-serif\" font-size=\"11\">\n\
<rect width=\"100%\" height=\"100%\" fill=\"#202020\"/>\n<text x=\"4\" y=\"15\" fill=\"#fff\" font-size=\"13\">{}</text>\n",
        h + 22.0,
        xml_escape(&format!("{} — {}", node.display_name(), format::size(value(node))))
    );
    for t in layout(node, Rect { x: 0.0, y: 22.0, w, h }, 3, value) {
        let n = resolve(node, &t.idx);
        let (r, g, b) = color(n, t.depth, groups);
        let x = &t.rect;
        let _ = writeln!(
            out,
            "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" rx=\"2\" fill=\"rgb({r},{g},{b})\" stroke=\"#0008\"><title>{}</title></rect>",
            x.x, x.y, x.w, x.h,
            xml_escape(&format!("{} ({})", n.name, format::size(n.size)))
        );
        if x.w > 40.0 && x.h > 14.0 {
            let max = (x.w / 6.5) as usize;
            let label: String = if n.name.chars().count() > max { n.name.chars().take(max.saturating_sub(1)).chain(['…']).collect() } else { n.name.clone() };
            let _ = writeln!(out, "<text x=\"{:.1}\" y=\"{:.1}\" fill=\"#fff\">{}</text>", x.x + 3.0, x.y + 12.0, xml_escape(&label));
        }
    }
    out.push_str("</svg>\n");
    out
}

/// SVG pie chart of statistics buckets (the 11 biggest; the rest as "Others"), with a legend.
pub fn pie_svg(title: &str, buckets: &[crate::stats::Bucket]) -> String {
    pie_items_svg(title, &pie_slices(buckets))
}

/// SVG pie chart of (label, size) slices, with a legend.
pub fn pie_items_svg(title: &str, slices: &[(String, u64)]) -> String {
    let total: u64 = slices.iter().map(|s| s.1).sum::<u64>().max(1);
    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"640\" height=\"{}\" font-family=\"sans-serif\" font-size=\"12\">\n\
<rect width=\"100%\" height=\"100%\" fill=\"#fff\"/>\n<text x=\"16\" y=\"24\" font-size=\"15\" font-weight=\"bold\">{}</text>\n",
        (60 + slices.len() * 22).max(330),
        xml_escape(title)
    );
    let (cx, cy, r) = (160.0f64, 180.0f64, 130.0f64);
    let mut a0 = -std::f64::consts::FRAC_PI_2;
    for (i, (label, v)) in slices.iter().enumerate() {
        let (cr, cg, cb) = crate::treemap::PALETTE[i % crate::treemap::PALETTE.len()];
        let frac = *v as f64 / total as f64;
        let a1 = a0 + frac * std::f64::consts::TAU;
        let fill = format!("rgb({cr},{cg},{cb})");
        if frac >= 0.9999 {
            let _ = writeln!(out, "<circle cx=\"{cx}\" cy=\"{cy}\" r=\"{r}\" fill=\"{fill}\"/>");
        } else if frac > 0.0 {
            let _ = writeln!(
                out,
                "<path d=\"M{cx},{cy} L{:.2},{:.2} A{r},{r} 0 {} 1 {:.2},{:.2} Z\" fill=\"{fill}\" stroke=\"#fff\"/>",
                cx + r * a0.cos(), cy + r * a0.sin(),
                (frac > 0.5) as u8,
                cx + r * a1.cos(), cy + r * a1.sin()
            );
        }
        a0 = a1;
        let y = 60 + i * 22;
        let _ = writeln!(
            out,
            "<rect x=\"330\" y=\"{}\" width=\"14\" height=\"14\" fill=\"{fill}\"/><text x=\"352\" y=\"{}\">{} — {} ({:.1}%)</text>",
            y - 11, y, xml_escape(&shorten(label, 32)), format::size(*v), frac * 100.0
        );
    }
    out.push_str("</svg>\n");
    out
}

/// The slices a pie chart shows: the 11 biggest buckets and "Others".
pub fn pie_slices(buckets: &[crate::stats::Bucket]) -> Vec<(String, u64)> {
    top_slices(buckets.iter().map(|b| (b.label.clone(), b.size)).collect())
}

/// Biggest first, empty ones dropped, everything after the 11th merged into "Others".
fn top_slices(mut v: Vec<(String, u64)>) -> Vec<(String, u64)> {
    v.retain(|s| s.1 > 0);
    v.sort_by(|a, b| b.1.cmp(&a.1));
    if v.len() > 12 {
        let rest: u64 = v[11..].iter().map(|s| s.1).sum();
        v.truncate(11);
        v.push(("Others".into(), rest));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Node {
        let mut sub = Node { name: "=sub,x".into(), is_dir: true, ..Default::default() };
        sub.children = vec![Node { name: "f.txt".into(), size: 30, files: 1, ..Default::default() }];
        let mut root = Node { name: "C:\\R".into(), is_dir: true, ..Default::default() };
        root.children = vec![sub, Node { name: "g".into(), size: 10, files: 1, ..Default::default() }];
        root.recompute();
        root
    }

    #[test]
    fn csv_quotes_and_scope() {
        let c = csv(&sample(), &ReportScope::default());
        let lines: Vec<&str> = c.lines().collect();
        assert_eq!(lines.len(), 3, "{c}");
        assert!(lines[0].starts_with("Path,Type,% of parent,Size,"));
        assert!(lines[1].starts_with("C:\\R,Folder,100.0,40,"), "{}", lines[1]);
        // path does not start with '=', so no apostrophe; comma forces quotes
        assert!(lines[2].starts_with("\"C:\\R\\=sub,x\",Folder,75.0,30,"), "{}", lines[2]);
        let all = csv(&sample(), &ReportScope { include_files: true, ..Default::default() });
        assert_eq!(all.lines().count(), 5);
        assert_eq!(csv_field("=cmd"), "'=cmd");
        // columns, hide small items
        let some = ReportScope { include_files: true, min_size: 20, columns: col::parse("size, files").unwrap(), ..Default::default() };
        assert_eq!(csv(&sample(), &some), "Path,Size,Files\nC:\\R,40,2\n\"C:\\R\\=sub,x\",30,1\n\"C:\\R\\=sub,x\\f.txt\",30,1\n");
        assert!(col::parse("size,bogus").is_err());
    }

    #[test]
    fn text_and_json() {
        let t = text(&sample(), &ReportScope { max_depth: 1, include_files: true, ..Default::default() });
        assert_eq!(t.lines().count(), 3);
        assert!(t.lines().nth(1).unwrap().contains("75.0%"));
        let raw = text(&sample(), &ReportScope { raw_units: true, title: Some("T".into()), ..Default::default() });
        assert!(raw.starts_with("T\n\n") && raw.contains("          40  100.0%  C:\\R"), "{raw}");
        let j = json(&sample(), &ReportScope { max_depth: 0, ..Default::default() });
        let n: Node = serde_json::from_str(&j).unwrap();
        assert!(n.children.is_empty() && n.size == 40);
    }

    #[test]
    fn html_escapes_and_xlsx_builds() {
        let mut t = sample();
        t.children[1].name = "<script>".into();
        let h = html(&t, &ReportScope { include_files: true, ..Default::default() }, false);
        assert!(h.contains("&lt;script&gt;") && !h.contains("<script>"));
        assert!(html(&t, &ReportScope::default(), true).contains("<script>addEventListener('load',()=>print())</script>"));
        let x = xlsx(&t, &ReportScope::default()).unwrap();
        assert_eq!(&x[..2], b"PK");
    }

    #[test]
    fn xml_sqlite_and_svg() {
        let mut t = sample();
        t.children[1].name = "a&b\u{1}<".into();
        let x = xml(&t, &ReportScope { include_files: true, ..Default::default() });
        assert!(x.contains("<file name=\"a&amp;b\u{FFFD}&lt;\" size=\"10\""), "{x}");
        assert!(x.contains("<folder name=\"=sub,x\" size=\"30\"") && x.trim_end().ends_with("</sizecraft-report>"));

        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("r.sqlite");
        sqlite(&t, &ReportScope { include_files: true, ..Default::default() }, &db).unwrap();
        sqlite(&t, &ReportScope { include_files: true, ..Default::default() }, &db).unwrap(); // replaces
        let c = rusqlite::Connection::open(&db).unwrap();
        let (n, kids): (i64, i64) = c
            .query_row("SELECT count(*), (SELECT count(*) FROM items WHERE parent = 1) FROM items", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!((n, kids), (4, 2));
        let size: i64 = c.query_row("SELECT size FROM items WHERE name = 'f.txt'", [], |r| r.get(0)).unwrap();
        assert_eq!(size, 30);

        let svg = treemap_svg(&t, 400.0, 300.0, &|n| n.size, &crate::settings::default_groups());
        assert!(svg.starts_with("<svg") && svg.matches("<rect").count() == 4, "{svg}");
        let b = |l: &str, s| crate::stats::Bucket { label: l.into(), size: s, ..Default::default() };
        let pie = pie_svg("Types & more", &[b("a", 3), b("b", 1)]);
        assert!(pie.contains("Types &amp; more") && pie.matches("<path").count() == 2 && pie.contains("75.0%"));
        assert_eq!(pie_slices(&(0..20).map(|i| b("x", i + 1)).collect::<Vec<_>>()).len(), 12);
    }

    #[test]
    fn reports_carry_charts() {
        let t = sample();
        let all = ReportScope { include_files: true, ..Default::default() };
        let cs = charts(&t, &all);
        assert!(cs.iter().any(|c| c.title == "Space by folder" && c.kind == ChartKind::Pie));
        assert!(cs.iter().any(|c| c.title == "Largest files" && c.items[0].1 == 30), "{cs:?}");
        let h = html(&t, &all, false);
        assert!(h.contains("<div class=charts>") && h.find("<div class=charts>") < h.find("<table>"));
        assert_eq!(h.matches("<svg").count(), 1 + cs.len());
        let none = ReportScope { charts: 0, ..all.clone() };
        assert!(!html(&t, &none, false).contains("<svg") && charts(&t, &none).is_empty());

        let pdf_all = String::from_utf8(pdf(&t, &all)).unwrap();
        let pdf_none = String::from_utf8(pdf(&t, &none)).unwrap();
        assert!(pdf_all.matches("/Type /Page ").count() > pdf_none.matches("/Type /Page ").count());
        assert!(!pdf_all.contains("@NPAGES@") && pdf_all.contains(" c ") && pdf_all.contains("(Treemap)"));

        let x = xlsx(&t, &all).unwrap();
        let zip = String::from_utf8_lossy(&x);
        assert!(zip.contains("xl/charts/chart1.xml"));
        assert_eq!(chart::parse("treemap, age").unwrap(), chart::TREEMAP | chart::AGE);
        assert_eq!(chart::parse("none").unwrap(), 0);
        assert!(chart::parse("pies").is_err());
    }

    #[test]
    fn pdf_structure_and_escaping() {
        let mut t = sample();
        t.children[1].name = "a(b)\\c é 漢".into();
        let p = String::from_utf8(pdf(&t, &ReportScope { include_files: true, ..Default::default() })).unwrap();
        assert!(p.starts_with("%PDF-1.4") && p.ends_with("%%EOF\n"));
        assert!(p.contains("(a\\(b\\)\\\\c \\351 ?)"), "{p}");
        // every xref offset points at its object
        let xref = p.rfind("xref\n").unwrap();
        for (i, line) in p[xref..].lines().skip(3).take_while(|l| l.ends_with(" n ")).enumerate() {
            let off: usize = line[..10].parse().unwrap();
            assert!(p[off..].starts_with(&format!("{} 0 obj", i + 1)));
        }
        let many = Node { children: (0..100).map(|i| Node { name: format!("d{i}"), is_dir: true, ..Default::default() }).collect(), ..t };
        assert!(String::from_utf8(pdf(&many, &ReportScope { charts: 0, ..Default::default() })).unwrap().contains("/Count 3"));
        let few = ReportScope { columns: col::SIZE, ..Default::default() };
        assert!(String::from_utf8(pdf(&many, &few)).unwrap().contains("(Size) Tj"));
    }
}
