//! Search filter language, e.g.
//! `size > 100MB and (ext = iso or ext = vhdx) and modified < 1y ago and not attr = system`.
//!
//! Fields: name, path, ext, group, owner, type (file / folder), attr, size,
//! allocated, depth, modified, created, accessed, content.
//! Operators: = != < <= > >=. Text compares with `*` / `?` wildcards,
//! case-insensitive. Dates take `YYYY-MM-DD` or an age such as `30d`, `12h`,
//! `6w`, `3m` (30-day months) or `2y`, optionally followed by `ago`:
//! `modified < 30d ago` means "last changed more than 30 days ago".
//! `content = "text"` reads files and finds text in them (UTF-8 or UTF-16).

use crate::format::{parse_size, wildcard};
use crate::node::{Node, attr};
use crate::settings::GroupDef;
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Field {
    Name,
    Path,
    Ext,
    Group,
    Owner,
    Type,
    Attr,
    Size,
    Allocated,
    Depth,
    Modified,
    Created,
    Accessed,
    Content,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Op {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone)]
enum Expr {
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
    /// Text fields keep the pattern; number and date fields the number.
    Cmp(Field, Op, String, i64),
}

/// A parsed filter, ready to test items.
#[derive(Debug)]
pub struct Filter {
    expr: Expr,
    groups: Vec<GroupDef>,
    /// Owner names by SID, so each account is looked up once.
    owners: Mutex<HashMap<Vec<u8>, String>>,
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Open,
    Close,
    Op(Op),
    Word(String),
    /// Quoted text: never a keyword.
    Text(String),
}

fn lex(s: &str) -> Result<Vec<Tok>, String> {
    let mut out = Vec::new();
    let mut it = s.char_indices().peekable();
    while let Some(&(i, c)) = it.peek() {
        match c {
            c if c.is_whitespace() => {
                it.next();
            }
            '(' | ')' => {
                it.next();
                out.push(if c == '(' { Tok::Open } else { Tok::Close });
            }
            '"' => {
                it.next();
                let mut t = String::new();
                loop {
                    match it.next() {
                        Some((_, '"')) => break,
                        Some((_, ch)) => t.push(ch),
                        None => return Err(format!("missing closing quote for the text at position {}", i + 1)),
                    }
                }
                out.push(Tok::Text(t));
            }
            '=' | '!' | '<' | '>' => {
                it.next();
                let next = it.peek().map(|&(_, n)| n);
                let (op, two) = match (c, next) {
                    ('=', Some('=')) => (Op::Eq, true),
                    ('=', _) => (Op::Eq, false),
                    ('!', Some('=')) => (Op::Ne, true),
                    ('<', Some('>')) => (Op::Ne, true),
                    ('<', Some('=')) => (Op::Le, true),
                    ('<', _) => (Op::Lt, false),
                    ('>', Some('=')) => (Op::Ge, true),
                    ('>', _) => (Op::Gt, false),
                    _ => return Err(format!("unexpected '!' at position {}", i + 1)),
                };
                if two {
                    it.next();
                }
                out.push(Tok::Op(op));
            }
            _ => {
                let mut w = String::new();
                while let Some(&(_, ch)) = it.peek() {
                    if ch.is_whitespace() || "()\"=!<>".contains(ch) {
                        break;
                    }
                    w.push(ch);
                    it.next();
                }
                out.push(Tok::Word(w));
            }
        }
    }
    Ok(out)
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
    now: i64,
}

impl Parser {
    fn peek_word(&self, w: &str) -> bool {
        matches!(self.toks.get(self.pos), Some(Tok::Word(x)) if x.eq_ignore_ascii_case(w))
    }

    fn or(&mut self) -> Result<Expr, String> {
        let mut e = self.and()?;
        while self.peek_word("or") {
            self.pos += 1;
            e = Expr::Or(Box::new(e), Box::new(self.and()?));
        }
        Ok(e)
    }

    fn and(&mut self) -> Result<Expr, String> {
        let mut e = self.not()?;
        loop {
            if self.peek_word("and") {
                self.pos += 1;
            } else if !matches!(self.toks.get(self.pos), Some(Tok::Word(_)) | Some(Tok::Open)) || self.peek_word("or") {
                return Ok(e);
            }
            // two conditions side by side mean "and"
            e = Expr::And(Box::new(e), Box::new(self.not()?));
        }
    }

