//! Squarified treemap layout (Bruls, Huizing, van Wijk), shared by the app
//! and the SVG export.

use crate::node::Node;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub struct Tile {
    pub rect: Rect,
    /// Child indices from the drawn folder down to this tile.
    pub idx: Vec<u32>,
    pub depth: usize,
}

/// Colours for file groups and chart slices, in settings order; folders use their own shade.
pub const PALETTE: [(u8, u8, u8); 12] = [
    (200, 80, 80),
    (200, 140, 60),
    (90, 170, 90),
    (80, 130, 200),
    (150, 100, 190),
    (190, 170, 70),
    (70, 170, 170),
    (150, 150, 150),
    (210, 110, 160),
    (180, 90, 150),
    (110, 150, 110),
    (120, 120, 140),
];

/// Colour of a tile: folders by depth, files by the index of their file group.
pub fn color(n: &Node, depth: usize, groups: &[crate::settings::GroupDef]) -> (u8, u8, u8) {
    if n.is_dir {
        let v = 70u8.saturating_add(18 * depth.min(10) as u8);
        return (v / 2, v, v.saturating_add(40));
    }
    let i = n.extension().and_then(|e| groups.iter().position(|g| g.extensions.iter().any(|x| x.eq_ignore_ascii_case(&e))));
    i.map_or(PALETTE[PALETTE.len() - 1], |i| PALETTE[i % (PALETTE.len() - 1)])
}

/// Lays out `values` (sorted descending, all > 0) in `r`; returns one rect per value.
pub fn squarify(values: &[f64], r: Rect) -> Vec<Rect> {
    let mut out = Vec::with_capacity(values.len());
    let total: f64 = values.iter().sum();
    if total <= 0.0 || r.w <= 0.0 || r.h <= 0.0 {
        return values.iter().map(|_| Rect { x: r.x, y: r.y, w: 0.0, h: 0.0 }).collect();
    }
    let scale = (r.w as f64 * r.h as f64) / total;
    let areas: Vec<f64> = values.iter().map(|v| v * scale).collect();
    let mut rect = r;
    let mut i = 0;
    while i < areas.len() {
        let short = rect.w.min(rect.h) as f64;
        // grow the row while the worst aspect ratio improves
        let mut j = i + 1;
        let mut best = worst(&areas[i..j], short);
        while j < areas.len() {
            let w = worst(&areas[i..j + 1], short);
            if w > best {
                break;
            }
            best = w;
            j += 1;
        }
        let row = &areas[i..j];
        let sum: f64 = row.iter().sum();
        let horizontal = rect.w >= rect.h; // row is a column on the left
        let thick = (sum / short) as f32;
        let mut offset = 0.0f32;
        for a in row {
            let len = (a / sum * short) as f32;
            out.push(if horizontal {
                Rect { x: rect.x, y: rect.y + offset, w: thick, h: len }
            } else {
                Rect { x: rect.x + offset, y: rect.y, w: len, h: thick }
            });
            offset += len;
        }
        rect = if horizontal {
            Rect { x: rect.x + thick, w: rect.w - thick, ..rect }
        } else {
            Rect { y: rect.y + thick, h: rect.h - thick, ..rect }
        };
        i = j;
    }
    out
}

fn worst(row: &[f64], short: f64) -> f64 {
    let sum: f64 = row.iter().sum();
    let (mn, mx) = row.iter().fold((f64::MAX, 0.0f64), |(a, b), &v| (a.min(v), b.max(v)));
    let s2 = short * short;
    let sum2 = sum * sum;
    (s2 * mx / sum2).max(sum2 / (s2 * mn))
}

/// Tiles for `node` down to `levels` levels, by `value`. Folders big enough
/// get a 16-pixel title strip above their children.
pub fn layout(node: &Node, r: Rect, levels: usize, value: &dyn Fn(&Node) -> u64) -> Vec<Tile> {
    fn rec(n: &Node, r: Rect, idx: &mut Vec<u32>, depth: usize, levels: usize, value: &dyn Fn(&Node) -> u64, out: &mut Vec<Tile>) {
        let mut kids: Vec<(u32, f64)> = n
            .children
            .iter()
            .enumerate()
            .filter_map(|(i, c)| {
                let v = value(c);
                (v > 0).then_some((i as u32, v as f64))
            })
            .collect();
        kids.sort_by(|a, b| b.1.total_cmp(&a.1));
        let rects = squarify(&kids.iter().map(|k| k.1).collect::<Vec<_>>(), r);
        for ((i, _), rect) in kids.into_iter().zip(rects) {
            if rect.w < 1.0 || rect.h < 1.0 {
                continue;
            }
            idx.push(i);
            out.push(Tile { rect, idx: idx.clone(), depth });
            let c = &n.children[i as usize];
            if c.is_dir && depth + 1 < levels && rect.w > 12.0 && rect.h > 24.0 {
                let inner = Rect { x: rect.x + 2.0, y: rect.y + 16.0, w: rect.w - 4.0, h: rect.h - 18.0 };
                rec(c, inner, idx, depth + 1, levels, value, out);
            }
            idx.pop();
        }
    }
    let mut out = Vec::new();
    rec(node, r, &mut Vec::new(), 0, levels, value, &mut out);
    out
}

pub fn resolve<'a>(root: &'a Node, idx: &[u32]) -> &'a Node {
    idx.iter().fold(root, |n, &i| &n.children[i as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn squarify_fills_area() {
        let r = Rect { x: 0.0, y: 0.0, w: 600.0, h: 400.0 };
        let v = [6.0, 6.0, 4.0, 3.0, 2.0, 2.0, 1.0];
        let rs = squarify(&v, r);
        let area: f32 = rs.iter().map(|x| x.w * x.h).sum();
        assert!((area - 240_000.0).abs() < 1.0, "{area}");
        for (x, val) in rs.iter().zip(v) {
            assert!(x.x >= -0.01 && x.y >= -0.01 && x.x + x.w <= 600.01 && x.y + x.h <= 400.01);
            assert!((x.w * x.h / 240_000.0 - (val / 24.0) as f32).abs() < 0.001);
        }
    }
}
