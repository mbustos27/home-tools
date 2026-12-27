//! `doctor`: is the suite itself able to do its job? Each check says ok, warn, fail or unknown, and "could not check" is never ok. The judging is pure; what is checked (a folder, a task, a file)
//! is read by the caller and handed in as plain values.
use serde::Serialize;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum CheckState {
    Ok,
    Warn,
    Unknown,
    Fail,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Check {
    pub name: &'static str,
    pub state: CheckState,
    pub detail: String,
}

fn check(name: &'static str, state: CheckState, detail: impl Into<String>) -> Check {
    Check { name, state, detail: detail.into() }
}

pub fn state_folder(probe: Result<(), String>, path: &str) -> Check {
    match probe {
        Ok(()) => check("State folder writable", CheckState::Ok, path),
        Err(e) => check("State folder writable", CheckState::Fail, format!("{path}: {e}")),
    }
}

pub fn config(loaded: Result<(), String>) -> Check {
    match loaded {
        Ok(()) => check("config.json", CheckState::Ok, "readable, or not written yet (defaults apply)"),
        Err(e) => check("config.json", CheckState::Fail, e),
    }
}

pub fn acks(loaded: Result<usize, String>) -> Check {
    match loaded {
        Ok(n) => check("acks.json", CheckState::Ok, format!("{n} acknowledgement(s) in force")),
        Err(e) => check("acks.json", CheckState::Fail, e),
    }
}

/// How old the drive inventory is. `None` means the age could not be told (the inventory was not read, or its file has no date).
pub fn inventory_age(age_hours: Option<f64>, limit_days: f64) -> Check {
    match age_hours {
        None => check("Inventory age", CheckState::Unknown, "the inventory was not read, or its age could not be told"),
        Some(h) if h <= limit_days * 24.0 => check("Inventory age", CheckState::Ok, format!("{} old (limit {limit_days:.0} d)", crate::messages::age(h))),
        Some(h) => check("Inventory age", CheckState::Warn, format!("{} old (limit {limit_days:.0} d)", crate::messages::age(h))),
    }
}

/// How long the event log took. `result` is the milliseconds, or why the log could not be queried.
pub fn event_query(result: Result<u128, String>) -> Check {
    match result {
        Err(e) => check("Event log query", CheckState::Fail, e),
        Ok(ms) if ms >= 5_000 => check("Event log query", CheckState::Warn, format!("answered in {ms} ms (slow: over 5000 ms)")),
        Ok(ms) => check("Event log query", CheckState::Ok, format!("answered in {ms} ms")),
    }
}

pub fn smartctl(found: Option<String>) -> Check {
    match found {
        Some(p) => check("smartctl", CheckState::Ok, p),
        None => check("smartctl", CheckState::Warn, "not found on PATH or in the usual folder: SMART cannot be read until it is installed"),
    }
}

/// What the scheduler said about the task.
#[derive(Debug, Clone, PartialEq)]
pub enum TaskView {
    NotFound,
    Found {
        enabled: bool,
        last_result: Option<i64>,
        last_run: String,
        next_run: String,
    },
    /// The scheduler could not be asked, or its answer could not be read.
    Failed(String),
}

/// 0x41303 (267011) is "the task has not yet run" and 0x41301 (267009) "is currently running".
const NOT_YET_RUN: i64 = 267_011;
const RUNNING: i64 = 267_009;

pub fn task(view: &TaskView, name: &str) -> Check {
    const NAME: &str = "Scheduled task";
    match view {
        TaskView::Failed(why) => check(NAME, CheckState::Unknown, format!("could not ask the scheduler: {why}")),
        TaskView::NotFound => check(NAME, CheckState::Warn, format!("`{name}` is not scheduled: `jbod schedule` prints the commands to create it")),
        TaskView::Found { enabled: false, .. } => check(NAME, CheckState::Warn, format!("`{name}` exists but is disabled")),
        TaskView::Found { last_result, last_run, next_run, .. } => {
            let times = format!("last run {last_run}, next run {next_run}");
            match last_result {
                Some(0) => check(NAME, CheckState::Ok, format!("`{name}`: last result 0; {times}")),
                Some(r) if *r == NOT_YET_RUN => check(NAME, CheckState::Warn, format!("`{name}` has not run yet; {times}")),
                Some(r) if *r == RUNNING => check(NAME, CheckState::Ok, format!("`{name}` is running now; {times}")),
                Some(r) => check(NAME, CheckState::Fail, format!("`{name}`: last result {r} (0x{r:x}); {times}")),
                None => check(NAME, CheckState::Unknown, format!("`{name}` exists but its last result could not be read; {times}")),
            }
        }
    }
}

/// Read the answer of `schtasks /query /tn NAME /fo LIST /v`. The field names are the ones an English Windows prints; another language gives an answer with none of them, which is
/// reported as "could not read the answer", never as "no task".
pub fn parse_task_answer(text: &str) -> TaskView {
    let field = |label: &str| -> Option<String> {
        text.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            (k.trim().eq_ignore_ascii_case(label)).then(|| v.trim().to_string())
        })
    };
    let Some(status) = field("Status") else {
        return TaskView::Failed("the scheduler's answer has no Status field (a Windows in another language prints other labels)".to_string());
    };
    let enabled = !status.eq_ignore_ascii_case("Disabled") && !field("Scheduled Task State").is_some_and(|s| s.eq_ignore_ascii_case("Disabled"));
    TaskView::Found {
        enabled,
        last_result: field("Last Result").and_then(|v| v.parse::<i64>().ok()),
        last_run: field("Last Run Time").unwrap_or_else(|| "unknown".to_string()),
        next_run: field("Next Run Time").unwrap_or_else(|| "unknown".to_string()),
    }
}