    fn not(&mut self) -> Result<Expr, String> {
        if self.peek_word("not") {
            self.pos += 1;
            return Ok(Expr::Not(Box::new(self.not()?)));
        }
        self.atom()
    }

    fn atom(&mut self) -> Result<Expr, String> {
        let t = self.toks.get(self.pos).cloned();
        self.pos += 1;
        match t {
            Some(Tok::Open) => {
                let e = self.or()?;
                if self.toks.get(self.pos) != Some(&Tok::Close) {
                    return Err("missing ')'".into());
                }
                self.pos += 1;
                Ok(e)
            }
            Some(Tok::Word(w)) => {
                let field = match w.to_ascii_lowercase().as_str() {
                    "name" => Field::Name,
                    "path" => Field::Path,
                    "ext" | "extension" => Field::Ext,
                    "group" => Field::Group,
                    "owner" => Field::Owner,
                    "type" => Field::Type,
                    "attr" | "attribute" | "attributes" => Field::Attr,
                    "size" => Field::Size,
                    "allocated" => Field::Allocated,
                    "depth" | "level" => Field::Depth,
                    "modified" => Field::Modified,
                    "created" => Field::Created,
                    "accessed" => Field::Accessed,
                    "content" | "contains" => Field::Content,
                    _ => return Err(format!("unknown field '{w}' (try name, ext, size, modified, owner, attr, content …)")),
                };
                let op = match self.toks.get(self.pos) {
                    Some(Tok::Op(op)) => *op,
                    _ => return Err(format!("'{w}' must be followed by =, !=, <, <=, > or >=")),
                };
                self.pos += 1;
                let value = match self.toks.get(self.pos) {
                    Some(Tok::Word(v) | Tok::Text(v)) => v.clone(),
                    _ => return Err(format!("missing value after '{w}'")),
                };
                self.pos += 1;
                if self.peek_word("ago") {
                    self.pos += 1;
                }
                self.cmp(field, op, value)
            }
            Some(t) => Err(format!("unexpected {t:?}")),
            None => Err("the filter ends too early".into()),
        }
    }

    fn cmp(&self, field: Field, op: Op, v: String) -> Result<Expr, String> {
        let text_op = || if matches!(op, Op::Eq | Op::Ne) { Ok(()) } else { Err(format!("{field:?} can only be compared with = or !=")) };
        let num = match field {
            Field::Size | Field::Allocated => parse_size(&v).ok_or_else(|| format!("'{v}' is not a size (e.g. 500KB, 1.5GB)"))? as i64,
            Field::Depth => v.parse().map_err(|_| format!("'{v}' is not a whole number"))?,
            Field::Modified | Field::Created | Field::Accessed => parse_time(&v, self.now)?,
            Field::Attr => {
                text_op()?;
                (match v.to_ascii_lowercase().as_str() {
                    "readonly" | "read-only" | "r" => attr::READONLY,
                    "hidden" | "h" => attr::HIDDEN,
                    "system" | "s" => attr::SYSTEM,
                    "archive" | "a" => 0x20,
                    "compressed" | "c" => attr::COMPRESSED,
                    "encrypted" | "e" => 0x4000,
                    "sparse" => attr::SPARSE,
                    "reparse" | "link" => attr::REPARSE_POINT,
                    "offline" | "o" => attr::OFFLINE,
                    "temporary" | "t" => 0x100,
                    _ => return Err(format!("unknown attribute '{v}'")),
                }) as i64
            }
            Field::Type => {
                text_op()?;
                match v.to_ascii_lowercase().as_str() {
                    "file" => 0,
                    "folder" | "dir" | "directory" => 1,
                    _ => return Err("type is file or folder".into()),
                }
            }
            _ => {
                text_op()?;
                0
            }
        };
        let v = if field == Field::Ext { v.trim_start_matches('.').to_string() } else { v };
        Ok(Expr::Cmp(field, op, v, num))
    }
}

