//! Scheduled scans: Windows Task Scheduler tasks in the `\SizeCraft\`
//! folder that run the command line. Tasks are registered from task XML with
//! `schtasks.exe /Create /XML`, started directly (never through `cmd.exe`).
//! Without a stored password, a task runs as the current user while that
//! user is logged on (interactive token).

use std::path::{Path, PathBuf};
use std::process::Command;

pub const FOLDER: &str = "\\SizeCraft\\";

#[derive(Debug, Clone, PartialEq)]
pub enum Trigger {
    /// Date as YYYY-MM-DD.
    Once(String),
    Daily,
    /// Days of the week, 0 = Monday.
    Weekly(Vec<u8>),
    /// Day of the month, 1–31.
    Monthly(u8),
    AtLogon,
    AtStartup,
    /// After the computer has been idle this many minutes.
    OnIdle(u32),
}

#[derive(Debug, Clone)]
pub struct Task {
    pub name: String,
    pub trigger: Trigger,
    /// HH:MM, local time (used by the time-based triggers).
    pub time: String,
    pub program: PathBuf,
    pub args: Vec<String>,
    /// "Run with highest privileges" (needed for MFT scans); registering it needs admin rights.
    pub elevated: bool,
}

/// A registered task, as `list` reports it.
#[derive(Debug, Clone)]
pub struct Info {
    pub name: String,
    pub next_run: String,
    pub status: String,
    pub command: String,
}

pub const WEEKDAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
const MONTHS: [&str; 12] =
    ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

/// Quotes arguments the way the Windows C runtime and Rust parse them.
/// Arguments with `"` are refused: Windows paths cannot contain one.
pub fn command_line(args: &[String]) -> Result<String, String> {
    let mut out = Vec::new();
    for a in args {
        if a.contains('"') {
            return Err(format!("an argument contains a quote: {a}"));
        }
        if !a.is_empty() && !a.contains([' ', '\t']) {
            out.push(a.clone());
        } else {
            // backslashes before the closing quote must be doubled
            let trail = a.len() - a.trim_end_matches('\\').len();
            out.push(format!("\"{a}{}\"", "\\".repeat(trail)));
        }
    }
    Ok(out.join(" "))
}

fn check_name(name: &str) -> Result<(), String> {
    let ok = !name.trim().is_empty()
        && name.len() <= 100
        && name.chars().all(|c| c.is_alphanumeric() || " -_.".contains(c))
        && !name.starts_with('.');
    if ok { Ok(()) } else { Err("use letters, digits, spaces, '-', '_' or '.' for the task name".into()) }
}

fn check_time(t: &str) -> Result<(), String> {
    match t.split_once(':') {
        Some((h, m)) if h.len() <= 2 && m.len() == 2 && h.parse::<u8>().is_ok_and(|h| h < 24) && m.parse::<u8>().is_ok_and(|m| m < 60) => Ok(()),
        _ => Err(format!("'{t}' is not a time (HH:MM)")),
    }
}

fn check_date(d: &str) -> Result<(), String> {
    let p: Vec<&str> = d.split('-').collect();
    let ok = p.len() == 3
        && p[0].len() == 4
        && p[0].parse::<u16>().is_ok()
        && p[1].parse::<u8>().is_ok_and(|m| (1..=12).contains(&m))
        && p[2].parse::<u8>().is_ok_and(|d| (1..=31).contains(&d));
    if ok { Ok(()) } else { Err(format!("'{d}' is not a date (YYYY-MM-DD)")) }
}

