//! What the tools say is due: each tool with a `today` line in the settings is asked when the window opens.
//! It answers with at most three rows, as JSON: `[{"text": "Return the lamp", "due": "2027-03-08", "open": "#returns"}]`.
//! `due` is a day, a day and time ("2027-03-08T20:00") or null. `open` is empty for the tool itself, a part of its page, or an https address.

use crate::config::Tool;
use serde::Deserialize;
use std::collections::HashMap;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// How long a tool may take to answer. One that takes longer is stopped and left out.
pub const WAIT: Duration = Duration::from_secs(1);
/// What has arrived by now is shown; a slow tool's rows follow.
pub const FIRST: Duration = Duration::from_millis(300);
/// Rows of one tool in the window. Alerts look at more, so that old rows do not hide a new one.
pub const EACH: usize = 3;
pub const ALL: usize = 20;
const SHOWN: usize = 7;
const NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Row {
    pub text: String,
    #[serde(default)]
    pub due: Option<String>,
    #[serde(default)]
    pub open: String,
    /// Position in the settings' tool list.
    #[serde(skip)]
    pub tool: usize,
}

/// A local date and time: year, month, day, hour, minute.
pub type Now = (i64, i64, i64, i64, i64);

/// Days since 1970-01-01.
pub fn day_number(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// Year, month, day, and hour and minute when given.
pub type Due = (i64, i64, i64, Option<(i64, i64)>);

/// "2027-03-08" or "2027-03-08T20:00".
pub fn when(s: &str) -> Option<Due> {
    let shape = |s: &str, like: &str| {
        s.len() == like.len()
            && s.bytes()
                .zip(like.bytes())
                .all(|(a, b)| if b == b'0' { a.is_ascii_digit() } else { a == b })
    };
    let n = |r: std::ops::Range<usize>| s[r].parse::<i64>().ok();
    let timed = shape(s, "0000-00-00T00:00");
    if !timed && !shape(s, "0000-00-00") {
        return None;
    }
    let (y, m, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let time = if timed { Some((n(11..13)?, n(14..16)?)) } else { None };
    let fine = (1..=12).contains(&m) && (1..=31).contains(&d) && time.is_none_or(|(h, min)| h < 24 && min < 60);
    fine.then_some((y, m, d, time))
}

/// The right side of a row, and whether it is due by now.
pub fn label(due: Option<&str>, now: Now) -> (String, bool) {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let Some((y, m, d, time)) = due.and_then(when) else {
        return (String::new(), false);
    };
    let day = day_number(y, m, d);
    let left = day - day_number(now.0, now.1, now.2);
    let clock = time.map(|(h, min)| {
        let half = if h < 12 { "AM" } else { "PM" };
        format!("{}:{min:02} {half}", (h + 11) % 12 + 1)
    });
    let past = left < 0 || (left == 0 && time.is_some_and(|t| t <= (now.3, now.4)));
    let text = match (left, clock) {
        (0, Some(c)) => {
            if past {
                format!("due {c}")
            } else {
                c
            }
        }
        (0, None) => "today".into(),
        (1, Some(c)) => format!("tomorrow {c}"),
        (1, None) => "tomorrow".into(),
        (-1, _) => "yesterday".into(),
        (n, _) if n < 0 => format!("{} days ago", -n),
        (_, _) => format!("{} {} {d}", DAYS[day.rem_euclid(7) as usize], MONTHS[(m - 1) as usize]),
    };
    (text, past || left == 0 && time.is_none())
}

/// A part of the tool's own page, or an https address. Anything else opens the tool.
fn safe_open(s: &str) -> bool {
    let plain = |s: &str| s.len() < 1000 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.~/#?=&%+:@,!$*;".contains(&b));
    plain(s)
        && (s.starts_with('#')
            || (s.starts_with('/') && !s.starts_with("//"))
            || s.strip_prefix("https://")
                .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_alphanumeric())))
}

/// A tool's answer as rows. None: not the agreed shape.
fn read(answer: &[u8], tool: usize, each: usize) -> Option<Vec<Row>> {
    let rows: Vec<Row> = serde_json::from_slice(answer).ok()?;
    let rows = rows.into_iter().map(|mut r| {
        let one_line: String = r.text.chars().map(|c| if c.is_control() { ' ' } else { c }).take(200).collect();
        r.text = one_line.split_whitespace().collect::<Vec<_>>().join(" ");
        r.due = r.due.filter(|d| when(d).is_some());
        if !safe_open(&r.open) {
            r.open.clear();
        }
        r.tool = tool;
        r
    });
    Some(rows.filter(|r| !r.text.is_empty()).take(each).collect())
}

