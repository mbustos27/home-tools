//! Alerts on a phone for what the tools say is due. Another program sends them (`alert_with` in the settings); it gets the tool's
//! name and the words from the settings, never the row itself. Each row is told once.

use crate::config::{self, Config, Tool};
use crate::today::{self, Now, Row};
use crate::win;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

const EVERY: Duration = Duration::from_secs(5 * 60);
/// The computer may have been asleep when something was due. After this many minutes it is no news.
const LATE: i64 = 120;
const NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Told {
    /// Each row that was told, as a number, and the day it was due.
    rows: BTreeMap<String, i64>,
    /// When the last alert went out.
    last: String,
    /// Why the last one did not.
    trouble: String,
}

#[derive(Debug, PartialEq)]
struct Alert {
    title: String,
    words: String,
    rows: Vec<(String, i64)>,
}

fn file(dir: &Path) -> PathBuf {
    dir.join("alerts.json")
}

fn load(dir: &Path) -> Told {
    let text = std::fs::read_to_string(file(dir)).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

fn save(dir: &Path, t: &Told) -> Result<(), String> {
    let new = dir.join("alerts.new");
    std::fs::write(&new, serde_json::to_string(t).unwrap_or_default())
        .and_then(|()| std::fs::rename(&new, file(dir)))
        .map_err(|e| format!("alerts.json could not be written: {e}"))
}

/// A row as a number (FNV-1a), so the file does not hold what it said.
fn id(tool: &str, r: &Row) -> String {
    let all = format!("{tool}\n{}\n{}", r.due.as_deref().unwrap_or(""), r.text);
    let n = all
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    format!("{n:016x}")
}

/// What to tell now: one alert for each tool, for its rows that are due and were not told.
fn due(cfg: &Config, rows: &[Row], told: &Told, now: Now) -> Vec<Alert> {
    let today = today::day_number(now.0, now.1, now.2);
    let minute = today * 1440 + now.3 * 60 + now.4;
    let mut out: Vec<Alert> = vec![];
    let mut rows: Vec<&Row> = rows.iter().collect();
    rows.sort_by_key(|r| (r.tool, r.due.clone()));
    for r in rows {
        let Some(t) = cfg.tool.get(r.tool).filter(|t| !t.alert.trim().is_empty()) else {
            continue;
        };
        let Some((y, m, d, time)) = r.due.as_deref().and_then(today::when) else {
            continue;
        };
        let day = today::day_number(y, m, d);
        let (is_due, when) = match time {
            Some((h, min)) => {
                let clock = format!("{}:{min:02} {}", (h + 11) % 12 + 1, if h < 12 { "AM" } else { "PM" });
                ((0..=LATE).contains(&(minute - (day * 1440 + h * 60 + min))), clock)
            }
            None => {
                let awake = (i64::from(cfg.alert_from)..i64::from(cfg.alert_until)).contains(&now.3);
                let when = ["yesterday", "today", "tomorrow"].get((day - today + 1) as usize);
                (awake && when.is_some(), when.unwrap_or(&"").to_string())
            }
        };
        let id = id(&t.name, r);
        if !is_due || told.rows.contains_key(&id) {
            continue;
        }
        match out.last_mut().filter(|a| a.title == t.name) {
            Some(a) => a.rows.push((id, day)),
            None => out.push(Alert {
                title: t.name.clone(),
                words: format!("{} · {when}", t.alert.trim()),
                rows: vec![(id, day)],
            }),
        }
    }
    out
}

fn ask(cfg: &Config) -> Vec<Row> {
    // Only the tools with words are asked, and they keep their places in the list.
    let asked: Vec<Tool> = cfg
        .tool
        .iter()
        .map(|t| if t.alert.trim().is_empty() { Tool::default() } else { t.clone() })
        .collect();
    let rows = std::cell::RefCell::new(vec![]);
    today::fetch(&asked, today::ALL, |r| *rows.borrow_mut() = r);
    rows.into_inner()
}

/// Runs the sender. An error is its own last line.
fn send(with: &[String], title: &str, words: &str) -> Result<(), String> {
    let first = with.first().ok_or("alert_with is empty in the settings.")?;
    let program = if first.contains(['/', '\\']) {
        config::expand(first)
    } else {
        PathBuf::from(first)
    };
    let out = Command::new(&program)
        .args(&with[1..])
        .args([title, words])
        .stdin(Stdio::null())
        .creation_flags(NO_WINDOW)
        .output()
        .map_err(|e| format!("{} did not start: {e}", program.display()))?;
    if out.status.success() {
        return Ok(());
    }
    let said = [out.stderr, out.stdout].map(|t| String::from_utf8_lossy(&t).trim().to_string());
    let last = said.iter().filter_map(|t| t.lines().last()).next();
    Err(last.unwrap_or("the program that sends it gave no reason.").trim().to_string())
}

fn tell(told: &mut Told, alerts: Vec<Alert>, now: Now, send: impl Fn(&Alert) -> Result<(), String>) {
    let today = today::day_number(now.0, now.1, now.2);
    told.rows.retain(|_, day| today - *day < 30);
    for a in alerts {
        match send(&a) {
            Ok(()) => {
                told.rows.extend(a.rows);
                told.last = format!("{:04}-{:02}-{:02}T{:02}:{:02}", now.0, now.1, now.2, now.3, now.4);
                told.trouble.clear();
            }
            Err(e) => told.trouble = e,
        }
    }
}

fn check(dir: &Path) {
    let (cfg, wrong) = config::load(dir);
    if wrong.is_some() || cfg.alert_with.is_empty() {
        return;
    }
    let (mut told, now) = (load(dir), win::local_now());
    let alerts = due(&cfg, &ask(&cfg), &told, now);
    if alerts.is_empty() {
        return;
    }
    // If it could not be noted, the same alert would come every 5 minutes.
    if let Err(e) = save(dir, &told) {
        eprintln!("{e}");
        return;
    }
    tell(&mut told, alerts, now, |a| send(&cfg.alert_with, &a.title, &a.words));
    let _ = save(dir, &told);
}

/// Looks every 5 minutes for as long as the launcher runs. The settings are read each time.
pub fn watch(dir: PathBuf) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(60)); // the other programs start at sign-in too
        loop {
            check(&dir);
            std::thread::sleep(EVERY);
        }
    });
}

