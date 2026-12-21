//! Parallel directory scan: one listing call per folder,
//! sub-folders scanned on the rayon pool, folder totals summed bottom-up.

use crate::format::wildcard;
use crate::node::{Node, SortKey, attr};
use crate::sys;
use rayon::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

#[derive(Debug, Clone, Default)]
pub struct ScanOptions {
    /// Descend into junctions and directory symlinks. Off by default, so
    /// nothing is counted twice.
    pub follow_reparse_points: bool,
    /// Wildcard patterns (`*`, `?`) matched against file and folder names,
    /// case-insensitive, or against full paths when the pattern contains a
    /// backslash. Matching entries are left out.
    pub exclude: Vec<String>,
    /// Do not fall back to `GetCompressedFileSizeW` for entries the listing
    /// reports with zero allocation. Faster on cloud-synced folders.
    pub skip_allocation_fixup: bool,
    /// Add alternate data streams to allocated size and split it across hard
    /// links. Opens every file: slower.
    pub track_hard_links_and_ads: bool,
    /// Read the NTFS master file table instead of listing each folder. Needs
    /// administrator rights and a local NTFS volume; otherwise the normal scan
    /// runs and `ScanProgress::notice` says why. Ignored with `follow_reparse_points`.
    pub use_mft: bool,
}

#[derive(Debug, Default)]
pub struct ScanProgress {
    pub files: AtomicU64,
    pub dirs: AtomicU64,
    pub bytes: AtomicU64,
    pub errors: AtomicU64,
    pub cancel: AtomicBool,
    pub current: Mutex<String>,
    /// Set when the scan had to change method (e.g. MFT scan not possible).
    pub notice: Mutex<String>,
}

impl ScanProgress {
    pub fn cancel(&self) {
        self.cancel.store(true, Relaxed);
    }
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Relaxed)
    }
}

struct Ctx<'a> {
    opts: &'a ScanOptions,
    progress: &'a ScanProgress,
    cluster: u64,
}

/// Scans `root` and returns its tree, children sorted by size.
/// The root node's name is the root path as given (made absolute).
pub fn scan(root: &Path, opts: &ScanOptions, progress: &ScanProgress) -> Node {
    let root = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
    if opts.use_mft && !opts.follow_reparse_points {
        match crate::mft::scan_volume(&root, opts, progress) {
            Ok(mut t) => {
                let paths: Vec<&String> = opts.exclude.iter().filter(|p| p.contains('\\')).collect();
                if !paths.is_empty() {
                    let base = t.name.clone();
                    prune_paths(&mut t, &base, &paths);
                    t.recompute();
                    t.sort(SortKey::Size);
                }
                return t;
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => return Node { name: root.to_string_lossy().into_owned(), is_dir: true, ..Default::default() },
            Err(e) => {
                if let Ok(mut n) = progress.notice.lock() {
                    *n = format!("MFT scan not possible ({e}); used the normal scan");
                }
                progress.bytes.store(0, Relaxed);
            }
        }
    }
    let ctx = Ctx { opts, progress, cluster: sys::cluster_size(&root) };
    let mut node = scan_dir(&root, &ctx);
    node.name = root.to_string_lossy().into_owned();
    node.is_dir = true;
    if let Ok(md) = std::fs::metadata(&root) {
        node.modified = unix(md.modified());
        node.created = unix(md.created());
        node.accessed = unix(md.accessed());
        node.newest = node.newest.max(node.modified);
    }
    node.attributes |= attr::DIRECTORY;
    node.sort(SortKey::Size);
    node
}

fn unix(t: std::io::Result<std::time::SystemTime>) -> i64 {
    t.ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs() as i64)
}

/// Allocated size of one file:
/// 1. a listing value below 1 for a non-empty, online, not sparse-reparse file
///    is replaced by `GetCompressedFileSizeW`;
/// 2. a value above 0 but below one cluster counts as 0 (MFT-resident data).
pub fn allocated_size(size: u64, listed: i64, attrs: u32, cluster: u64, path: impl FnOnce() -> PathBuf, fixup: bool) -> u64 {
    let mut a = listed;
    let sparse_reparse = attrs & (attr::SPARSE | attr::REPARSE_POINT) == (attr::SPARSE | attr::REPARSE_POINT);
    if fixup && a < 1 && size != 0 && attrs & attr::OFFLINE == 0 && !sparse_reparse {
        if let Some(c) = sys::compressed_size(&path()) {
            a = c as i64;
        }
    }
    if a > 0 && (a as u64) < cluster {
        a = 0;
    }
    a.max(0) as u64
}

