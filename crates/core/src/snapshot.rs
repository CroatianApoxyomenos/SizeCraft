//! Snapshots and history: a scan saved as a folder-only tree,
//! compared later to show growth per folder, plus whole saved scans
//! (files included) that can be opened again later.
//! Stored as JSON files; `totals.jsonl` next to a root's snapshots keeps
//! one line of totals per snapshot, for the growth chart.

use crate::node::{Node, join};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub format: u32,
    pub root: String,
    /// Unix seconds.
    pub taken_at: i64,
    pub tree: Node,
}

#[derive(Debug, Clone, Serialize)]
pub struct Change {
    pub path: String,
    pub old_size: u64,
    pub new_size: u64,
    pub old_files: u64,
    pub new_files: u64,
}

impl Change {
    pub fn delta(&self) -> i64 {
        self.new_size as i64 - self.old_size as i64
    }
}

/// Copy of the tree with files removed; folder totals are kept.
pub fn folders_only(n: &Node) -> Node {
    Node {
        children: n.children.iter().filter(|c| c.is_dir).map(folders_only).collect(),
        ..n.clone()
    }
}

/// Totals of one snapshot, for the growth chart.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Totals {
    pub taken_at: i64,
    pub size: u64,
    pub allocated: u64,
    pub files: u64,
    pub dirs: u64,
}

impl Totals {
    pub fn of(n: &Node, taken_at: i64) -> Self {
        Totals { taken_at, size: n.size, allocated: n.allocated, files: n.files, dirs: n.dirs }
    }
}

impl Snapshot {
    /// Folder-only snapshot for the history (format 1).
    pub fn new(tree: &Node, taken_at: i64) -> Self {
        Snapshot { format: 1, root: tree.display_name(), taken_at, tree: folders_only(tree) }
    }

    /// The whole scan, files included (format 2), to open again later.
    /// shortcut: plain JSON, about 150 bytes per file; compress it if huge scans need to be saved often.
    pub fn full(tree: &Node, taken_at: i64) -> Self {
        Snapshot { format: 2, root: tree.display_name(), taken_at, tree: tree.clone() }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec(self)?)?;
        std::fs::rename(tmp, path)
    }

    pub fn load(path: &Path) -> std::io::Result<Self> {
        let data = std::fs::read(path)?;
        serde_json::from_slice(&data).map_err(std::io::Error::other)
    }
}

/// `%LOCALAPPDATA%\SizeCraft\history` (or `./history` when unset).
pub fn history_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("SizeCraft")
        .join("history")
}

/// File name safe key for a root path, e.g. `C__Users_me`.
fn root_key(root: &str) -> String {
    let k: String = root
        .trim_end_matches(['\\', '/'])
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '.' { c } else { '_' })
        .collect();
    if k.is_empty() { "_".into() } else { k }
}

/// Saves into the history folder; returns the file written.
pub fn save_to_history(snap: &Snapshot, dir: &Path) -> std::io::Result<PathBuf> {
    let p = dir.join(root_key(&snap.root)).join(format!("{}.json", snap.taken_at));
    snap.save(&p)?;
    append_totals(&p, Totals::of(&snap.tree, snap.taken_at))?;
    Ok(p)
}

fn append_totals(snapshot_file: &Path, t: Totals) -> std::io::Result<()> {
    use std::io::Write;
    let index = snapshot_file.with_file_name("totals.jsonl");
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(index)?;
    writeln!(f, "{}", serde_json::to_string(&t)?)
}

/// Totals of every snapshot of `root`, oldest first. Snapshots saved before
/// the index existed are read once and added to it.
pub fn history_totals(root: &str, dir: &Path) -> Vec<Totals> {
    let files = list_history(root, dir);
    let index = dir.join(root_key(root)).join("totals.jsonl");
    let mut known: Vec<Totals> = std::fs::read_to_string(&index)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    for f in &files {
        let t: Option<i64> = f.file_stem().and_then(|s| s.to_str()).and_then(|s| s.parse().ok());
        if t.is_some_and(|t| !known.iter().any(|k| k.taken_at == t)) {
            if let Ok(s) = Snapshot::load(f) {
                let tot = Totals::of(&s.tree, s.taken_at);
                let _ = append_totals(f, tot);
                known.push(tot);
            }
        }
    }
    // only snapshots that still exist
    let stamps: Vec<i64> = files.iter().filter_map(|f| f.file_stem()?.to_str()?.parse().ok()).collect();
    known.retain(|k| stamps.contains(&k.taken_at));
    known.sort_by_key(|k| k.taken_at);
    known.dedup_by_key(|k| k.taken_at);
    known
}