/// A date (local midnight) or an age before `now`, as Unix seconds.
fn parse_time(v: &str, now: i64) -> Result<i64, String> {
    let bad = || format!("'{v}' is not a date (YYYY-MM-DD) or an age (30d, 12h, 6w, 3m, 2y)");
    if let [y, m, d] = v.split('-').collect::<Vec<_>>()[..] {
        let (y, m, d): (i64, i64, i64) = (y.parse().map_err(|_| bad())?, m.parse().map_err(|_| bad())?, d.parse().map_err(|_| bad())?);
        if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
            return Err(bad());
        }
        let utc = days_from_civil(y, m, d) * 86_400;
        return Ok(utc - crate::sys::utc_offset(utc));
    }
    let split = v.find(|c: char| !c.is_ascii_digit()).ok_or_else(bad)?;
    let n: i64 = v[..split].parse().map_err(|_| bad())?;
    let unit = match &v[split..].to_ascii_lowercase()[..] {
        "h" => 3600,
        "d" => 86_400,
        "w" => 7 * 86_400,
        "m" => 30 * 86_400,
        "y" => 365 * 86_400,
        _ => return Err(bad()),
    };
    Ok(now - n * unit)
}

/// Howard Hinnant's days-from-civil.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// What a filter sees of one item.
pub struct Item<'a> {
    pub path: &'a str,
    pub node: &'a Node,
    /// Levels below the searched folder (its children are 1).
    pub depth: usize,
}

impl Filter {
    /// Parses `text`; ages are counted back from `now` (Unix seconds).
    pub fn parse(text: &str, now: i64, groups: &[GroupDef]) -> Result<Filter, String> {
        let mut p = Parser { toks: lex(text)?, pos: 0, now };
        if p.toks.is_empty() {
            return Err("the filter is empty".into());
        }
        let expr = p.or()?;
        if p.pos < p.toks.len() {
            return Err(format!("unexpected {:?} after the end of the filter", p.toks[p.pos]));
        }
        Ok(Filter { expr, groups: groups.to_vec(), owners: Mutex::new(HashMap::new()) })
    }

    pub fn matches(&self, it: &Item) -> bool {
        self.eval(&self.expr, it)
    }

    fn eval(&self, e: &Expr, it: &Item) -> bool {
        match e {
            Expr::And(a, b) => self.eval(a, it) && self.eval(b, it),
            Expr::Or(a, b) => self.eval(a, it) || self.eval(b, it),
            Expr::Not(a) => !self.eval(a, it),
            Expr::Cmp(f, op, text, num) => {
                let n = it.node;
                let ord = |v: i64| match op {
                    Op::Eq => v == *num,
                    Op::Ne => v != *num,
                    Op::Lt => v < *num,
                    Op::Le => v <= *num,
                    Op::Gt => v > *num,
                    Op::Ge => v >= *num,
                };
                let is = |yes: bool| if *op == Op::Ne { !yes } else { yes };
                match f {
                    Field::Name => is(wildcard(text, &n.name)),
                    Field::Path => is(wildcard(text, it.path)),
                    Field::Ext => is(n.extension().is_some_and(|x| wildcard(text, &x)) || (text.is_empty() && !n.is_dir && n.extension().is_none())),
                    Field::Group => is(!n.is_dir && wildcard(text, n.extension().map_or("Other", |x| crate::stats::group_name(&self.groups, &x)))),
                    Field::Owner => is(self.owner(it.path).is_some_and(|o| wildcard(text, &o) || o.rsplit('\\').next().is_some_and(|u| wildcard(text, u)))),
                    Field::Type => is(n.is_dir == (*num == 1)),
                    Field::Attr => is(n.attributes as i64 & num != 0),
                    Field::Size => ord(n.size as i64),
                    Field::Allocated => ord(n.allocated as i64),
                    Field::Depth => ord(it.depth as i64),
                    // a time before 1601 (0) is "unknown": never matches
                    Field::Modified => n.modified > 0 && ord(n.modified),
                    Field::Created => n.created > 0 && ord(n.created),
                    Field::Accessed => n.accessed > 0 && ord(n.accessed),
                    Field::Content => is(!n.is_dir && file_contains(it.path, n.attributes, text)),
                }
            }
        }
    }