/// A file with n hard links counts 1/n of its allocation in each place.
fn split_links(allocated: u64, links: u32) -> u64 {
    if links > 1 { allocated / links as u64 } else { allocated }
}

fn excluded(opts: &ScanOptions, name: &str, path: impl Fn() -> PathBuf) -> bool {
    opts.exclude.iter().any(|p| if p.contains('\\') { wildcard(p, &path().to_string_lossy()) } else { wildcard(p, name) })
}

/// Removes items whose full path matches a path pattern (after an MFT scan,
/// which only applies name patterns).
fn prune_paths(n: &mut Node, base: &str, patterns: &[&String]) {
    n.children.retain(|c| !patterns.iter().any(|p| wildcard(p, &crate::node::join(base, &c.name))));
    for c in n.children.iter_mut().filter(|c| c.is_dir) {
        prune_paths(c, &crate::node::join(base, &c.name), patterns);
    }
}

/// Splits the folder box's "C:\\; D:\\Data" form into paths.
pub fn split_roots(s: &str) -> Vec<PathBuf> {
    s.split(';').map(str::trim).filter(|s| !s.is_empty()).map(PathBuf::from).collect()
}

/// Scans several roots into one combined view: a root with an empty name
/// whose children are the scanned roots, named by their full paths.
/// With one root this is `scan`.
pub fn scan_many(roots: &[PathBuf], opts: &ScanOptions, progress: &ScanProgress) -> Node {
    if let [one] = roots {
        return scan(one, opts, progress);
    }
    let mut v = Node { is_dir: true, attributes: attr::DIRECTORY, ..Default::default() };
    for r in roots {
        let c = scan(r, opts, progress);
        v.size += c.size;
        v.allocated += c.allocated;
        v.files += c.files;
        v.dirs += c.dirs + 1;
        v.errors += c.errors;
        v.newest = v.newest.max(c.newest);
        v.children.push(c);
    }
    v.children.sort_by(|a, b| b.size.cmp(&a.size));
    v
}