/// Why the last alert did not go out.
pub fn trouble(dir: &Path) -> Option<String> {
    Some(load(dir).trouble).filter(|t| !t.is_empty())
}

pub fn test(cfg: &Config) -> Result<String, String> {
    send(&cfg.alert_with, "Launch Deck", "A test alert").map(|()| "Sent.".into())
}

pub fn show(dir: &Path, cfg: &Config) -> String {
    if cfg.alert_with.is_empty() {
        return "Phone alerts are off: alert_with is empty in the settings.".into();
    }
    let (told, now) = (load(dir), win::local_now());
    let mut out: Vec<String> = cfg
        .tool
        .iter()
        .filter(|t| !t.alert.trim().is_empty())
        .map(|t| format!("{:<20} {}", t.name, t.alert.trim()))
        .collect();
    if out.is_empty() {
        return "No tool has an alert line in the settings.".into();
    }
    let next = due(cfg, &ask(cfg), &told, now);
    out.push(match next.len() {
        0 => "Nothing to send now.".into(),
        _ => next
            .iter()
            .map(|a| format!("To send now: {}: {}", a.title, a.words))
            .collect::<Vec<_>>()
            .join("\n"),
    });
    if !told.last.is_empty() {
        let (day, urgent) = (today::label(Some(&told.last), now).0, "due ");
        out.push(format!("Last sent: {}.", day.trim_start_matches(urgent)));
    }
    if !told.trouble.is_empty() {
        out.push(format!("Not sent: {}", told.trouble));
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(tool: usize, text: &str, due: Option<&str>) -> Row {
        Row {
            text: text.into(),
            due: due.map(String::from),
            open: String::new(),
            tool,
        }
    }

    fn cfg() -> Config {
        let tool = |name: &str, alert: &str| Tool {
            name: name.into(),
            alert: alert.into(),
            ..Tool::default()
        };
        Config {
            tool: vec![tool("Doses", "A dose is due"), tool("Quiet", ""), tool("Shop", "A return is due")],
            ..Config::default()
        }
    }

    const NIGHT: Now = (2026, 12, 31, 22, 0);

    #[test]
    fn each_row_is_told_once_in_the_words_of_the_settings() {
        let c = cfg();
        let rows = [
            row(0, "Secretol 5 mg", Some("2026-12-31T22:00")),
            row(0, "Hidden 10 mg", Some("2026-12-31T21:30")),
            row(1, "Rent $900", Some("2026-12-31T22:00")),
            row(2, "Return lamp to Corner Store", Some("2027-01-01")),
        ];
        let mut told = Told::default();
        let sent = std::cell::RefCell::new(vec![]);
        let mut go = |now: Now, works: bool| {
            let a = due(&c, &rows, &told, now);
            tell(&mut told, a, now, |a| {
                sent.borrow_mut().push(format!("{}: {}", a.title, a.words));
                if works { Ok(()) } else { Err("no connection".into()) }
            });
            (std::mem::take(&mut *sent.borrow_mut()), told.trouble.clone())
        };
        let dose = "Doses: A dose is due · 9:30 PM".to_string();
        assert_eq!(go(NIGHT, false), (vec![dose.clone()], "no connection".into()));
        assert_eq!(
            go(NIGHT, true),
            (vec![dose], String::new()),
            "tried again; the return waits for the morning"
        );
        assert_eq!(go(NIGHT, true).0, [""; 0]);
        let morning = (2027, 1, 1, 8, 0);
        assert_eq!(go(morning, true).0, ["Shop: A return is due · today"]);
        assert_eq!(go(morning, true).0, [""; 0]);
        let kept = serde_json::to_string(&told).unwrap();
        for word in ["Secretol", "lamp", "Corner"] {
            assert!(!kept.contains(word));
        }
        tell(&mut told, vec![], (2027, 2, 15, 8, 0), |_| Ok(()));
        assert!(told.rows.is_empty(), "old ones are forgotten");
    }

    #[test]
    fn only_what_is_due_now_is_told() {
        let c = cfg();
        let says = |due_at: Option<&str>, now: Now| !due(&c, &[row(2, "x", due_at)], &Told::default(), now).is_empty();
        let noon = (2026, 12, 31, 12, 0);
        for (at, now, want) in [
            (Some("2026-12-31T12:00"), noon, true),
            (Some("2026-12-31T12:01"), noon, false),
            (Some("2026-12-31T10:00"), noon, true),
            (Some("2026-12-31T09:59"), noon, false),
            (Some("2026-12-31T23:30"), (2027, 1, 1, 0, 30), true),
            (Some("2027-01-01"), noon, true),
            (Some("2027-01-02"), noon, false),
            (Some("2026-12-30"), noon, true),
            (Some("2026-12-29"), noon, false),
            (Some("2026-12-31"), (2026, 12, 31, 7, 59), false),
            (Some("2026-12-31"), (2026, 12, 31, 8, 0), true),
            (Some("2026-12-31"), (2026, 12, 31, 21, 0), false),
            (None, noon, false),
        ] {
            assert_eq!(says(at, now), want, "{at:?} at {now:?}");
        }
    }

    #[test]
    fn the_sender_gets_the_name_and_the_words_and_its_reason_is_kept() {
        let d = std::env::temp_dir().join(format!("launch-deck-alert-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let ok = d.join("ok.cmd");
        std::fs::write(&ok, "@echo %~1/%~2> \"%~dp0got.txt\"\r\n").unwrap();
        let bad = d.join("bad.cmd");
        std::fs::write(&bad, "@echo first 1>&2\r\n@echo The phone is not ready. 1>&2\r\n@exit 1\r\n").unwrap();
        let with = |p: &Path| vec![p.to_string_lossy().to_string()];
        send(&with(&ok), "Shop Hub", "A return is due").unwrap();
        assert_eq!(
            std::fs::read_to_string(d.join("got.txt")).unwrap().trim(),
            "Shop Hub/A return is due"
        );
        assert_eq!(send(&with(&bad), "a", "b"), Err("The phone is not ready.".into()));
        assert!(send(&with(&d.join("none.exe")), "a", "b").unwrap_err().contains("did not start"));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