/// From a file holding the answers for several tasks (a test fixture), the block that is about `name`. A file with no `TaskName` line at all is returned whole, so a foreign answer
/// still reads as a failure to understand it, not as "not scheduled".
pub fn pick_task_block(text: &str, name: &str) -> Option<String> {
    let mut blocks: Vec<Vec<&str>> = Vec::new();
    for line in text.lines() {
        if line.trim_start().to_ascii_lowercase().starts_with("taskname:") {
            blocks.push(Vec::new());
        }
        if let Some(b) = blocks.last_mut() {
            b.push(line);
        }
    }
    if blocks.is_empty() {
        return Some(text.to_string());
    }
    blocks.into_iter().find(|b| b[0].split_once(':').is_some_and(|(_, v)| v.trim().trim_start_matches('\\').eq_ignore_ascii_case(name))).map(|b| b.join("\n"))
}

/// The proof of life. `interval_hours` is how often the schedule is meant to run.
pub fn heartbeat(last: Option<&crate::types::LastCheck>, interval_hours: f64) -> Check {
    const NAME: &str = "Last scheduled check";
    let Some(c) = last else {
        return check(NAME, CheckState::Warn, "none yet: jbod watch has not run");
    };
    let late = 2.0 * interval_hours + 1.0;
    let age = c.age_hours;
    let full = match c.last_ok_age_hours {
        Some(h) => format!("every input last read {} ago", crate::messages::age(h)),
        None => "no run has read every input yet".to_string(),
    };
    match age {
        None => check(NAME, CheckState::Unknown, format!("the time of the last check could not be told; {full}")),
        Some(h) if h <= late => {
            let detail = format!("ran {} ago; {full}", crate::messages::age(h));
            if c.last_ok_age_hours.is_none_or(|ok| ok > 24.0) {
                check(NAME, CheckState::Warn, format!("{detail} (no run has read every input in the last 24 h)"))
            } else {
                check(NAME, CheckState::Ok, detail)
            }
        }
        Some(h) if h <= 72.0 => check(
            NAME,
            CheckState::Warn,
            format!(
                "ran {} ago, later than the {late:.0} h a {interval_hours:.0}-hourly schedule allows (the PC may have been off); {full}",
                crate::messages::age(h)
            ),
        ),
        Some(h) => check(NAME, CheckState::Fail, format!("ran {} ago: the schedule is not running; {full}", crate::messages::age(h))),
    }
}

