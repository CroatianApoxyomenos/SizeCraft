//! File search over a scanned tree: name pattern, size and age limits, a
//! filter expression (`expr`), plus built-in searches (long paths,
//! temporary files, recently created files).

use crate::format::wildcard;
use crate::node::Node;
use crate::stats::FileRef;
use std::sync::Arc;

#[derive(Debug, Clone, Default)]
pub struct Query {
    /// Wildcard patterns, any of which may match the name; empty = all.
    pub names: Vec<String>,
    pub min_size: Option<u64>,
    pub max_size: Option<u64>,
    /// Only files last modified before `now - older_than_days`.
    pub older_than_days: Option<u32>,
    /// Only files last modified after `now - newer_than_days`.
    pub newer_than_days: Option<u32>,
    /// Only paths at least this many characters long.
    pub min_path_len: Option<usize>,
    pub include_folders: bool,
    /// Filter expression; must also match.
    pub filter: Option<Arc<crate::expr::Filter>>,
    pub limit: Option<usize>,
}

impl Query {
    /// Temporary and leftover files, like the built-in "temporary files" search.
    pub fn temporary() -> Self {
        Query {
            names: ["*.tmp", "*.temp", "~*", "*.bak", "*.old", "*.dmp", "*.chk", "thumbs.db", "*.log"]
                .map(String::from)
                .to_vec(),
            ..Default::default()
        }
    }

    /// Paths longer than the classic MAX_PATH limit.
    pub fn long_paths() -> Self {
        Query { min_path_len: Some(260), include_folders: true, ..Default::default() }
    }

    /// Files created in the last 30 days.
    pub fn recently_created(now: i64) -> Self {
        let f = crate::expr::Filter::parse("created > 30d ago", now, &[]).expect("built-in filter");
        Query { filter: Some(Arc::new(f)), ..Default::default() }
    }

    pub fn matches(&self, path: &str, n: &Node, depth: usize, now: i64) -> bool {
        if n.is_dir && !self.include_folders {
            return false;
        }
        if !self.names.is_empty() && !self.names.iter().any(|p| wildcard(p, &n.name)) {
            return false;
        }
        let day = 86_400i64;
        self.min_size.is_none_or(|m| n.size >= m)
            && self.max_size.is_none_or(|m| n.size <= m)
            && self.older_than_days.is_none_or(|d| n.modified < now - d as i64 * day)
            && self.newer_than_days.is_none_or(|d| n.modified >= now - d as i64 * day)
            && self.min_path_len.is_none_or(|l| path.chars().count() >= l)
            && self.filter.as_ref().is_none_or(|f| f.matches(&crate::expr::Item { path, node: n, depth }))
    }
}

/// Runs `q` over the tree; results biggest first.
pub fn run(root: &Node, base: &str, q: &Query, now: i64) -> Vec<FileRef> {
    fn rec(n: &Node, path: &str, depth: usize, q: &Query, now: i64, out: &mut Vec<FileRef>) {
        for c in &n.children {
            let p = crate::node::join(path, &c.name);
            if q.matches(&p, c, depth + 1, now) {
                out.push(FileRef { path: p.clone(), size: c.size, allocated: c.allocated, modified: c.modified });
            }
            if c.is_dir {
                rec(c, &p, depth + 1, q, now, out);
            }
        }
    }
    let mut out = Vec::new();
    rec(root, base, 0, q, now, &mut out);
    out.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.path.cmp(&b.path)));
    if let Some(l) = q.limit {
        out.truncate(l);
    }
    out
}

/// The deepest folder nesting below the root and one path that reaches it.
pub fn deepest(root: &Node, base: &str) -> (usize, String) {
    let mut best = (0usize, base.to_string());
    let root_depth = base.trim_end_matches('\\').matches('\\').count();
    root.walk(base, &mut |p, n| {
        if n.is_dir {
            let d = p.matches('\\').count() - root_depth;
            if d > best.0 {
                best = (d, p.to_string());
            }
        }
    });
    best
}

