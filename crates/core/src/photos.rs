//! Similar photos: pictures that look alike although their files differ
//! (resized or re-saved copies, chat app copies, burst shots). Each picture
//! gets a 64-bit difference hash of its thumbnail; pictures whose hashes
//! differ in only a few bits are grouped.

use crate::node::Node;
use crate::search::{self, Query};
use rayon::prelude::*;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

pub const EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "bmp", "gif", "webp", "heic", "heif", "tif", "tiff"];

#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub cancel: AtomicBool,
}

/// A group of pictures that look alike, biggest file first.
pub type Group = Vec<(String, u64)>;

/// Pictures in the tree of at least `min_size` bytes.
pub fn pictures(root: &Node, base: &str, min_size: u64) -> Vec<(String, u64)> {
    let q = Query { names: EXTENSIONS.iter().map(|e| format!("*.{e}")).collect(), min_size: Some(min_size), ..Default::default() };
    search::run(root, base, &q, 0).into_iter().map(|f| (f.path, f.size)).collect()
}

/// Difference hash: the picture shrunk to 9×8 grey cells; each bit says
/// whether a cell is darker than its right neighbour.
pub fn dhash(w: usize, h: usize, rgba: &[u8]) -> u64 {
    // how much of each pixel row/column falls in each cell (exact areas, so the size of the thumbnail matters little)
    fn shares(len: usize, cells: usize) -> Vec<Vec<(usize, f64)>> {
        (0..cells)
            .map(|c| {
                let (from, to) = (c as f64 * len as f64 / cells as f64, (c + 1) as f64 * len as f64 / cells as f64);
                (from.floor() as usize..(to.ceil() as usize).min(len))
                    .map(|i| (i, (to.min(i as f64 + 1.0) - from.max(i as f64)).max(0.0)))
                    .collect()
            })
            .collect()
    }
    let grey = |x: usize, y: usize| {
        let p = &rgba[(y * w + x) * 4..][..3];
        0.299 * p[0] as f64 + 0.587 * p[1] as f64 + 0.114 * p[2] as f64
    };
    let (xs, ys) = (shares(w, 9), shares(h, 8));
    let cell = |cx: usize, cy: usize| {
        let mut v = 0.0;
        for &(y, wy) in &ys[cy] {
            for &(x, wx) in &xs[cx] {
                v += grey(x, y) * wx * wy;
            }
        }
        v
    };
    let mut bits = 0u64;
    for y in 0..8 {
        let row: Vec<f64> = (0..9).map(|x| cell(x, y)).collect();
        for x in 0..8 {
            bits = bits << 1 | (row[x] < row[x + 1]) as u64;
        }
    }
    bits
}

/// Groups items whose hashes differ in at most `max_distance` bits (and
/// items linked through such neighbours). Biggest savings first.
pub fn group(items: &[(String, u64)], hashes: &[Option<u64>], max_distance: u32) -> Vec<Group> {
    let mut parent: Vec<usize> = (0..items.len()).collect();
    fn root(p: &mut [usize], mut i: usize) -> usize {
        while p[i] != i {
            p[i] = p[p[i]];
            i = p[i];
        }
        i
    }
    let known: Vec<(usize, u64)> = hashes.iter().enumerate().filter_map(|(i, h)| h.map(|h| (i, h))).collect();
    // shortcut: compares every pair (fine for tens of thousands of photos); a BK-tree would scale further
    for (a, &(i, hi)) in known.iter().enumerate() {
        for &(j, hj) in &known[a + 1..] {
            if (hi ^ hj).count_ones() <= max_distance {
                let (ri, rj) = (root(&mut parent, i), root(&mut parent, j));
                parent[ri] = rj;
            }
        }
    }
    let mut by_root: std::collections::HashMap<usize, Group> = std::collections::HashMap::new();
    for &(i, _) in &known {
        let r = root(&mut parent, i);
        by_root.entry(r).or_default().push(items[i].clone());
    }
    let mut groups: Vec<Group> = by_root.into_values().filter(|g| g.len() > 1).collect();
    for g in &mut groups {
        g.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    }
    // what removing all but the biggest copy would free
    let gain = |g: &Group| g[1..].iter().map(|f| f.1).sum::<u64>();
    groups.sort_by(|a, b| gain(b).cmp(&gain(a)));
    groups
}