fn scan_dir(path: &Path, ctx: &Ctx) -> Node {
    let mut node = Node { is_dir: true, attributes: attr::DIRECTORY, ..Default::default() };
    if ctx.progress.cancelled() {
        return node;
    }
    let entries = match sys::read_dir(path) {
        Ok(e) => e,
        Err(_) => {
            node.errors = 1;
            ctx.progress.errors.fetch_add(1, Relaxed);
            return node;
        }
    };
    let n = ctx.progress.dirs.fetch_add(1, Relaxed);
    if n % 64 == 0 {
        if let Ok(mut c) = ctx.progress.current.try_lock() {
            *c = path.to_string_lossy().into_owned();
        }
    }

    let mut subdirs = Vec::new();
    for e in entries {
        if excluded(ctx.opts, &e.name, || path.join(&e.name)) {
            continue;
        }
        if e.is_dir {
            let follow = e.attrs & attr::REPARSE_POINT == 0 || ctx.opts.follow_reparse_points;
            subdirs.push((e, follow));
            continue;
        }
        let mut allocated = allocated_size(
            e.size,
            e.alloc,
            e.attrs,
            ctx.cluster,
            || path.join(&e.name),
            !ctx.opts.skip_allocation_fixup,
        );
        if ctx.opts.track_hard_links_and_ads {
            if let Some((extra, links)) = sys::streams_and_links(&path.join(&e.name), e.alloc, ctx.cluster) {
                allocated = split_links(allocated + extra, links);
            }
        }
        ctx.progress.files.fetch_add(1, Relaxed);
        ctx.progress.bytes.fetch_add(e.size, Relaxed);
        node.children.push(Node {
            name: e.name,
            is_dir: false,
            size: e.size,
            allocated,
            files: 1,
            dirs: 0,
            modified: e.modified,
            created: e.created,
            accessed: e.accessed,
            attributes: e.attrs,
            file_id: e.file_id,
            errors: 0,
            newest: e.modified,
            children: Vec::new(),
        });
    }

    let dirs: Vec<Node> = subdirs
        .into_par_iter()
        .map(|(e, follow)| {
            let mut child = if follow {
                scan_dir(&path.join(&e.name), ctx)
            } else {
                Node { is_dir: true, ..Default::default() }
            };
            child.name = e.name;
            child.attributes = e.attrs;
            child.modified = e.modified;
            child.created = e.created;
            child.accessed = e.accessed;
            child.file_id = e.file_id;
            child.newest = child.newest.max(e.modified);
            child
        })
        .collect();
    node.children.extend(dirs);

    for c in &node.children {
        node.size += c.size;
        node.allocated += c.allocated;
        node.files += c.files;
        node.dirs += c.dirs + c.is_dir as u64;
        node.errors += c.errors;
        node.newest = node.newest.max(c.newest);
    }
    node
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn totals_exclude_and_allocation() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        std::fs::create_dir_all(p.join("a").join("b")).unwrap();
        std::fs::write(p.join("a").join("b").join("big.bin"), vec![7u8; 300_000]).unwrap();
        std::fs::write(p.join("a").join("small.txt"), b"hi").unwrap();
        std::fs::write(p.join("skip.log"), vec![1u8; 5000]).unwrap();

        let progress = ScanProgress::default();
        let opts = ScanOptions { exclude: vec!["*.LOG".into()], ..Default::default() };
        let t = scan(p, &opts, &progress);
        assert_eq!(t.size, 300_002);
        assert_eq!((t.files, t.dirs), (2, 2));
        assert_eq!(progress.files.load(Relaxed), 2);
        assert_eq!(t.children[0].name, "a");
        let big = t.find(&["a", "b", "big.bin"]).unwrap();
        // non-resident file: allocation is whole clusters and covers the data
        assert!(big.allocated >= 300_000 && big.allocated % 512 == 0, "{}", big.allocated);
        assert!(t.modified > 0 && big.modified > 0);
        assert!(big.file_id != 0);

        // a pattern with a backslash matches full paths
        let opts = ScanOptions { exclude: vec![format!("{}\\a\\b", p.display())], ..Default::default() };
        let t = scan(p, &opts, &ScanProgress::default());
        assert_eq!((t.size, t.files), (5002, 2));

        // two roots: one combined view, children named by full path
        let roots = split_roots(&format!("{} ; {}", p.join("a").display(), p.join("a").join("b").display()));
        let c = scan_many(&roots, &ScanOptions::default(), &ScanProgress::default());
        assert_eq!((c.name.as_str(), c.children.len(), c.size, c.dirs), ("", 2, 600_002, 3));
        assert!(c.find(&c.rel_parts(&p.join("a").join("small.txt").to_string_lossy()).unwrap()).is_some());
    }

    #[test]
    fn allocation_rules() {
        // below one cluster counts as 0 (resident data)
        assert_eq!(allocated_size(100, 100, 0, 4096, || unreachable!(), true), 0);
        assert_eq!(allocated_size(5000, 8192, 0, 4096, || unreachable!(), true), 8192);
        // offline files are never re-queried
        assert_eq!(allocated_size(5000, 0, attr::OFFLINE, 4096, || unreachable!(), true), 0);
        assert_eq!(allocated_size(5000, 0, 0, 4096, || unreachable!(), false), 0);
    }

    #[cfg(windows)]
    #[test]
    fn hard_links_and_streams() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        std::fs::write(p.join("data.bin"), vec![1u8; 64 * 1024]).unwrap();
        std::fs::hard_link(p.join("data.bin"), p.join("link.bin")).unwrap();
        std::fs::write(p.join("ads.txt"), b"x").unwrap();
        std::fs::write(p.join("ads.txt:extra"), vec![2u8; 100_000]).unwrap();

        let plain = scan(p, &ScanOptions::default(), &ScanProgress::default());
        let opts = ScanOptions { track_hard_links_and_ads: true, ..Default::default() };
        let t = scan(p, &opts, &ScanProgress::default());
        let (a0, a1) = (plain.find(&["data.bin"]).unwrap().allocated, t.find(&["data.bin"]).unwrap().allocated);
        assert_eq!(a1, a0 / 2, "two links share the allocation");
        assert_eq!(t.find(&["link.bin"]).unwrap().allocated, a0 / 2);
        let ads = t.find(&["ads.txt"]).unwrap().allocated;
        assert!(ads >= 100_000, "stream allocation is counted: {ads}");
        assert_eq!(plain.find(&["ads.txt"]).unwrap().allocated, 0);
    }

    #[test]
    fn missing_root_counts_error() {
        let progress = ScanProgress::default();
        let t = scan(Path::new("Z:\\definitely\\missing\\sizecraft"), &ScanOptions::default(), &progress);
        assert_eq!(t.errors, 1);
        assert_eq!(t.size, 0);
    }
}
