use serde::{Deserialize, Serialize};

/// Windows file attribute bits used by the size rules.
pub mod attr {
    pub const READONLY: u32 = 0x1;
    pub const HIDDEN: u32 = 0x2;
    pub const SYSTEM: u32 = 0x4;
    pub const DIRECTORY: u32 = 0x10;
    pub const SPARSE: u32 = 0x200;
    pub const REPARSE_POINT: u32 = 0x400;
    pub const COMPRESSED: u32 = 0x800;
    pub const OFFLINE: u32 = 0x1000;
    pub const RECALL_ON_DATA_ACCESS: u32 = 0x400000;
}

/// One file or folder. Folder totals (`size`, `allocated`, `files`, `dirs`)
/// include the whole subtree.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Node {
    pub name: String,
    pub is_dir: bool,
    /// Logical size in bytes (EndOfFile), summed for folders.
    pub size: u64,
    /// Space on disk in bytes, summed for folders.
    pub allocated: u64,
    /// Number of files in the subtree (1 for a file).
    pub files: u64,
    /// Number of folders below this one (not counting itself).
    pub dirs: u64,
    /// Unix seconds.
    pub modified: i64,
    pub created: i64,
    pub accessed: i64,
    pub attributes: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub file_id: u64,
    /// Folders that could not be read in this subtree.
    #[serde(default, skip_serializing_if = "is_zero32")]
    pub errors: u32,
    /// Newest `modified` in the subtree (folders), for "last change" columns.
    #[serde(default)]
    pub newest: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Node>,
}

fn is_zero(v: &u64) -> bool {
    *v == 0
}
fn is_zero32(v: &u32) -> bool {
    *v == 0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortKey {
    #[default]
    Size,
    Allocated,
    Files,
    Folders,
    Name,
    Modified,
}

impl Node {
    pub fn extension(&self) -> Option<String> {
        if self.is_dir {
            return None;
        }
        let dot = self.name.rfind('.')?;
        if dot == 0 || dot + 1 == self.name.len() {
            return None;
        }
        Some(self.name[dot + 1..].to_lowercase())
    }

    pub fn is_reparse_point(&self) -> bool {
        self.attributes & attr::REPARSE_POINT != 0
    }

    /// Recompute folder totals from the children (after edits or a merge).
    pub fn recompute(&mut self) {
        if !self.is_dir {
            self.newest = self.modified;
            return;
        }
        let (mut size, mut alloc, mut files, mut dirs, mut errors) = (0, 0, 0, 0, 0);
        let mut newest = self.modified;
        for c in &mut self.children {
            c.recompute();
            size += c.size;
            alloc += c.allocated;
            files += c.files;
            dirs += c.dirs + c.is_dir as u64;
            errors += c.errors;
            newest = newest.max(c.newest);
        }
        self.size = size;
        self.allocated = alloc;
        self.files = files;
        self.dirs = dirs;
        self.errors = self.errors.max(errors);
        self.newest = newest;
    }

    /// Sort children recursively, biggest (or alphabetical / newest) first.
    pub fn sort(&mut self, key: SortKey) {
        self.sort_dir(key, false);
    }

    /// Like `sort`; `reverse` gives smallest (Z to A, oldest) first.
    pub fn sort_dir(&mut self, key: SortKey, reverse: bool) {
        let cmp = |a: &Node, b: &Node| match key {
            SortKey::Size => b.size.cmp(&a.size),
            SortKey::Allocated => b.allocated.cmp(&a.allocated),
            SortKey::Files => b.files.cmp(&a.files),
            SortKey::Folders => b.dirs.cmp(&a.dirs),
            SortKey::Name => crate::format::natural_cmp(&a.name, &b.name),
            SortKey::Modified => b.newest.cmp(&a.newest),
        };
        self.children.sort_by(|a, b| {
            let o = cmp(a, b);
            if reverse { o.reverse() } else { o }.then_with(|| a.name.cmp(&b.name))
        });
        for c in &mut self.children {
            if c.is_dir {
                c.sort_dir(key, reverse);
            }
        }
    }

    /// Calls `f(path, node)` for every node, depth first. `base` is this node's path.
    pub fn walk<'a>(&'a self, base: &str, f: &mut dyn FnMut(&str, &'a Node)) {
        f(base, self);
        for c in &self.children {
            let p = join(base, &c.name);
            c.walk(&p, f);
        }
    }

    /// Removes a descendant by path components and subtracts it from the
    /// totals of every folder above it.
    /// shortcut: `newest` of the folders above is not lowered; a rescan fixes it.
    pub fn remove(&mut self, parts: &[&str]) -> Option<Node> {
        let (first, rest) = parts.split_first()?;
        let i = self.children.iter().position(|c| c.name.eq_ignore_ascii_case(first))?;
        let gone = if rest.is_empty() { self.children.remove(i) } else { self.children[i].remove(rest)? };
        // Every level subtracts the removed node itself; folders count it in `dirs`.
        self.size -= gone.size;
        self.allocated -= gone.allocated;
        self.files -= gone.files;
        self.dirs -= gone.dirs + gone.is_dir as u64;
        Some(gone)
    }

    /// Puts `new` (a fresh scan) in place of a descendant, keeping its name,
    /// and updates the totals of every folder above it.
    pub fn replace(&mut self, parts: &[&str], mut new: Node) -> bool {
        let Some((first, rest)) = parts.split_first() else { return false };
        let Some(i) = self.children.iter().position(|c| c.name.eq_ignore_ascii_case(first)) else { return false };
        let old = &self.children[i];
        let (size, alloc, files, dirs) = (old.size, old.allocated, old.files, old.dirs + old.is_dir as u64);
        if rest.is_empty() {
            new.name = old.name.clone();
            self.children[i] = new;
        } else if !self.children[i].replace(rest, new) {
            return false;
        }
        let c = &self.children[i];
        self.size = self.size + c.size - size;
        self.allocated = self.allocated + c.allocated - alloc;
        self.files = self.files + c.files - files;
        self.dirs = self.dirs + c.dirs + c.is_dir as u64 - dirs;
        self.newest = self.newest.max(c.newest);
        true
    }

    /// Name to show for a root: its path, or for a combined view the paths
    /// of its parts separated by "; " (the form the folder box accepts).
    pub fn display_name(&self) -> String {
        if self.name.is_empty() {
            self.children.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join("; ")
        } else {
            self.name.clone()
        }
    }

    /// Path components of `path` below this root (whose path is `self.name`),
    /// for `find` and `remove`. In a combined view the first component is the
    /// full path of one of the roots.
    pub fn rel_parts<'a>(&self, path: &'a str) -> Option<Vec<&'a str>> {
        let split = |rest: &'a str| rest.split('\\').filter(|s| !s.is_empty());
        if self.name.is_empty() {
            let c = self.children.iter().find(|c| crate::format::is_under(path, &c.name))?;
            let (head, tail) = path.split_at(c.name.len());
            return Some(std::iter::once(head).chain(split(tail)).collect());
        }
        crate::format::is_under(path, &self.name).then(|| split(&path[self.name.len()..]).collect())
    }

    /// Finds a descendant by path components.
    pub fn find(&self, parts: &[&str]) -> Option<&Node> {
        let mut n = self;
        for p in parts {
            n = n.children.iter().find(|c| c.name.eq_ignore_ascii_case(p))?;
        }
        Some(n)
    }
}