/// Folders with no files anywhere inside (only empty folders, if any).
/// Only the outermost one is listed; links and folders that could not be
/// read are left out.
pub fn empty_folders(root: &Node, base: &str) -> Vec<FileRef> {
    fn rec(n: &Node, path: &str, out: &mut Vec<FileRef>) {
        for c in n.children.iter().filter(|c| c.is_dir && !c.is_reparse_point()) {
            let p = crate::node::join(path, &c.name);
            if c.files == 0 && c.errors == 0 {
                out.push(FileRef { path: p, size: 0, allocated: c.allocated, modified: c.modified });
            } else {
                rec(c, &p, out);
            }
        }
    }
    let mut out = Vec::new();
    rec(root, base, &mut out);
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// Files of 0 bytes.
pub fn empty_files(root: &Node, base: &str) -> Vec<FileRef> {
    let mut out = run(root, base, &Query { max_size: Some(0), ..Default::default() }, 0);
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// Shortcuts (.lnk) whose target file or folder no longer exists. Shortcuts
/// to drives that are not connected, to network places or to things that are
/// not files are not counted as broken.
pub fn broken_shortcuts(root: &Node, base: &str) -> Vec<FileRef> {
    let mut out = run(root, base, &Query { names: vec!["*.lnk".into()], ..Default::default() }, 0);
    // a drive that is missing or slow to answer is asked once, not once per shortcut
    let mut drives: std::collections::HashMap<u8, bool> = std::collections::HashMap::new();
    out.retain(|f| {
        std::fs::read(&f.path).ok().and_then(|b| shortcut_target(&b)).is_some_and(|t| {
            let letter = t.as_bytes()[0].to_ascii_uppercase();
            let here = *drives.entry(letter).or_insert_with(|| std::path::Path::new(&t[..3]).exists());
            here && !std::path::Path::new(&t).exists()
        })
    });
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// The local target path stored in a shortcut file (MS-SHLLINK), if it has one.
pub fn shortcut_target(b: &[u8]) -> Option<String> {
    let u16_at = |o: usize| Some(u16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?) as usize);
    let u32_at = |o: usize| Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?) as usize);
    if u32_at(0)? != 0x4C {
        return None;
    }
    let flags = u32_at(0x14)?;
    let mut o = 0x4C;
    if flags & 1 != 0 {
        o += 2 + u16_at(o)?; // the target's ID list
    }
    if flags & 2 == 0 {
        return None; // no LinkInfo: not a plain file target
    }
    let (header, info_flags) = (u32_at(o + 4)?, u32_at(o + 8)?);
    if info_flags & 1 == 0 {
        return None; // network only
    }
    let path = if header >= 0x24 {
        let start = o + u32_at(o + 28)?;
        let units: Vec<u16> = b.get(start..)?.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&c| c != 0).collect();
        String::from_utf16(&units).ok()?
    } else {
        let start = o + u32_at(o + 16)?;
        let bytes: Vec<u8> = b.get(start..)?.iter().copied().take_while(|&c| c != 0).collect();
        // the code page is unknown: only trust plain ASCII
        String::from_utf8(bytes).ok().filter(|s| s.is_ascii())?
    };
    let suffix_at = o + u32_at(o + 24)?;
    let suffix: Vec<u8> = b.get(suffix_at..)?.iter().copied().take_while(|&c| c != 0).collect();
    let suffix = String::from_utf8(suffix).ok().filter(|s| s.is_ascii())?;
    let full = format!("{path}{suffix}");
    let ok = full.len() >= 3 && full.as_bytes()[1] == b':' && !full.contains('%');
    ok.then_some(full)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(name: &str, size: u64, modified: i64) -> Node {
        Node { name: name.into(), size, files: 1, modified, ..Default::default() }
    }

    #[test]
    fn query() {
        let mut sub = Node { name: "deep".into(), is_dir: true, ..Default::default() };
        sub.children = vec![f("x.tmp", 5, 0)];
        let mut root = Node { name: "R".into(), is_dir: true, ..Default::default() };
        root.children = vec![sub, f("big.iso", 1000, 100 * 86_400), f("a.txt", 1, 100 * 86_400)];
        root.recompute();
        let now = 101 * 86_400;
        let r = run(&root, "C:\\R", &Query { min_size: Some(2), ..Default::default() }, now);
        assert_eq!(r.iter().map(|f| f.size).collect::<Vec<_>>(), vec![1000, 5]);
        let r = run(&root, "C:\\R", &Query::temporary(), now);
        assert_eq!(r[0].path, "C:\\R\\deep\\x.tmp");
        let r = run(&root, "C:\\R", &Query { older_than_days: Some(30), ..Default::default() }, now);
        assert_eq!(r.len(), 1);
        let r = run(&root, "C:\\R", &Query { newer_than_days: Some(30), ..Default::default() }, now);
        assert_eq!(r.len(), 2);
        assert_eq!(deepest(&root, "C:\\R"), (1, "C:\\R\\deep".into()));
        let f = crate::expr::Filter::parse("depth = 2 or size > 999", now, &[]).unwrap();
        let r = run(&root, "C:\\R", &Query { filter: Some(Arc::new(f)), ..Default::default() }, now);
        assert_eq!(r.iter().map(|f| f.size).collect::<Vec<_>>(), vec![1000, 5]);
    }

    /// A shortcut file with an ANSI LinkInfo pointing at `target`.
    fn lnk(target: &str) -> Vec<u8> {
        let mut b = vec![0u8; 0x4C];
        b[0] = 0x4C;
        b[0x14] = 2; // HasLinkInfo
        let header = 0x1C;
        let path_off = header;
        let suffix_off = path_off + target.len() + 1;
        let size = suffix_off + 1;
        for v in [size, header, 1, 0, path_off, 0, suffix_off] {
            b.extend((v as u32).to_le_bytes());
        }
        b.extend(target.as_bytes());
        b.extend([0, 0]);
        b
    }

    #[test]
    fn quick_finds() {
        let d = |n: &str, kids: Vec<Node>| Node { name: n.into(), is_dir: true, children: kids, ..Default::default() };
        let mut root = d("R", vec![d("a", vec![d("b", vec![])]), d("c", vec![f("x", 0, 0), f("y", 3, 0)])]);
        root.recompute();
        assert_eq!(empty_folders(&root, "C:\\R").iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["C:\\R\\a"]);
        assert_eq!(empty_files(&root, "C:\\R").iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["C:\\R\\c\\x"]);
        assert_eq!(shortcut_target(&lnk("C:\\Windows\\notepad.exe")).as_deref(), Some("C:\\Windows\\notepad.exe"));
        assert_eq!(shortcut_target(&lnk("%windir%\\x")), None);
        assert_eq!(shortcut_target(b"not a link"), None);

        let dir = tempfile::tempdir().unwrap();
        let gone = dir.path().join("gone.txt");
        let here = dir.path().join("here.txt");
        std::fs::write(&here, "x").unwrap();
        std::fs::write(dir.path().join("bad.lnk"), lnk(&gone.to_string_lossy())).unwrap();
        std::fs::write(dir.path().join("good.lnk"), lnk(&here.to_string_lossy())).unwrap();
        let tree = crate::scan(dir.path(), &crate::ScanOptions::default(), &crate::ScanProgress::default());
        let base = dir.path().to_string_lossy().into_owned();
        let broken = broken_shortcuts(&tree, &base);
        assert_eq!(broken.len(), 1);
        assert!(broken[0].path.ends_with("bad.lnk"));
    }

    #[test]
    #[ignore = "reads this machine's Start menu"]
    fn real_shortcuts() {
        let dir = std::path::PathBuf::from(std::env::var("ProgramData").unwrap()).join("Microsoft\\Windows\\Start Menu\\Programs");
        let tree = crate::scan(&dir, &crate::ScanOptions::default(), &crate::ScanProgress::default());
        let base = dir.to_string_lossy().into_owned();
        let all = run(&tree, &base, &Query { names: vec!["*.lnk".into()], ..Default::default() }, 0);
        let read = all.iter().filter(|f| std::fs::read(&f.path).ok().and_then(|b| shortcut_target(&b)).is_some()).count();
        println!("{read} of {} shortcuts have a file target", all.len());
        for f in broken_shortcuts(&tree, &base) {
            println!("broken: {}", f.path);
        }
        assert!(read * 2 > all.len());
    }
}

#[cfg(test)]
mod timing {
    #[test]
    #[ignore = "times the broken-shortcut search on this machine's user folder"]
    fn broken_shortcuts_speed() {
        let dir = std::path::PathBuf::from(std::env::var("USERPROFILE").unwrap());
        let tree = crate::scan(&dir, &crate::ScanOptions::default(), &crate::ScanProgress::default());
        let base = dir.to_string_lossy().into_owned();
        let all = super::run(&tree, &base, &super::Query { names: vec!["*.lnk".into()], ..Default::default() }, 0);
        let t = std::time::Instant::now();
        let broken = super::broken_shortcuts(&tree, &base);
        println!("{} shortcuts, {} broken, {:.1} s", all.len(), broken.len(), t.elapsed().as_secs_f64());
    }
}