/// The drop ledger: kept, and how recently it was brought up to date (the schedule is every 4 hours).
pub fn drop_ledger(status: &crate::drops::LedgerStatus, now: i64) -> Check {
    use crate::drops::{LedgerStatus, STALE_CAPTURE_HOURS};
    const NAME: &str = "Drop ledger";
    match status {
        LedgerStatus::Missing => check(
            NAME,
            CheckState::Warn,
            "no ledger yet: no drop has ever been kept, and Windows' own log is circular. `jbod watch` (scheduled) or `jbod drops` starts it",
        ),
        LedgerStatus::Unreadable(why) => check(NAME, CheckState::Fail, why.clone()),
        LedgerStatus::Present(s) if s.last_capture_epoch <= 0 => {
            check(NAME, CheckState::Unknown, "the ledger is there but the time of its last capture could not be told")
        }
        LedgerStatus::Present(s) => {
            let age = crate::clock::round1((now - s.last_capture_epoch) as f64 / 3600.0);
            let since = if s.covered_from_at.is_empty() { "an unknown time".to_string() } else { s.covered_from_at.replace('T', " ") };
            let detail = format!("last updated {} ago; it covers the Windows log from {since}", crate::messages::age(age));
            if age <= STALE_CAPTURE_HOURS {
                check(NAME, CheckState::Ok, detail)
            } else if age <= 72.0 {
                check(NAME, CheckState::Warn, format!("{detail} (limit {STALE_CAPTURE_HOURS:.0} h for a 4-hourly schedule)"))
            } else {
                check(NAME, CheckState::Fail, format!("{detail}: the schedule is not keeping it"))
            }
        }
    }
}

const BACKSLASH: char = '\\';

/// Which program is running. `release_exists` is whether `target\release\jbod.exe` is there (None when that could not be told).
pub fn build(running: &str, release_exists: Option<bool>) -> Check {
    const NAME: &str = "Program build";
    let low = running.replace(BACKSLASH, "/").to_ascii_lowercase();
    if low.contains("/target/debug/") {
        return match release_exists {
            Some(true) => check(NAME, CheckState::Warn, format!("this is a debug build ({running}); a release build exists next to it")),
            Some(false) => check(
                NAME,
                CheckState::Warn,
                format!("this is a debug build ({running}) and there is no release build: `cargo build --release -p jbod` makes one"),
            ),
            None => check(NAME, CheckState::Unknown, format!("this is a debug build ({running}); whether a release build exists could not be told")),
        };
    }
    check(NAME, CheckState::Ok, running.to_string())
}

pub fn history_lines(info: &crate::types::SourceInfo) -> Check {
    const NAME: &str = "history.jsonl";
    if !info.ok {
        return check(NAME, CheckState::Fail, info.detail.clone());
    }
    if info.warnings.is_empty() { check(NAME, CheckState::Ok, info.detail.clone()) } else { check(NAME, CheckState::Warn, info.warnings.join("; ")) }
}

/// The exit code a set of checks earns: a failure is 1, a check that could not be made is 4, otherwise 0 (a warning is printed and does not fail the run).
pub fn worst(checks: &[Check]) -> CheckState {
    checks.iter().map(|c| c.state).fold(CheckState::Ok, |a, b| match (a, b) {
        (CheckState::Fail, _) | (_, CheckState::Fail) => CheckState::Fail,
        (CheckState::Unknown, _) | (_, CheckState::Unknown) => CheckState::Unknown,
        (CheckState::Warn, _) | (_, CheckState::Warn) => CheckState::Warn,
        _ => CheckState::Ok,
    })
}
