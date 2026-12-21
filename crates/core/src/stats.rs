//! Statistics over a scanned tree: file types, file groups, age, top files.

use crate::node::{Node, join};
use crate::settings::GroupDef;
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

#[derive(Debug, Clone, Default, Serialize)]
pub struct Bucket {
    pub label: String,
    pub files: u64,
    pub size: u64,
    pub allocated: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileRef {
    pub path: String,
    pub size: u64,
    pub allocated: u64,
    pub modified: i64,
}

fn each_file<'a>(root: &'a Node, f: &mut dyn FnMut(&'a Node)) {
    for c in &root.children {
        if c.is_dir {
            each_file(c, f);
        } else {
            f(c);
        }
    }
}

fn add(b: &mut Bucket, n: &Node) {
    b.files += 1;
    b.size += n.size;
    b.allocated += n.allocated;
}

fn sorted(map: HashMap<String, Bucket>) -> Vec<Bucket> {
    let mut v: Vec<Bucket> = map.into_values().collect();
    v.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.label.cmp(&b.label)));
    v
}

/// Files per extension, biggest first. Files without one are "(none)".
pub fn extensions(root: &Node) -> Vec<Bucket> {
    let mut map: HashMap<String, Bucket> = HashMap::new();
    each_file(root, &mut |n| {
        let ext = n.extension().map_or_else(|| "(none)".to_string(), |e| format!(".{e}"));
        let b = map.entry(ext.clone()).or_insert_with(|| Bucket { label: ext, ..Default::default() });
        add(b, n);
    });
    sorted(map)
}

/// The group an extension belongs to (first match), or "Other".
pub fn group_name<'a>(defs: &'a [GroupDef], ext: &str) -> &'a str {
    defs.iter().find(|g| g.extensions.iter().any(|e| e.eq_ignore_ascii_case(ext))).map_or("Other", |g| g.name.as_str())
}

/// Files per file group (as defined in the settings), biggest first.
pub fn groups(root: &Node, defs: &[GroupDef]) -> Vec<Bucket> {
    let mut map: HashMap<String, Bucket> = HashMap::new();
    each_file(root, &mut |n| {
        let g = n.extension().map_or("Other", |e| group_name(defs, &e));
        let b = map.entry(g.to_string()).or_insert_with(|| Bucket { label: g.to_string(), ..Default::default() });
        add(b, n);
    });
    sorted(map)
}

/// Age by last-modified time, relative to `now` (Unix seconds).
pub fn age(root: &Node, now: i64) -> Vec<Bucket> {
    const DAY: i64 = 86_400;
    // Intervals: 1, 7, 30, 182, 365 and 730 days.
    let limits: [(i64, &str); 7] = [
        (DAY, "Less than 1 day"),
        (7 * DAY, "1 to 7 days"),
        (30 * DAY, "1 week to 1 month"),
        (182 * DAY, "1 to 6 months"),
        (365 * DAY, "6 to 12 months"),
        (730 * DAY, "1 to 2 years"),
        (i64::MAX, "More than 2 years"),
    ];
    let mut out: Vec<Bucket> =
        limits.iter().map(|(_, l)| Bucket { label: l.to_string(), ..Default::default() }).collect();
    each_file(root, &mut |n| {
        let a = (now - n.modified).max(0);
        let i = limits.iter().position(|(lim, _)| a < *lim).unwrap_or(limits.len() - 1);
        add(&mut out[i], n);
    });
    out
}

/// Files per owner account, biggest first. Reads each file's security
/// descriptor (in parallel); files whose owner can't be read are "(unknown)".
/// Returns None when `cancel` was set.
pub fn owners(root: &Node, base: &str, cancel: &std::sync::atomic::AtomicBool) -> Option<Vec<Bucket>> {
    use rayon::prelude::*;
    use std::sync::atomic::Ordering::Relaxed;
    let mut files: Vec<(String, &Node)> = Vec::new();
    root.walk(base, &mut |p, n| {
        if !n.is_dir {
            files.push((p.to_string(), n));
        }
    });
    let sids: Vec<Option<Vec<u8>>> = files
        .par_iter()
        .map(|(p, _)| if cancel.load(Relaxed) { None } else { crate::sys::owner_sid(std::path::Path::new(p)) })
        .collect();
    if cancel.load(Relaxed) {
        return None;
    }
    let mut names: HashMap<Vec<u8>, String> = HashMap::new();
    let mut map: HashMap<String, Bucket> = HashMap::new();
    for ((_, n), sid) in files.iter().zip(sids) {
        let label = match sid {
            Some(s) => names.entry(s).or_insert_with_key(|s| crate::sys::account_name(s)).clone(),
            None => "(unknown)".to_string(),
        };
        add(map.entry(label.clone()).or_insert_with(|| Bucket { label, ..Default::default() }), n);
    }
    Some(sorted(map))
}

