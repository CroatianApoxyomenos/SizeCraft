//! Duplicate file search: group by size, hash the first N bytes,
//! then hash in full only the large files whose first N bytes still match.
//! BLAKE3 is used for content hashes, so collisions are not a concern.

use crate::node::Node;
use rayon::prelude::*;
use serde::Serialize;
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

#[derive(Debug, Clone)]
pub struct DupeOptions {
    /// Files smaller than this are ignored (empty files always are).
    pub min_size: u64,
    /// Bytes hashed in the first pass ("small checksum" size).
    pub partial_bytes: u64,
    /// Treat hard links to the same file (same file id) as one file.
    pub ignore_hard_links: bool,
    /// Wildcard on file names; empty = all files.
    pub pattern: String,
}

impl Default for DupeOptions {
    fn default() -> Self {
        Self { min_size: 1, partial_bytes: 64 * 1024, ignore_hard_links: true, pattern: String::new() }
    }
}

#[derive(Debug, Default)]
pub struct DupeProgress {
    pub hashed_files: AtomicU64,
    pub hashed_bytes: AtomicU64,
    pub cancel: AtomicBool,
}

#[derive(Debug, Clone, Serialize)]
pub struct DupeGroup {
    pub size: u64,
    /// Always "BLAKE3"; shown next to the hash.
    pub algorithm: String,
    pub hash: String,
    pub paths: Vec<String>,
}

impl DupeGroup {
    /// Space freed if all but one copy were removed.
    pub fn wasted(&self) -> u64 {
        self.size * (self.paths.len() as u64 - 1)
    }
}

struct Cand {
    path: String,
    size: u64,
    id: u64,
}

fn hash_file(path: &str, limit: u64, progress: &DupeProgress) -> Option<[u8; 32]> {
    let file = std::fs::File::open(Path::new(path)).ok()?;
    let mut hasher = blake3::Hasher::new();
    let mut reader = file.take(if limit == 0 { u64::MAX } else { limit });
    let mut buf = vec![0u8; 1 << 20];
    loop {
        if progress.cancel.load(Relaxed) {
            return None;
        }
        let n = reader.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        progress.hashed_bytes.fetch_add(n as u64, Relaxed);
    }
    progress.hashed_files.fetch_add(1, Relaxed);
    Some(*hasher.finalize().as_bytes())
}

/// Groups of candidates hashed with `limit` bytes; groups of one are dropped.
fn hash_groups(cands: Vec<Cand>, limit: u64, progress: &DupeProgress) -> Vec<(([u8; 32], u64), Vec<Cand>)> {
    let hashed: Vec<(Cand, Option<[u8; 32]>)> = cands
        .into_par_iter()
        .map(|c| {
            let h = hash_file(&c.path, limit, progress);
            (c, h)
        })
        .collect();
    let mut map: HashMap<([u8; 32], u64), Vec<Cand>> = HashMap::new();
    for (c, h) in hashed {
        if let Some(h) = h {
            map.entry((h, c.size)).or_default().push(c);
        }
    }
    map.into_iter().filter(|(_, v)| v.len() > 1).collect()
}

/// Finds duplicate files under `root` (whose path is `base`).
pub fn find(root: &Node, base: &str, opts: &DupeOptions, progress: &DupeProgress) -> Vec<DupeGroup> {
    // Pass 0: candidates that share their size with another file.
    let mut by_size: HashMap<u64, Vec<Cand>> = HashMap::new();
    root.walk(base, &mut |p, n| {
        if n.is_dir || n.size == 0 || n.size < opts.min_size || n.is_reparse_point() {
            return;
        }
        if !opts.pattern.is_empty() && !crate::format::wildcard(&opts.pattern, &n.name) {
            return;
        }
        by_size.entry(n.size).or_default().push(Cand { path: p.to_string(), size: n.size, id: n.file_id });
    });
    let mut cands = Vec::new();
    for (_, mut v) in by_size {
        if opts.ignore_hard_links {
            let mut seen = std::collections::HashSet::new();
            v.retain(|c| c.id == 0 || seen.insert(c.id));
        }
        if v.len() > 1 {
            cands.extend(v);
        }
    }

    // Pass 1: first N bytes. For files of at most N bytes this is the full hash.
    let n = opts.partial_bytes;
    let mut out = Vec::new();
    let mut large = Vec::new();
    for ((h, size), group) in hash_groups(cands, n, progress) {
        if n == 0 || size <= n {
            out.push(DupeGroup { size, algorithm: "BLAKE3".into(), hash: hex(&h), paths: group.into_iter().map(|c| c.path).collect() });
        } else {
            large.extend(group);
        }
    }
    // Pass 2: full hash of large files whose first N bytes matched.
    for ((h, size), group) in hash_groups(large, 0, progress) {
        out.push(DupeGroup { size, algorithm: "BLAKE3".into(), hash: hex(&h), paths: group.into_iter().map(|c| c.path).collect() });
    }
    for g in &mut out {
        g.paths.sort();
    }
    out.sort_by(|a, b| b.wasted().cmp(&a.wasted()).then_with(|| a.paths.cmp(&b.paths)));
    out
}