/// Snapshot files for `root`, oldest first.
pub fn list_history(root: &str, dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<(i64, PathBuf)> = std::fs::read_dir(dir.join(root_key(root)))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let t: i64 = p.file_stem()?.to_str()?.parse().ok()?;
            (p.extension()? == "json").then_some((t, p))
        })
        .collect();
    v.sort();
    v.into_iter().map(|(_, p)| p).collect()
}

/// Folder-by-folder changes between two trees of the same root, down to
/// `max_depth` levels, biggest absolute change first. Unchanged folders are left out.
pub fn compare(old: &Node, new: &Node, base: &str, max_depth: usize) -> Vec<Change> {
    fn rec(old: Option<&Node>, new: Option<&Node>, path: &str, depth: usize, max: usize, out: &mut Vec<Change>) {
        let (os, of) = old.map_or((0, 0), |n| (n.size, n.files));
        let (ns, nf) = new.map_or((0, 0), |n| (n.size, n.files));
        if os != ns || of != nf {
            out.push(Change { path: path.to_string(), old_size: os, new_size: ns, old_files: of, new_files: nf });
        }
        if depth == max {
            return;
        }
        let mut names: HashMap<String, (Option<&Node>, Option<&Node>)> = HashMap::new();
        for c in old.iter().flat_map(|n| &n.children).filter(|c| c.is_dir) {
            names.entry(c.name.to_lowercase()).or_default().0 = Some(c);
        }
        for c in new.iter().flat_map(|n| &n.children).filter(|c| c.is_dir) {
            names.entry(c.name.to_lowercase()).or_default().1 = Some(c);
        }
        for (o, n) in names.into_values() {
            let name = &n.or(o).unwrap().name;
            rec(o, n, &join(path, name), depth + 1, max, out);
        }
    }
    let mut out = Vec::new();
    rec(Some(old), Some(new), base, 0, max_depth, &mut out);
    out.sort_by(|a, b| b.delta().abs().cmp(&a.delta().abs()).then_with(|| a.path.cmp(&b.path)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str, children: Vec<Node>) -> Node {
        Node { name: name.into(), is_dir: true, children, ..Default::default() }
    }
    fn file(name: &str, size: u64) -> Node {
        Node { name: name.into(), size, files: 1, ..Default::default() }
    }

    #[test]
    fn roundtrip_and_compare() {
        let mut old = dir("C:\\R", vec![dir("a", vec![file("x", 10)]), dir("gone", vec![file("y", 5)])]);
        old.recompute();
        let mut new = dir("C:\\R", vec![dir("A", vec![file("x", 10), file("z", 90)]), dir("new", vec![file("w", 1)])]);
        new.recompute();

        let tmp = tempfile::tempdir().unwrap();
        let snap = Snapshot::new(&old, 1000);
        assert!(snap.tree.children.iter().all(|c| c.is_dir && c.children.is_empty()));
        assert_eq!(snap.tree.size, 15);
        let p = save_to_history(&snap, tmp.path()).unwrap();
        save_to_history(&Snapshot::new(&new, 2000), tmp.path()).unwrap();
        let hist = list_history("C:\\R", tmp.path());
        assert_eq!(hist.len(), 2);
        assert_eq!(hist[0], p);
        let loaded = Snapshot::load(&p).unwrap();
        assert_eq!(loaded.tree.size, 15);

        let tot = history_totals("C:\\R", tmp.path());
        assert_eq!(tot.iter().map(|t| (t.taken_at, t.size)).collect::<Vec<_>>(), vec![(1000, 15), (2000, 101)]);
        // an index line lost: rebuilt from the snapshot file
        std::fs::remove_file(p.with_file_name("totals.jsonl")).unwrap();
        assert_eq!(history_totals("C:\\R", tmp.path()).len(), 2);
        assert_eq!(history_totals("C:\\R", tmp.path()).len(), 2);
        let full = Snapshot::full(&old, 5);
        assert_eq!(full.tree.files, 2);
        assert!(full.tree.children[0].children[0].name == "x");

        let ch = compare(&loaded.tree, &new, "C:\\R", 5);
        // sorted by absolute change: A (+90) before the root (+86)
        assert_eq!(ch[0].path, "C:\\R\\A");
        assert!(ch.iter().any(|c| c.path == "C:\\R" && c.delta() == 101 - 15));
        assert!(ch.iter().any(|c| c.path == "C:\\R\\A" && c.delta() == 90));
        assert!(ch.iter().any(|c| c.path == "C:\\R\\gone" && c.delta() == -5));
        assert!(ch.iter().any(|c| c.path == "C:\\R\\new" && c.new_size == 1));
    }
}