/// Joins a path and a child name with exactly one backslash. The combined
/// view's root has an empty name and its children carry full paths.
pub fn join(base: &str, name: &str) -> String {
    if base.is_empty() {
        name.to_string()
    } else if base.ends_with('\\') || base.ends_with('/') {
        format!("{base}{name}")
    } else {
        format!("{base}\\{name}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remove_updates_totals() {
        let file = |n: &str, s| Node { name: n.into(), size: s, allocated: s, files: 1, ..Default::default() };
        let mut root = Node {
            is_dir: true,
            children: vec![
                Node { name: "a".into(), is_dir: true, children: vec![file("x", 10), file("y", 5)], ..Default::default() },
                file("z", 1),
            ],
            ..Default::default()
        };
        root.recompute();
        assert_eq!((root.size, root.files, root.dirs), (16, 3, 1));
        assert_eq!(root.remove(&["A", "x"]).unwrap().size, 10);
        assert_eq!((root.size, root.files, root.children[0].size), (6, 2, 5));
        root.remove(&["a"]).unwrap();
        assert_eq!((root.size, root.allocated, root.files, root.dirs), (1, 1, 1, 0));
        assert!(root.remove(&["nope"]).is_none());
        // a fresh scan replaces "z" and the totals follow
        let mut fresh = Node { name: "C:\\R\\z".into(), is_dir: true, children: vec![file("y", 2), file("w", 1)], ..Default::default() };
        fresh.recompute();
        assert!(root.replace(&["Z"], fresh));
        assert_eq!((root.size, root.files, root.dirs, root.children[0].name.as_str()), (3, 2, 1, "z"));
        assert!(!root.replace(&["nope"], Node::default()));
    }

    #[test]
    fn combined_root_paths() {
        let d = |n: &str, kids| Node { name: n.into(), is_dir: true, children: kids, ..Default::default() };
        let root = d("", vec![d("C:\\", vec![d("Windows", vec![])]), d("D:\\Data", vec![d("x", vec![])])]);
        assert_eq!(root.display_name(), "C:\\; D:\\Data");
        assert_eq!(join("", "C:\\"), "C:\\");
        assert_eq!(root.rel_parts("C:\\Windows").unwrap(), ["C:\\", "Windows"]);
        assert_eq!(root.rel_parts("d:\\data\\x").unwrap(), ["d:\\data", "x"]);
        assert!(root.find(&root.rel_parts("D:\\Data\\x").unwrap()).is_some());
        assert!(root.rel_parts("D:\\Data2").is_none());
        let one = d("C:\\R", vec![]);
        assert_eq!(one.rel_parts("C:\\R\\a\\b").unwrap(), ["a", "b"]);
        assert!(one.rel_parts("C:\\Rx").is_none());
    }
}