/// Runs one tool's `today` line. None: it failed, took too long or said something else.
fn ask(t: &Tool, n: usize, each: usize, until: Instant) -> Option<Vec<Row>> {
    let mut child = Command::new(t.file(&t.today))
        .args(&t.today[1..])
        .current_dir(t.folder())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(NO_WINDOW)
        .spawn()
        .ok()?;
    let out = child.stdout.take()?;
    let (send, answer) = mpsc::channel();
    std::thread::spawn(move || {
        let mut text = vec![];
        let _ = out.take(64 * 1024).read_to_end(&mut text);
        let _ = send.send(text);
    });
    let text = answer.recv_timeout(until.saturating_duration_since(Instant::now())).ok();
    loop {
        match child.try_wait() {
            Ok(Some(code)) => return text.filter(|_| code.success()).and_then(|t| read(&t, n, each)),
            Ok(None) if text.is_some() && Instant::now() < until => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// Asks every tool at once. `tell` gets what arrived early, if something is still missing then, and everything at the end.
pub fn fetch(tools: &[Tool], each: usize, tell: impl Fn(Vec<Row>)) {
    let began = Instant::now();
    let (send, got) = mpsc::channel();
    for (n, t) in tools.iter().cloned().enumerate().filter(|(_, t)| !t.today.is_empty()) {
        let send = send.clone();
        std::thread::spawn(move || {
            let _ = send.send(ask(&t, n, each, began + WAIT).unwrap_or_default());
        });
    }
    drop(send);
    let mut rows = vec![];
    let mut early = true;
    loop {
        let next = if early {
            got.recv_timeout((began + FIRST).saturating_duration_since(Instant::now()))
        } else {
            got.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected)
        };
        match next {
            Ok(more) => rows.extend(more),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                early = false;
                if !rows.is_empty() {
                    tell(rows.clone());
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    tell(rows);
}

/// The rows to show, soonest first, and how many are left out. What is due by tomorrow and every tool's first row are always
/// among them.
pub fn choose(rows: &[Row], all: bool, now: Now) -> (Vec<&Row>, usize) {
    let mut rows: Vec<&Row> = rows.iter().collect();
    let key = |r: &Row| (r.due.clone().unwrap_or_else(|| "9999".into()), r.tool);
    rows.sort_by_key(|r| key(r));
    if all || rows.len() <= SHOWN {
        return (rows, 0);
    }
    let by_tomorrow = day_number(now.0, now.1, now.2) + 1;
    let mut seen: HashMap<usize, usize> = HashMap::new();
    let mut ranked: Vec<(bool, &Row)> = rows
        .iter()
        .map(|r| {
            let n = seen.entry(r.tool).or_default();
            *n += 1;
            let soon = r
                .due
                .as_deref()
                .and_then(when)
                .is_some_and(|d| day_number(d.0, d.1, d.2) <= by_tomorrow);
            (!soon && *n > 1, *r)
        })
        .collect();
    ranked.sort_by_key(|(later, _)| *later); // stable: what always shows, then the rest, both by date
    let always = ranked.iter().filter(|r| !r.0).count();
    let left = ranked.split_off(SHOWN.max(always).min(ranked.len())).len();
    let mut out: Vec<&Row> = ranked.into_iter().map(|r| r.1).collect();
    out.sort_by_key(|r| key(r));
    (out, left)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    const NOW: Now = (2026, 12, 31, 20, 15);

    fn says(what: &str) -> Tool {
        Tool {
            name: what.into(),
            dir: "C:/Windows".into(),
            today: vec!["cmd".into(), "/c".into(), what.into()],
            ..Tool::default()
        }
    }
    fn row(tool: usize, text: &str, due: Option<&str>) -> Row {
        Row {
            text: text.into(),
            due: due.map(String::from),
            open: String::new(),
            tool,
        }
    }

    #[test]
    fn due_reads_like_a_person_says_it() {
        for (due, want, urgent) in [
            ("2026-12-31T20:00", "due 8:00 PM", true),
            ("2026-12-31T20:16", "8:16 PM", false),
            ("2026-12-31T00:05", "due 12:05 AM", true),
            ("2026-12-31", "today", true),
            ("2027-01-01", "tomorrow", false),
            ("2027-01-01T12:00", "tomorrow 12:00 PM", false),
            ("2027-01-05", "Tue Jan 5", false),
            ("2028-02-29", "Tue Feb 29", false),
            ("2026-12-30", "yesterday", true),
            ("2026-12-28", "3 days ago", true),
        ] {
            assert_eq!(label(Some(due), NOW), (want.to_string(), urgent), "{due}");
        }
        assert_eq!(label(None, NOW), (String::new(), false));
    }

    #[test]
    fn a_tools_answer_is_cut_to_plain_safe_rows() {
        let got = read(
            br##"[{"text":"  Two\nlines ","due":"soon","open":"file:///C:/x.exe"},{"text":""},{"text":"B","open":"#sort"},
                {"text":"C","open":"https://mail.example.com/#inbox/1"},{"text":"D"}]"##,
            4,
            EACH,
        )
        .unwrap();
        let short: Vec<_> = got.iter().map(|r| (r.text.as_str(), r.due.as_deref(), r.open.as_str())).collect();
        assert_eq!(
            short,
            [
                ("Two lines", None, ""),
                ("B", None, "#sort"),
                ("C", None, "https://mail.example.com/#inbox/1")
            ]
        );
        assert!(got.iter().all(|r| r.tool == 4));
        assert!(read(b"No doses.", 0, EACH).is_none());
        for bad in ["//x.com", "http://x.com", "https://", "https://\"x", "javascript:1", "C:\\x"] {
            assert!(!safe_open(bad), "{bad}");
        }
    }

    #[test]
    fn a_broken_or_slow_tool_is_left_out_in_a_second() {
        let d = std::env::temp_dir().join(format!("launch-deck-today-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let good = |t: &str| {
            std::fs::write(d.join(t), format!("[{{\"text\":\"{t}\"}}]")).unwrap();
            let mut tool = says(&format!("type {t}"));
            tool.dir = d.to_string_lossy().into();
            tool
        };
        let mut failed = good("three");
        failed.today[2].push_str("& exit 3");
        let tools = [
            good("one"),
            says("echo oops"),
            failed,
            says("ping -n 30 127.0.0.1 >nul"),
            Tool {
                today: vec!["C:/none/gone.exe".into()],
                ..Tool::default()
            },
            Tool::default(),
            good("two"),
        ];
        let told = Mutex::new(vec![]);
        let began = Instant::now();
        fetch(&tools, EACH, |r| {
            let mut names: Vec<_> = r.into_iter().map(|r| (r.tool, r.text)).collect();
            names.sort();
            told.lock().unwrap().push(names);
        });
        let took = began.elapsed();
        let told = told.into_inner().unwrap();
        let want = vec![(0, "one".to_string()), (6, "two".to_string())];
        assert_eq!(told.last(), Some(&want));
        assert!(told.len() <= 2);
        assert!((WAIT..WAIT * 2).contains(&took), "{took:?}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn every_tool_keeps_its_first_row_and_the_rest_are_counted() {
        let mut rows = vec![];
        for t in 0..5 {
            for d in 1..=3 {
                rows.push(row(
                    t,
                    &format!("{t}{d}"),
                    (t < 4).then(|| format!("2027-01-{:02}", t * 5 + d)).as_deref(),
                ));
            }
        }
        rows.reverse(); // tools answer in any order; each tool's own rows still go by date
        rows.sort_by_key(|r| (r.tool == 2, std::cmp::Reverse(r.tool)));
        let (shown, left) = choose(&rows, false, NOW);
        assert_eq!((shown.len(), left), (7, 8));
        let dates: Vec<_> = shown.iter().map(|r| r.due.clone().unwrap_or("9999".into())).collect();
        assert!(dates.is_sorted());
        assert_eq!(shown.iter().map(|r| r.tool).collect::<std::collections::HashSet<_>>().len(), 5);
        assert_eq!(choose(&rows, true, NOW).0.len(), 15);
        // Three tools with everything due by tomorrow, and two with later rows: nothing of the first three is hidden.
        for r in rows.iter_mut().filter(|r| r.tool < 3) {
            r.due = Some("2027-01-01".into());
        }
        let (shown, left) = choose(&rows, false, NOW);
        assert_eq!((shown.len(), left, shown.iter().filter(|r| r.tool < 3).count()), (11, 4, 9));
        assert_eq!(choose(&rows[..7], false, NOW).1, 0);
    }
}