/// Finds similar pictures among `items` using Windows' thumbnails.
pub fn find(items: &[(String, u64)], max_distance: u32, progress: &Progress) -> Vec<Group> {
    progress.total.store(items.len() as u64, Relaxed);
    let hashes: Vec<Option<u64>> = items
        .par_iter()
        .map(|(p, _)| {
            if progress.cancel.load(Relaxed) {
                return None;
            }
            let h = crate::thumbnail(std::path::Path::new(p), 64, true).map(|(w, h, px)| dhash(w as usize, h as usize, &px));
            progress.done.fetch_add(1, Relaxed);
            // plain pictures (all one colour) all hash alike: leave them out
            h.filter(|h| h.count_ones() > 2 && h.count_ones() < 62)
        })
        .collect();
    group(items, &hashes, max_distance)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A test picture: a diagonal gradient with a bright square at (sx, sy).
    fn picture(w: usize, h: usize, sx: f64, sy: f64) -> Vec<u8> {
        let mut px = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                let (fx, fy) = (x as f64 / w as f64, y as f64 / h as f64);
                let square = (fx - sx).abs() < 1.0 / 9.0 && (fy - sy).abs() < 0.125; // edges mid-cell
                let v = if square { 200.0 + 50.0 * fx } else { 40.0 + 120.0 * (fx * 0.7 + fy * 0.3) };
                px.extend([v as u8, v as u8, v as u8, 255]);
            }
        }
        px
    }

    #[test]
    fn resized_copies_match_and_others_do_not() {
        let a = dhash(64, 48, &picture(64, 48, 3.5 / 9.0, 0.4375));
        let a_small = dhash(32, 24, &picture(32, 24, 3.5 / 9.0, 0.4375));
        let b = dhash(64, 48, &picture(64, 48, 6.5 / 9.0, 0.6875));
        assert!((a ^ a_small).count_ones() <= 4, "{}", (a ^ a_small).count_ones());
        assert!((a ^ b).count_ones() > 10, "{}", (a ^ b).count_ones());
        let items: Vec<(String, u64)> = ["a.jpg", "a_small.jpg", "b.jpg"].iter().zip([300, 100, 200]).map(|(n, s)| (n.to_string(), s)).collect();
        let groups = group(&items, &[Some(a), Some(a_small), Some(b)], 6);
        assert_eq!(groups, vec![vec![("a.jpg".to_string(), 300), ("a_small.jpg".to_string(), 100)]]);
    }

    #[test]
    #[ignore = "reads pictures on this machine"]
    fn real_pictures() {
        // Windows ships each wallpaper in many sizes: those must group together
        let dir = std::path::PathBuf::from(std::env::var("SystemRoot").unwrap()).join("Web");
        let tree = crate::scan(&dir, &crate::ScanOptions::default(), &crate::ScanProgress::default());
        let items = pictures(&tree, &dir.to_string_lossy(), 20_000);
        let p = Progress::default();
        let t = std::time::Instant::now();
        for d in [2, 4] {
            let g = find(&items, d, &Progress::default());
            println!("distance {d}: {:?}", g.iter().map(|g| g.iter().map(|f| f.0.rsplit('\\').next().unwrap()).collect::<Vec<_>>()).collect::<Vec<_>>());
        }
        let groups = find(&items, 6, &p);
        println!("{} pictures, {} groups, {:.1} s", items.len(), groups.len(), t.elapsed().as_secs_f64());
        for g in groups.iter().take(5) {
            println!("{:?}", g.iter().map(|f| f.0.rsplit('\\').next().unwrap()).collect::<Vec<_>>());
        }
    }
}
