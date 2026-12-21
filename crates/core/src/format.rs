//! Formatting helpers and wildcard matching.

/// Human-readable size with binary units: "1.5 GB" means 1.5 × 2^30 bytes.
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["Bytes", "KB", "MB", "GB", "TB", "PB"];
    if bytes < 1024 {
        return format!("{bytes} Bytes");
    }
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    format!("{v:.1} {}", UNITS[i])
}

/// Parses "10", "10K", "10 MB", "1.5G" (binary units) into bytes.
pub fn parse_size(s: &str) -> Option<u64> {
    let s = s.trim().to_ascii_uppercase();
    let split = s.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(s.len());
    let (num, unit) = s.split_at(split);
    let num: f64 = num.parse().ok()?;
    let mul = match unit.trim().trim_end_matches('B').trim_end_matches('I') {
        "" => 1u64,
        "K" => 1 << 10,
        "M" => 1 << 20,
        "G" => 1 << 30,
        "T" => 1 << 40,
        _ => return None,
    };
    Some((num * mul as f64) as u64)
}

/// Unix seconds as "YYYY-MM-DD HH:MM" in local time.
pub fn date(secs: i64) -> String {
    if secs <= 0 {
        return String::new();
    }
    date_utc(secs + crate::sys::utc_offset(secs))
}

/// Unix seconds as "YYYY-MM-DD HH:MM" in UTC.
pub fn date_utc(secs: i64) -> String {
    if secs <= 0 {
        return String::new();
    }
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}", rem / 3600, rem % 3600 / 60)
}

/// Howard Hinnant's days-to-civil algorithm.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// True when `p` is `dir` or inside it (case-insensitive).
pub fn is_under(p: &str, dir: &str) -> bool {
    !dir.is_empty()
        && p.len() >= dir.len()
        && p.is_char_boundary(dir.len())
        && p[..dir.len()].eq_ignore_ascii_case(dir)
        && (p.len() == dir.len() || p.as_bytes()[dir.len()] == b'\\' || dir.ends_with('\\'))
}

/// Case-insensitive `*` / `?` match of a whole name.
pub fn wildcard(pattern: &str, name: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let n: Vec<char> = name.to_lowercase().chars().collect();
    let (mut pi, mut ni) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ni;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ni = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Compares names the way people read them: case ignored and numbers by
/// value, so "file2" comes before "file10".
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let run = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut s = String::new();
                    while let Some(c) = it.next_if(char::is_ascii_digit) {
                        s.push(c);
                    }
                    s
                };
                let (m, n) = (run(&mut x), run(&mut y));
                let (mt, nt) = (m.trim_start_matches('0'), n.trim_start_matches('0'));
                let o = mt.len().cmp(&nt.len()).then_with(|| mt.cmp(nt)).then_with(|| m.len().cmp(&n.len()));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(c), Some(d)) => {
                let o = c.to_lowercase().cmp(d.to_lowercase());
                if o != Ordering::Equal {
                    return o;
                }
                x.next();
                y.next();
            }
        }
    }
}

/// Compares paths by the folder they are in, then by name: everything
/// directly in a folder comes before what is in its subfolders, so
/// C:\\p1\\file, C:\\p1\\p2\\file, C:\\p1\\p2\\p3\\file. Folders compare
/// folder by folder, so "Program Files" stays apart from "Program Files (x86)".
pub fn path_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let parts = |p: &str| p.split(['\\', '/']).filter(|s| !s.is_empty()).map(String::from).collect::<Vec<_>>();
    let (a, b) = (parts(a), parts(b));
    let split = |v: &[String]| match v.split_last() {
        Some((name, dir)) => (dir.to_vec(), name.clone()),
        None => (Vec::new(), String::new()),
    };
    let ((da, na), (db, nb)) = (split(&a), split(&b));
    for (x, y) in da.iter().zip(&db) {
        let o = natural_cmp(x, y);
        if o != std::cmp::Ordering::Equal {
            return o;
        }
    }
    da.len().cmp(&db.len()).then_with(|| natural_cmp(&na, &nb))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(size(0), "0 Bytes");
        assert_eq!(size(1536), "1.5 KB");
        assert_eq!(size(3 << 30), "3.0 GB");
        assert_eq!(parse_size("10K"), Some(10240));
        assert_eq!(parse_size("1.5 GB"), Some(1_610_612_736));
        assert_eq!(parse_size("2MiB"), Some(2 << 20));
        assert_eq!(parse_size("x"), None);
    }

    #[test]
    fn dates() {
        assert_eq!(date(0), "");
        assert_eq!(date_utc(1_766_102_400), "2025-12-19 00:00");
        assert_eq!(date_utc(951_782_400), "2000-02-29 00:00");
        assert_eq!(date(1_766_102_400), date_utc(1_766_102_400 + crate::sys::utc_offset(1_766_102_400)));
    }

    #[test]
    fn wildcards() {
        assert!(wildcard("*.TXT", "notes.txt"));
        assert!(wildcard("a?c*", "abcdef"));
        assert!(!wildcard("*.txt", "notes.txt.bak"));
        assert!(wildcard("*", ""));
        assert!(wildcard("*a*b", "xxaxxb"));
        assert!(!wildcard("a", "ab"));
    }

    #[test]
    fn natural_and_path_order() {
        use std::cmp::Ordering::*;
        assert_eq!(natural_cmp("file2", "File10"), Less);
        assert_eq!(natural_cmp("a", "B"), Less);
        assert_eq!(natural_cmp("x01", "x1"), Greater);
        let mut v = vec!["C:\\p1\\p2\\p3\\file.ext", "C:\\p1\\zz.ext", "C:\\p1\\file.ext", "C:\\p1\\p2\\file.ext", "C:\\p1\\p2\\a.ext"];
        v.sort_by(|a, b| path_cmp(a, b));
        assert_eq!(v, ["C:\\p1\\file.ext", "C:\\p1\\zz.ext", "C:\\p1\\p2\\a.ext", "C:\\p1\\p2\\file.ext", "C:\\p1\\p2\\p3\\file.ext"]);
        let mut v = vec!["C:\\Program Files (x86)\\b", "C:\\Program Files\\z\\y", "C:\\Program Files\\a"];
        v.sort_by(|a, b| path_cmp(a, b));
        assert_eq!(v, ["C:\\Program Files\\a", "C:\\Program Files\\z\\y", "C:\\Program Files (x86)\\b"]);
    }
}