    fn owner(&self, path: &str) -> Option<String> {
        let sid = crate::sys::owner_sid(std::path::Path::new(path))?;
        let mut cache = self.owners.lock().ok()?;
        Some(cache.entry(sid).or_insert_with_key(|s| crate::sys::account_name(s)).clone())
    }
}

/// True when the file contains `text` (case-insensitive for ASCII letters),
/// stored as UTF-8 or UTF-16LE. Files that are only placeholders of online
/// storage are not read, so a search never downloads them.
/// shortcut: plain bytes only; text inside compressed formats (docx, pdf) is not found. Use IFilters if that is needed.
fn file_contains(path: &str, attrs: u32, text: &str) -> bool {
    use std::io::Read;
    if text.is_empty() || attrs & (attr::OFFLINE | attr::RECALL_ON_DATA_ACCESS) != 0 {
        return false;
    }
    let lower = text.to_lowercase();
    let n8 = lower.as_bytes().to_ascii_lowercase();
    let n16: Vec<u8> = lower.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    let keep = n16.len().max(n8.len()) - 1;
    let Ok(mut f) = std::fs::File::open(path) else { return false };
    let mut buf = vec![0u8; 1 << 20];
    let mut have = 0;
    loop {
        let Ok(got) = f.read(&mut buf[have..]) else { return false };
        if got == 0 {
            return false;
        }
        let end = have + got;
        buf[have..end].make_ascii_lowercase();
        let win = &buf[..end];
        if win.windows(n8.len()).any(|w| w == n8) || win.windows(n16.len()).any(|w| w == n16) {
            return true;
        }
        // keep the tail so a match across two reads is still found
        let k = keep.min(end);
        buf.copy_within(end - k..end, 0);
        have = k;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item<'a>(path: &'a str, n: &'a Node) -> Item<'a> {
        Item { path, node: n, depth: 2 }
    }

    #[test]
    fn parse_and_match() {
        let now = 1_000 * 86_400;
        let f = Node { name: "Movie.ISO".into(), size: 2 << 30, modified: now - 400 * 86_400, created: now - 86_400, attributes: attr::HIDDEN, ..Default::default() };
        let t = |s: &str| Filter::parse(s, now, &crate::settings::default_groups()).unwrap().matches(&item("D:\\x\\Movie.ISO", &f));
        assert!(t("size > 1GB and ext = iso"));
        assert!(t("size>1G ext=.ISO"));
        assert!(!t("size < 1GB"));
        assert!(t("modified < 1y ago and created > 7d ago"));
        assert!(t("modified < 2000-01-01 or name = \"movie.*\""));
        assert!(t("not (attr = system) and attr = hidden and attr != readonly"));
        assert!(t("group = \"Archives*\" and type = file and depth = 2"));
        assert!(t("path = D:\\x\\* and name != *.txt"));
        assert!(!t("type = folder"));
        assert!(t("size > 1G and (ext = vhdx or ext = iso)"));
        assert!(!t("size > 1G and ext = vhdx or ext = zip"));
        for bad in ["", "size >", "bogus = 1", "size = big", "name < a", "(size > 1", "modified < 3q", "attr = shiny", "ext = \"x"] {
            assert!(Filter::parse(bad, now, &[]).is_err(), "{bad}");
        }
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
    }

    #[test]
    fn content_search() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.txt");
        let mut data = vec![b'x'; (1 << 20) - 3];
        data.extend_from_slice(b"Hello World");
        std::fs::write(&a, &data).unwrap();
        let w = dir.path().join("w.txt");
        std::fs::write(&w, "secret Report".encode_utf16().flat_map(|u| u.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
        let s = |p: &std::path::Path, t| file_contains(&p.to_string_lossy(), 0, t);
        assert!(s(&a, "hello world"), "match across the 1 MB read boundary");
        assert!(!s(&a, "goodbye"));
        assert!(s(&w, "REPORT"));
        assert!(!file_contains(&a.to_string_lossy(), attr::RECALL_ON_DATA_ACCESS, "hello"));
    }
}