impl Task {
    /// Task Scheduler XML. `today` (YYYY-MM-DD) starts the repeating
    /// triggers; `user` is DOMAIN\name of the account it runs as.
    pub fn xml(&self, today: &str, user: &str) -> Result<String, String> {
        check_name(&self.name)?;
        check_time(&self.time)?;
        let (h, m) = self.time.split_once(':').unwrap();
        let at = |date: &str| format!("<StartBoundary>{date}T{h:0>2}:{m}:00</StartBoundary>");
        let trigger = match &self.trigger {
            Trigger::Once(d) => {
                check_date(d)?;
                format!("<TimeTrigger>{}</TimeTrigger>", at(d))
            }
            Trigger::Daily => format!("<CalendarTrigger>{}<ScheduleByDay><DaysInterval>1</DaysInterval></ScheduleByDay></CalendarTrigger>", at(today)),
            Trigger::Weekly(days) => {
                if days.is_empty() || days.iter().any(|d| *d > 6) {
                    return Err("choose at least one day of the week".into());
                }
                let mut ds: Vec<u8> = days.clone();
                ds.sort();
                ds.dedup();
                let names: String = ds.iter().map(|d| format!("<{}/>", WEEKDAYS[*d as usize])).collect();
                format!(
                    "<CalendarTrigger>{}<ScheduleByWeek><WeeksInterval>1</WeeksInterval><DaysOfWeek>{names}</DaysOfWeek></ScheduleByWeek></CalendarTrigger>",
                    at(today)
                )
            }
            Trigger::Monthly(day) => {
                if !(1..=31).contains(day) {
                    return Err("the day of the month must be 1 to 31".into());
                }
                let months: String = MONTHS.iter().map(|m| format!("<{m}/>")).collect();
                format!(
                    "<CalendarTrigger>{}<ScheduleByMonth><DaysOfMonth><Day>{day}</Day></DaysOfMonth><Months>{months}</Months></ScheduleByMonth></CalendarTrigger>",
                    at(today)
                )
            }
            Trigger::AtLogon => format!("<LogonTrigger><UserId>{}</UserId></LogonTrigger>", xml_escape(user)),
            Trigger::AtStartup => "<BootTrigger/>".into(),
            Trigger::OnIdle(_) => "<IdleTrigger/>".into(),
        };
        let idle = match self.trigger {
            Trigger::OnIdle(min) => format!(
                "<RunOnlyIfIdle>true</RunOnlyIfIdle><IdleSettings><Duration>PT{}M</Duration><WaitTimeout>PT1H</WaitTimeout><StopOnIdleEnd>false</StopOnIdleEnd><RestartOnIdle>false</RestartOnIdle></IdleSettings>",
                min.max(1)
            ),
            _ => String::new(),
        };
        let args = command_line(&self.args)?;
        Ok(format!(
            r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>SizeCraft scheduled scan</Description><URI>{folder}{name}</URI></RegistrationInfo>
  <Triggers>{trigger}</Triggers>
  <Principals><Principal id="Author"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>{level}</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <StartWhenAvailable>true</StartWhenAvailable>
    <ExecutionTimeLimit>PT72H</ExecutionTimeLimit>
    {idle}
  </Settings>
  <Actions Context="Author"><Exec><Command>{program}</Command><Arguments>{args}</Arguments></Exec></Actions>
</Task>
"#,
            folder = xml_escape(FOLDER),
            name = xml_escape(&self.name),
            user = xml_escape(user),
            level = if self.elevated { "HighestAvailable" } else { "LeastPrivilege" },
            program = xml_escape(&self.program.to_string_lossy()),
            args = xml_escape(&args),
        ))
    }