/// The `n` biggest files under `root`, biggest first. `base` is the root's path.
pub fn top_files(root: &Node, base: &str, n: usize) -> Vec<FileRef> {
    let mut heap: BinaryHeap<Reverse<(u64, String, u64, i64)>> = BinaryHeap::new();
    root.walk(base, &mut |p, node| {
        if node.is_dir || n == 0 {
            return;
        }
        if heap.len() < n {
            heap.push(Reverse((node.size, p.to_string(), node.allocated, node.modified)));
        } else if heap.peek().is_some_and(|Reverse(t)| node.size > t.0) {
            heap.pop();
            heap.push(Reverse((node.size, p.to_string(), node.allocated, node.modified)));
        }
    });
    let mut v: Vec<FileRef> = heap
        .into_iter()
        .map(|Reverse((size, path, allocated, modified))| FileRef { path, size, allocated, modified })
        .collect();
    v.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.path.cmp(&b.path)));
    v
}

/// Folders at exactly `depth` levels below the root, biggest first.
pub fn folders_at_depth(root: &Node, base: &str, depth: usize) -> Vec<FileRef> {
    fn rec(n: &Node, path: &str, d: usize, out: &mut Vec<FileRef>) {
        if d == 0 {
            out.push(FileRef { path: path.to_string(), size: n.size, allocated: n.allocated, modified: n.newest });
            return;
        }
        for c in n.children.iter().filter(|c| c.is_dir) {
            rec(c, &join(path, &c.name), d - 1, out);
        }
    }
    let mut out = Vec::new();
    rec(root, base, depth, &mut out);
    out.sort_by(|a, b| b.size.cmp(&a.size));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owners_resolve_current_user() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("f.txt"), b"abc").unwrap();
        let t = crate::scan(dir.path(), &Default::default(), &Default::default());
        let o = owners(&t, &t.name, &Default::default()).unwrap();
        assert_eq!(o.len(), 1);
        assert_eq!(o[0].files, 1);
        assert!(!o[0].label.starts_with('('), "{}", o[0].label);
    }

    fn f(name: &str, size: u64, modified: i64) -> Node {
        Node { name: name.into(), size, allocated: size, files: 1, modified, ..Default::default() }
    }

    fn tree() -> Node {
        let mut sub = Node { name: "sub".into(), is_dir: true, ..Default::default() };
        sub.children = vec![f("a.mp4", 500, 0), f("b.TXT", 10, 300_000_000)];
        let mut root = Node { name: "C:\\r".into(), is_dir: true, ..Default::default() };
        root.children = vec![sub, f("c.txt", 30, 300_000_000), f("noext", 1, 300_000_000)];
        root.recompute();
        root
    }

    #[test]
    fn ext_and_groups() {
        let t = tree();
        let e = extensions(&t);
        assert_eq!(e[0].label, ".mp4");
        let txt = e.iter().find(|b| b.label == ".txt").unwrap();
        assert_eq!((txt.files, txt.size), (2, 40));
        assert!(e.iter().any(|b| b.label == "(none)"));
        let g = groups(&t, &crate::settings::default_groups());
        assert_eq!(g[0].label, "Video");
        let mine = vec![GroupDef { name: "Text".into(), extensions: vec!["txt".into()] }];
        let g = groups(&t, &mine);
        assert_eq!((g[0].label.as_str(), g[0].size, g[1].label.as_str(), g[1].size), ("Other", 501, "Text", 40));
    }

    #[test]
    fn top_and_age() {
        let t = tree();
        let top = top_files(&t, "C:\\r", 2);
        assert_eq!(top.len(), 2);
        assert_eq!(top[0].path, "C:\\r\\sub\\a.mp4");
        assert_eq!(top[1].size, 30);
        let a = age(&t, 300_000_000 + 3600);
        assert_eq!(a[0].files, 3);
        assert_eq!(a[6].files, 1);
        assert_eq!(folders_at_depth(&t, "C:\\r", 1)[0].path, "C:\\r\\sub");
    }
}