/// Replaces each of `others` by a hard link to `keep`, after checking that
/// both still hash to `hash` (files may have changed since the search).
/// Each replacement is a link to a temporary name, then an atomic rename over
/// the copy, so a failure leaves the copy in place. Returns one result per path.
pub fn replace_with_links(keep: &str, others: &[String], hash: &str) -> Vec<(String, std::io::Result<()>)> {
    let progress = DupeProgress::default();
    let check = |p: &str| -> std::io::Result<()> {
        match hash_file(p, 0, &progress) {
            Some(h) if hex(&h) == hash => Ok(()),
            Some(_) => Err(std::io::Error::other(format!("{p} changed since the search"))),
            None => Err(std::io::Error::other(format!("{p} could not be read"))),
        }
    };
    if let Err(e) = check(keep) {
        return others.iter().map(|o| (o.clone(), Err(std::io::Error::new(e.kind(), e.to_string())))).collect();
    }
    others
        .iter()
        .map(|o| {
            let r = check(o).and_then(|()| {
                let tmp = format!("{o}.sizecraft-link");
                std::fs::hard_link(keep, &tmp)?;
                std::fs::rename(&tmp, o).inspect_err(|_| {
                    let _ = std::fs::remove_file(&tmp);
                })
            });
            (o.clone(), r)
        })
        .collect()
}

fn hex(h: &[u8; 32]) -> String {
    h.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ScanOptions, ScanProgress, scan};

    #[test]
    fn finds_duplicates_and_splits_on_tail() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        let big_a: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let mut big_b = big_a.clone();
        *big_b.last_mut().unwrap() ^= 1; // same first 64 KiB, different tail
        std::fs::write(p.join("a.bin"), &big_a).unwrap();
        std::fs::write(p.join("a_copy.bin"), &big_a).unwrap();
        std::fs::write(p.join("b.bin"), &big_b).unwrap();
        std::fs::create_dir(p.join("d")).unwrap();
        std::fs::write(p.join("d").join("s1.txt"), b"hello").unwrap();
        std::fs::write(p.join("s2.txt"), b"hello").unwrap();
        std::fs::write(p.join("s3.txt"), b"world").unwrap();
        std::fs::write(p.join("empty1"), b"").unwrap();
        std::fs::write(p.join("empty2"), b"").unwrap();

        let tree = scan(p, &ScanOptions::default(), &ScanProgress::default());
        let groups = find(&tree, &tree.name, &DupeOptions::default(), &DupeProgress::default());
        assert_eq!(groups.len(), 2, "{groups:?}");
        assert_eq!(groups[0].size, 200_000);
        assert!(groups[0].paths[0].ends_with("a.bin") && groups[0].paths[1].ends_with("a_copy.bin"));
        assert_eq!(groups[1].paths.len(), 2);
        assert!(groups[1].paths.iter().all(|x| x.ends_with(".txt") && !x.ends_with("s3.txt")));

        // replace a.bin's copy with a hard link; a changed file is refused
        let g = &groups[0];
        let r = replace_with_links(&g.paths[0], &g.paths[1..], &g.hash);
        assert!(r.iter().all(|(_, r)| r.is_ok()), "{r:?}");
        let t2 = scan(p, &ScanOptions::default(), &ScanProgress::default());
        assert_eq!(t2.find(&["a.bin"]).unwrap().file_id, t2.find(&["a_copy.bin"]).unwrap().file_id);
        std::fs::write(p.join("s2.txt"), b"HELLO").unwrap();
        let h = &groups[1];
        let r = replace_with_links(&h.paths[0], &h.paths[1..], &h.hash);
        assert!(r.iter().all(|(_, r)| r.is_err()));
        assert_eq!(std::fs::read(p.join("s2.txt")).unwrap(), b"HELLO");
        assert!(std::fs::read_dir(p).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().ends_with(".sizecraft-link")));
    }
}