    /// Registers the task (replacing one of the same name).
    pub fn create(&self) -> Result<(), String> {
        let today = crate::format::date(now());
        let xml = self.xml(&today[..10], &current_user())?;
        let file = std::env::temp_dir().join(format!("sizecraft-task-{}.xml", std::process::id()));
        // UTF-16LE with a byte-order mark, matching the declaration
        let bytes: Vec<u8> = [0xFF, 0xFE].into_iter().chain(xml.encode_utf16().flat_map(|u| u.to_le_bytes())).collect();
        std::fs::write(&file, bytes).map_err(|e| format!("{}: {e}", file.display()))?;
        let r = schtasks(&["/Create", "/TN", &format!("{FOLDER}{}", self.name), "/XML", &file.to_string_lossy(), "/F"]);
        let _ = std::fs::remove_file(&file);
        r.map(|_| ())
    }
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

pub fn current_user() -> String {
    let user = std::env::var("USERNAME").unwrap_or_default();
    match std::env::var("USERDOMAIN") {
        Ok(d) if !d.is_empty() => format!("{d}\\{user}"),
        _ => user,
    }
}

/// Runs schtasks.exe; Ok(stdout) or Err(its message).
fn schtasks(args: &[&str]) -> Result<String, String> {
    let out = Command::new("schtasks.exe").args(args).output().map_err(|e| format!("schtasks.exe: {e}"))?;
    let text = |b: &[u8]| {
        if b.starts_with(&[0xFF, 0xFE]) {
            String::from_utf16_lossy(&b[2..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>())
        } else {
            String::from_utf8_lossy(b).into_owned()
        }
    };
    if out.status.success() {
        Ok(text(&out.stdout))
    } else {
        let e = text(&out.stderr);
        Err(e.trim().trim_start_matches("ERROR:").trim().to_string())
    }
}

/// Tasks in the SizeCraft folder.
pub fn list() -> Result<Vec<Info>, String> {
    let out = schtasks(&["/Query", "/FO", "CSV", "/NH"])?;
    let mut v = Vec::new();
    for line in out.lines() {
        let cells: Vec<&str> = line.split("\",\"").map(|c| c.trim_matches('"')).collect();
        let Some(name) = cells.first().and_then(|n| n.strip_prefix(FOLDER)) else { continue };
        if name.contains('\\') || v.iter().any(|i: &Info| i.name == name) {
            continue;
        }
        let command = schtasks(&["/Query", "/TN", cells[0], "/XML"]).map(|x| command_of(&x)).unwrap_or_default();
        v.push(Info {
            name: name.to_string(),
            next_run: cells.get(1).unwrap_or(&"").to_string(),
            status: cells.get(2).unwrap_or(&"").to_string(),
            command,
        });
    }
    Ok(v)
}

/// "program arguments" from task XML.
fn command_of(xml: &str) -> String {
    let tag = |t: &str| {
        let a = xml.find(&format!("<{t}>"))? + t.len() + 2;
        let b = xml[a..].find(&format!("</{t}>"))? + a;
        Some(xml[a..b].replace("&quot;", "\"").replace("&apos;", "'").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&"))
    };
    let prog = tag("Command").unwrap_or_default();
    let prog = Path::new(&prog).file_name().map_or(prog.clone(), |f| f.to_string_lossy().into_owned());
    format!("{prog} {}", tag("Arguments").unwrap_or_default()).trim().to_string()
}

pub fn delete(name: &str) -> Result<(), String> {
    check_name(name)?;
    schtasks(&["/Delete", "/TN", &format!("{FOLDER}{name}"), "/F"]).map(|_| ())
}

pub fn run_now(name: &str) -> Result<(), String> {
    check_name(name)?;
    schtasks(&["/Run", "/TN", &format!("{FOLDER}{name}")]).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(trigger: Trigger) -> Task {
        Task {
            name: "Weekly D".into(),
            trigger,
            time: "2:05".into(),
            program: "C:\\Program Files\\SizeCraft\\sizecraft.exe".into(),
            args: vec!["scan".into(), "D:\\My Data\\".into(), "--snapshot".into(), "-o".into(), "D:\\r&d <1>.html".into()],
            elevated: false,
        }
    }

    #[test]
    fn quoting() {
        let a = |v: &[&str]| command_line(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(a(&["scan", "C:\\", "x y", "D:\\a b\\", ""]).unwrap(), "scan C:\\ \"x y\" \"D:\\a b\\\\\" \"\"");
        assert!(a(&["a\"b"]).is_err());
    }

    #[test]
    fn xml_for_triggers() {
        let x = task(Trigger::Weekly(vec![4, 0, 4])).xml("2026-12-19", "PC\\me").unwrap();
        assert!(x.contains("<StartBoundary>2026-12-19T02:05:00</StartBoundary>"), "{x}");
        assert!(x.contains("<DaysOfWeek><Monday/><Friday/></DaysOfWeek>"));
        assert!(x.contains("<Arguments>scan &quot;D:\\My Data\\\\&quot; --snapshot -o &quot;D:\\r&amp;d &lt;1&gt;.html&quot;</Arguments>"), "{x}");
        assert!(x.contains("<URI>\\SizeCraft\\Weekly D</URI>") && x.contains("<RunLevel>LeastPrivilege</RunLevel>"));
        let x = task(Trigger::Monthly(15)).xml("2026-12-19", "PC\\me").unwrap();
        assert!(x.contains("<Day>15</Day>") && x.contains("<December/>"));
        let x = task(Trigger::OnIdle(10)).xml("2026-12-19", "PC\\me").unwrap();
        assert!(x.contains("<IdleTrigger/>") && x.contains("<Duration>PT10M</Duration>"));
        assert!(task(Trigger::AtLogon).xml("2026-12-19", "PC\\me").unwrap().contains("<LogonTrigger><UserId>PC\\me</UserId>"));
        assert!(task(Trigger::Once("2027-01-02".into())).xml("x", "u").unwrap().contains("<TimeTrigger><StartBoundary>2027-01-02T02:05:00"));
        assert!(task(Trigger::Once("2027-13-02".into())).xml("x", "u").is_err());
        assert!(task(Trigger::Weekly(vec![])).xml("x", "u").is_err());
        assert!(task(Trigger::Monthly(0)).xml("x", "u").is_err());
        assert!(Task { time: "25:00".into(), ..task(Trigger::Daily) }.xml("x", "u").is_err());
        assert!(Task { name: "..\\evil".into(), ..task(Trigger::Daily) }.xml("x", "u").is_err());
    }

    #[test]
    #[ignore = "registers and deletes a real task in \\SizeCraft\\"]
    fn register_list_delete() {
        let t = Task {
            name: "sizecraft-selftest".into(),
            trigger: Trigger::Once("2099-01-01".into()),
            time: "03:00".into(),
            program: "C:\\Windows\\System32\\whoami.exe".into(),
            args: vec!["/user".into(), "a b\\".into()],
            elevated: false,
        };
        t.create().unwrap();
        let found = list().unwrap().into_iter().find(|i| i.name == t.name).expect("task listed");
        assert_eq!(found.command, "whoami.exe /user \"a b\\\\\"");
        delete(&t.name).unwrap();
        assert!(list().unwrap().iter().all(|i| i.name != t.name));
    }
}
