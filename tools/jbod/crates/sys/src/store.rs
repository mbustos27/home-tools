//! The suite's own state in `~\.jbod-suite` (or `$JBOD_HOME`): config.json, history.jsonl, watch-state.json. Shared with the Python suite while both exist, so reading is lenient
//! (a BOM is stripped, unknown keys survive, a damaged history line is skipped) and writing is careful (atomic replace, a lock around read-modify-write).
//! A damaged config.json is NEVER silently replaced by defaults: loading reports it and saving refuses (finding 8).
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use jbod_core::drops::{self, LedgerEvent, LedgerIndex, LedgerState, LedgerStatus};
use jbod_core::notify::{Acks, NotifyState};
use jbod_core::types::{Config, Fleet, HistoryRecord, SourceInfo};
use serde::{Deserialize, Serialize};

use crate::hooks;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("{path}: {source}")]
    Io { path: String, source: std::io::Error },
    #[error("{path} is damaged ({why}); fix or move it aside, then try again. Nothing was changed.")]
    Damaged { path: String, why: String },
    #[error("{path} is locked by another run (a stale lock older than a minute is cleared automatically)")]
    Locked { path: String },
}

fn io(path: &Path) -> impl Fn(std::io::Error) -> StoreError + '_ {
    move |source| StoreError::Io { path: path.display().to_string(), source }
}

static READ_ONLY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The window calls this once: from then on nothing in this process keeps a `.damaged` copy aside when it reads (it saves nothing either).
pub fn set_read_only() {
    READ_ONLY.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Keep a copy of a file that could not be understood, before a later save replaces it. Returns whether a copy was made.
fn keep_aside(path: &Path) -> bool {
    !READ_ONLY.load(std::sync::atomic::Ordering::SeqCst) && fs::copy(path, path.with_extension("json.damaged")).is_ok()
}

pub fn home() -> PathBuf {
    if let Ok(h) = std::env::var(hooks::HOME) {
        return PathBuf::from(h);
    }
    PathBuf::from(std::env::var("USERPROFILE").unwrap_or_else(|_| ".".to_string())).join(".jbod-suite")
}

/// File text without a UTF-8 byte-order mark (PowerShell's `Out-File` writes one).
pub fn read_text(path: &Path) -> std::io::Result<String> {
    let bytes = fs::read(path)?;
    let body = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
    Ok(String::from_utf8_lossy(body).into_owned())
}

/// Write beside the target, then replace it: a reader never sees half a file. Windows can refuse the replace while another program holds the file, so it is retried.
pub fn write_atomic(path: &Path, text: &str) -> Result<(), StoreError> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dir).map_err(io(dir))?;
    let nanos = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let tmp = dir.join(format!("{}.{}.{}.tmp", path.file_name().and_then(|n| n.to_str()).unwrap_or("state"), std::process::id(), nanos));
    fs::write(&tmp, text).map_err(io(&tmp))?;
    let mut last = None;
    for attempt in 0..6u64 {
        match fs::rename(&tmp, path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last = Some(e);
                std::thread::sleep(Duration::from_millis(50 * (attempt + 1)));
            }
        }
    }
    let _ = fs::remove_file(&tmp);
    Err(io(path)(last.expect("at least one attempt")))
}

pub fn config_path() -> PathBuf {
    home().join("config.json")
}

/// A missing file gives the defaults; a file that exists but cannot be read or parsed is an error.
pub fn load_config() -> Result<Config, StoreError> {
    let path = config_path();
    match read_text(&path) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| StoreError::Damaged { path: path.display().to_string(), why: e.to_string() }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(io(&path)(e)),
    }
}

struct Lock {
    path: PathBuf,
    token: String,
}

impl Drop for Lock {
    fn drop(&mut self) {
        // only remove the lock if it is still ours: another run may have cleared a lock it judged stale and taken its own
        if fs::read_to_string(&self.path).is_ok_and(|t| t.trim() == self.token) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn is_stale(path: &Path) -> bool {
    fs::metadata(path).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > Duration::from_secs(60))
}

fn lock(path: &Path) -> Result<Lock, StoreError> {
    let lock_path = path.with_extension("lock");
    if let Some(dir) = lock_path.parent() {
        fs::create_dir_all(dir).map_err(io(dir))?;
    }
    let start = Instant::now();
    let token = format!("{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    loop {
        match fs::OpenOptions::new().write(true).create_new(true).open(&lock_path) {
            Ok(mut f) => {
                let _ = writeln!(f, "{token}");
                return Ok(Lock { path: lock_path, token });
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                if start.elapsed() > Duration::from_secs(5) {
                    return Err(StoreError::Locked { path: path.display().to_string() }); // whatever the lock looks like, never wait (or spin) for ever
                }
                if is_stale(&lock_path) {
                    // move it aside (only one waiter can win that), and make sure what was moved really was the stale one: if it was a fresh lock another waiter had just taken, put it back
                    let aside = lock_path.with_extension(format!("stale.{token}"));
                    match fs::rename(&lock_path, &aside) {
                        Ok(()) if is_stale(&aside) => {
                            let _ = fs::remove_file(&aside);
                        }
                        Ok(()) => {
                            if fs::rename(&aside, &lock_path).is_err() {
                                let _ = fs::remove_file(&aside);
                            }
                        }
                        Err(_) => std::thread::sleep(Duration::from_millis(40)), // someone else got there first, or it is held: look again shortly
                    }
                } else {
                    std::thread::sleep(Duration::from_millis(40));
                }
            }
            Err(e) => return Err(io(&lock_path)(e)),
        }
    }
}

/// Read the config fresh, let `change` edit it, save it: all under a lock, so two windows cannot lose each other's change. Refuses (and changes nothing) if the stored file is damaged.
pub fn update_config<T>(change: impl FnOnce(&mut Config) -> Result<T, String>) -> Result<Result<T, String>, StoreError> {
    let _guard = lock(&config_path())?;
    let mut cfg = load_config()?;
    match change(&mut cfg) {
        Ok(v) => {
            let text = serde_json::to_string_pretty(&cfg).expect("config serialises") + "\n";
            write_atomic(&config_path(), &text)?;
            Ok(Ok(v))
        }
        Err(msg) => Ok(Err(msg)),
    }
}

pub fn history_path() -> PathBuf {
    home().join("history.jsonl")
}

/// `{serial: [records, oldest first]}`. A damaged line, or a line without a serial, is skipped, never fatal; `load_history_report` says how many.
pub fn load_history() -> BTreeMap<String, Vec<HistoryRecord>> {
    load_history_report().0
}

/// The history plus what was read of it: lines that could not be understood are counted as a warning on the `history` source, and a file that cannot be read at all is a failed source.
pub fn load_history_report() -> (BTreeMap<String, Vec<HistoryRecord>>, SourceInfo) {
    let mut out: BTreeMap<String, Vec<HistoryRecord>> = BTreeMap::new();
    let path = history_path();
    let text = match read_text(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (out, SourceInfo::ok("no history yet")),
        Err(e) => return (out, SourceInfo::failed(format!("history.jsonl could not be read: {e}"))),
    };
    let (mut kept, mut bad_lines) = (0usize, Vec::new());
    for (n, line) in text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
        match serde_json::from_str::<HistoryRecord>(line) {
            Ok(r) if !r.serial.is_empty() => {
                kept += 1;
                out.entry(r.serial.clone()).or_default().push(r);
            }
            _ => bad_lines.push(n + 1),
        }
    }
    let mut info = SourceInfo::ok(format!("{kept} reading(s)"));
    if !bad_lines.is_empty() {
        let shown: Vec<String> = bad_lines.iter().take(5).map(|n| n.to_string()).collect();
        let more = if bad_lines.len() > 5 { ", ..." } else { "" };
        info.warnings.push(format!(
            "{} line(s) of history.jsonl could not be read and were skipped (line {}{more}); `jbod history --repair` moves them to history.bad.jsonl",
            bad_lines.len(),
            shown.join(", ")
        ));
    }
    (out, info)
}

/// Move every line that cannot be read to history.bad.jsonl and keep the rest, in order, under the same lock the writers use. Returns (readings kept, lines moved). Nothing is deleted.
pub fn repair_history() -> Result<(usize, usize), StoreError> {
    let path = history_path();
    let _guard = lock(&path)?;
    let text = match read_text(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((0, 0)),
        Err(e) => return Err(io(&path)(e)),
    };
    let (mut good, mut bad) = (Vec::new(), Vec::new());
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        match serde_json::from_str::<HistoryRecord>(line) {
            Ok(r) if !r.serial.is_empty() => good.push(line.to_string()),
            _ => bad.push(line.to_string()),
        }
    }
    if bad.is_empty() {
        return Ok((good.len(), 0));
    }
    let bad_path = home().join("history.bad.jsonl");
    let mut f = fs::OpenOptions::new().create(true).append(true).open(&bad_path).map_err(io(&bad_path))?;
    f.write_all((bad.join("\n") + "\n").as_bytes()).map_err(io(&bad_path))?;
    f.sync_all().map_err(io(&bad_path))?; // the lines are safe in the side file before they leave the history
    write_atomic(&path, &(if good.is_empty() { String::new() } else { good.join("\n") + "\n" }))?;
    Ok((good.len(), bad.len()))
}

/// Whether the file is empty, missing, or ends in a newline: the only states in which a new line can start where it should.
fn ends_with_newline(path: &Path) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = fs::File::open(path) else { return true };
    let Ok(len) = f.metadata().map(|m| m.len()) else { return true };
    if len == 0 || f.seek(SeekFrom::End(-1)).is_err() {
        return true;
    }
    let mut last = [0u8; 1];
    f.read_exact(&mut last).map(|()| last[0] == b'\n').unwrap_or(true)
}

/// Append a line for every drive with a serial and a SMART date that has not been recorded yet (per serial and drive name, so drives sharing a serial do not hide each other).
pub fn record_history(fleet: &Fleet, stamp: &str, epoch: i64) -> Result<usize, StoreError> {
    let path = history_path();
    let _guard = lock(&path)?; // held while reading what is already there too, or two runs would both write the same lines
    let seen = load_history();
    let mut lines = Vec::new();
    for d in &fleet.drives {
        if d.serial.is_empty() || d.smart.date.is_empty() {
            continue;
        }
        let same_drive = |r: &HistoryRecord| if r.id.is_empty() { r.name.is_empty() || r.name == d.name } else { r.id == d.identity };
        if seen.get(&d.serial).is_some_and(|rs| rs.iter().any(|r| r.smart_date == d.smart.date && same_drive(r))) {
            continue;
        }
        let rec = HistoryRecord {
            t: stamp.to_string(),
            serial: d.serial.clone(),
            name: d.name.clone(),
            smart_date: d.smart.date.clone(),
            health: d.smart.health.clone(),
            summary: d.smart.summary.clone(),
            counters: d.smart.counters.clone(),
            used_gb: d.used_gb,
            free_gb: d.free_gb,
            id: d.identity.clone(),
            v: Some(2),
            epoch: Some(epoch),
            extra: BTreeMap::new(),
        };
        lines.push(serde_json::to_string(&rec).expect("record serialises"));
    }
    if lines.is_empty() {
        return Ok(0);
    }
    fs::create_dir_all(home()).map_err(io(&home()))?;
    let mut f = fs::OpenOptions::new().create(true).append(true).open(&path).map_err(io(&path))?;
    // a run killed in the middle of a write leaves a line with no newline: start on a fresh line so the new record is not glued to the fragment (the fragment stays, skipped and counted)
    let lead = if ends_with_newline(&path) { "" } else { "\n" };
    f.write_all((lead.to_string() + &lines.join("\n") + "\n").as_bytes()).map_err(io(&path))?;
    Ok(lines.len())
}

pub fn drops_path() -> PathBuf {
    home().join("drops.jsonl")
}

pub fn drops_state_path() -> PathBuf {
    home().join("drops-state.json")
}

/// The drop ledger as it is on disk, and what could not be understood in it.
pub struct DropsLoaded {
    pub events: Vec<LedgerEvent>,
    pub status: LedgerStatus,
    /// Lines of drops.jsonl that could not be read (counted, never silently dropped).
    pub warnings: Vec<String>,
    /// How many lines of drops.jsonl could not be read: the history is partial while there are any.
    pub bad_lines: usize,
    /// The size of drops.jsonl when it was read and the keys it holds: a writer that finds the file the same size need not read it again.
    pub known: Option<(u64, LedgerIndex)>,
}

/// One line of the ledger as an event, or None when it cannot be read: not JSON of an event, or an event with no log, record id or time. Every reader and writer of the ledger uses this one rule.
fn ledger_line(line: &str) -> Option<LedgerEvent> {
    serde_json::from_str::<LedgerEvent>(line).ok().filter(|e| !e.chan.is_empty() && e.rid != 0 && e.epoch != 0)
}

fn parse_ledger(text: &str) -> (Vec<LedgerEvent>, usize) {
    let (mut events, mut bad) = (Vec::new(), 0usize);
    let mut seen = std::collections::BTreeSet::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        match ledger_line(line) {
            Some(e) => {
                if seen.insert(e.key()) {
                    events.push(e);
                }
            }
            None => bad += 1,
        }
    }
    (events, bad)
}

/// What is in the ledger. Neither file: no capture was ever made (`Missing`). A file that cannot be read or understood is `Unreadable`. Only a caller that is about to write the ledger
/// (`for_writing`: `watch`, `drops`) keeps a copy of a damaged state file aside; a read-only view (`status`, `explain`, `doctor`, `drops --no-capture`, the window) writes nothing.
pub fn load_drops(for_writing: bool) -> DropsLoaded {
    let none = |status| DropsLoaded { events: Vec::new(), status, warnings: Vec::new(), bad_lines: 0, known: None };
    let text = match read_text(&drops_path()) {
        Ok(t) => Some(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return none(LedgerStatus::Unreadable(format!("drops.jsonl: {e}"))),
    };
    let state_path = drops_state_path();
    let state = match read_text(&state_path) {
        Ok(t) => match serde_json::from_str::<LedgerState>(&t) {
            Ok(s) => Some(s),
            Err(e) => {
                let kept = for_writing && keep_aside(&state_path);
                return none(LedgerStatus::Unreadable(format!(
                    "drops-state.json is damaged ({e}){}; `jbod drops --repair` sets it aside and starts a new one from drops.jsonl",
                    if kept { "; a copy was kept as drops-state.json.damaged" } else { "" }
                )));
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return none(LedgerStatus::Unreadable(format!("drops-state.json: {e}"))),
    };
    let Some(text) = text else {
        return none(if state.is_some() {
            LedgerStatus::Unreadable("drops-state.json says captures were made but drops.jsonl is missing".to_string())
        } else {
            LedgerStatus::Missing
        });
    };
    let (events, bad) = parse_ledger(&text);
    let mut warnings = Vec::new();
    if bad > 0 {
        warnings.push(format!("{bad} line(s) of drops.jsonl could not be read and were skipped; `jbod drops --repair` moves them to drops.bad.jsonl"));
    }
    let state = state.unwrap_or_else(|| {
        // a ledger with no state file (the run stopped between the two writes): the newest capture time on the lines stands in
        let last = events.iter().map(|e| e.captured).max().unwrap_or(0);
        let first = events.iter().map(|e| e.captured).filter(|c| *c > 0).min().unwrap_or(0);
        LedgerState {
            v: 1,
            first_capture_epoch: first,
            last_capture_epoch: last,
            covered_from_epoch: events.iter().map(|e| e.epoch).min(),
            ..Default::default()
        }
    });
    let known = Some((text.len() as u64, LedgerIndex::new(&events)));
    DropsLoaded { events, status: LedgerStatus::Present(state), warnings, bad_lines: bad, known }
}

/// Append the events that are not in the ledger yet (by log, record id and time), under a lock, then record the capture in `drops-state.json`. Returns how many lines were added.
/// `state` receives the state as it was (None for a first capture) and returns the new one.
pub fn append_drops(events: &[LedgerEvent], state: impl FnOnce(Option<LedgerState>) -> LedgerState) -> Result<usize, StoreError> {
    append_drops_known(events, None, state)
}

/// `append_drops`, given what the caller read of the ledger: when the file is still the size it was, that is not read again (a writer that finds it changed reads it under the lock).
/// The lines of one read are written one log after another, each in record id order, so a run stopped halfway never leaves a log's newest record id beyond a record that was not written.
pub fn append_drops_known(
    events: &[LedgerEvent],
    known: Option<&(u64, LedgerIndex)>,
    state: impl FnOnce(Option<LedgerState>) -> LedgerState,
) -> Result<usize, StoreError> {
    let path = drops_path();
    let _guard = lock(&path)?;
    let size = match fs::metadata(&path) {
        Ok(m) => Some(m.len()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(io(&path)(e)),
    };
    let mut index = match (known, size) {
        (Some((len, ix)), Some(now)) if *len == now => ix.clone(),
        (_, None) => LedgerIndex::default(),
        _ => match read_text(&path) {
            Ok(t) => LedgerIndex::new(&parse_ledger(&t).0),
            Err(e) => return Err(io(&path)(e)),
        },
    };
    let mut fresh: Vec<&LedgerEvent> = Vec::new();
    for e in events {
        if !index.contains(e) {
            index.add(e);
            fresh.push(e);
        }
    }
    fresh.sort_by(|a, b| (&a.chan, a.rid, a.epoch).cmp(&(&b.chan, b.rid, b.epoch)));
    // the file exists after every capture, even one that found nothing: a state file with no ledger beside it would read as a ledger that was lost
    fs::create_dir_all(home()).map_err(io(&home()))?;
    let mut f = fs::OpenOptions::new().create(true).append(true).open(&path).map_err(io(&path))?;
    if !fresh.is_empty() {
        let lead = if ends_with_newline(&path) { "" } else { "\n" };
        let lines: Vec<String> = fresh.iter().map(|e| serde_json::to_string(e).expect("an event serialises")).collect();
        f.write_all((lead.to_string() + &lines.join("\n") + "\n").as_bytes()).map_err(io(&path))?;
    }
    f.sync_all().map_err(io(&path))?; // the events are on disk before the state says they were captured
    let previous = match read_text(&drops_state_path()) {
        Ok(t) => serde_json::from_str::<LedgerState>(&t).ok(),
        Err(_) => None,
    };
    let next = state(previous);
    write_atomic(&drops_state_path(), &(serde_json::to_string_pretty(&next).expect("state serialises") + "\n"))?;
    Ok(fresh.len())
}

/// Move every line of drops.jsonl that cannot be read to drops.bad.jsonl and keep the rest, in order, under the lock the writers use. Returns (lines kept, lines moved). Nothing is deleted.
pub fn repair_drops() -> Result<(usize, usize), StoreError> {
    let path = drops_path();
    let _guard = lock(&path)?;
    let text = match read_text(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((0, 0)),
        Err(e) => return Err(io(&path)(e)),
    };
    let (mut good, mut bad) = (Vec::new(), Vec::new());
    let mut seen = std::collections::BTreeSet::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        match ledger_line(line) {
            Some(e) => {
                if seen.insert(e.key()) {
                    good.push(line.to_string());
                }
            }
            None => bad.push(line.to_string()),
        }
    }
    if bad.is_empty() {
        return Ok((good.len(), 0));
    }
    let bad_path = home().join("drops.bad.jsonl");
    let mut f = fs::OpenOptions::new().create(true).append(true).open(&bad_path).map_err(io(&bad_path))?;
    f.write_all((bad.join("\n") + "\n").as_bytes()).map_err(io(&bad_path))?;
    f.sync_all().map_err(io(&bad_path))?; // the lines are safe in the side file before they leave the ledger
    write_atomic(&path, &(if good.is_empty() { String::new() } else { good.join("\n") + "\n" }))?;
    Ok((good.len(), bad.len()))
}

/// The remedy for a damaged `drops-state.json`, under the lock the writers use: the file is set aside as it was (a new name each time, never written over), and a new state is started from the
/// ledger's own lines, with one hole recorded: where each log was read through and the holes the old state recorded are not known any more, and the history does not claim them.
/// Returns the name it was set aside as, or None when the state file reads (or there is none).
pub fn repair_drops_state(now: i64, stamp: &str) -> Result<Option<String>, StoreError> {
    let path = drops_path();
    let _guard = lock(&path)?;
    let state_path = drops_state_path();
    let text = match read_text(&state_path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io(&state_path)(e)),
    };
    if serde_json::from_str::<LedgerState>(&text).is_ok() {
        return Ok(None);
    }
    let name = unused_name("drops-state.damaged.json");
    write_new_synced(&home().join(&name), &text)?;
    let events = match read_text(&path) {
        Ok(t) => parse_ledger(&t).0,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(io(&path)(e)),
    };
    let captured: Vec<i64> = events.iter().map(|e| e.captured).filter(|c| *c > 0).collect();
    let fresh = LedgerState {
        v: 1,
        first_capture_epoch: captured.iter().copied().min().unwrap_or(now),
        last_capture_epoch: captured.iter().copied().max().unwrap_or(0),
        covered_from_epoch: events.iter().map(|e| e.epoch).min(),
        gaps: vec![drops::GapNote {
            chan: "drops-state.json".to_string(),
            at_epoch: now,
            at: stamp.to_string(),
            kind: "gap".to_string(),
            detail: format!(
                "drops-state.json could not be read and was set aside as {name}: where each Windows log had been read through, and the holes that state recorded, are not known here. The events in drops.jsonl are all kept."
            ),
        }],
        ..Default::default()
    };
    write_atomic(&state_path, &(serde_json::to_string_pretty(&fresh).expect("state serialises") + "\n"))?;
    Ok(Some(name))
}

/// Write `text` to a file that does not exist yet, whole and on disk before this returns: written beside it and synced, then linked into place, which fails rather than replace a file that is there.
fn write_new_synced(path: &Path, text: &str) -> Result<(), StoreError> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let nanos = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let tmp = dir.join(format!("{}.{}.{}.tmp", path.file_name().and_then(|n| n.to_str()).unwrap_or("backup"), std::process::id(), nanos));
    let written = (|| {
        let mut f = fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        drop(f);
        fs::hard_link(&tmp, path)
    })();
    let _ = fs::remove_file(&tmp);
    written.map_err(io(path))
}

/// The first of `<stem>.jsonl`, `<stem>-2.jsonl`, `<stem>-3.jsonl`, ... that does not exist in the state folder.
fn unused_name(backup_name: &str) -> String {
    let (stem, ext) = backup_name.rsplit_once('.').map(|(s, e)| (s.to_string(), format!(".{e}"))).unwrap_or_else(|| (backup_name.to_string(), String::new()));
    (1u32..).map(|n| if n == 1 { backup_name.to_string() } else { format!("{stem}-{n}{ext}") }).find(|n| !home().join(n).exists()).expect("an unused name")
}

/// Collapse long runs of identical events (`drops::compact`) under the lock. The whole ledger is first copied, synced, to a backup beside it named after `backup_name` (`-2`, `-3`, ... when one is
/// there already: an earlier backup is never written over and never stands in for this one), so the raw lines of a collapsed run can be had back. Returns what changed and the backup's name.
pub fn compact_drops(backup_name: &str) -> Result<(drops::CompactStats, String), StoreError> {
    let path = drops_path();
    let _guard = lock(&path)?;
    let text = match read_text(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((drops::CompactStats::default(), String::new())),
        Err(e) => return Err(io(&path)(e)),
    };
    let (events, _) = parse_ledger(&text);
    let (kept, stats) = drops::compact(events);
    if stats.runs == 0 {
        return Ok((stats, String::new()));
    }
    let name = unused_name(backup_name);
    write_new_synced(&home().join(&name), &text)?;
    // every line the ledger's reader rejects stays where it is: only `--repair` moves them
    let mut lines: Vec<String> = text.lines().filter(|l| !l.trim().is_empty() && ledger_line(l).is_none()).map(str::to_string).collect();
    lines.extend(kept.iter().map(|e| serde_json::to_string(e).expect("an event serialises")));
    write_atomic(&path, &(lines.join("\n") + "\n"))?;
    Ok((stats, name))
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WatchState {
    #[serde(rename = "checkedAt")]
    pub checked_at: f64,
    #[serde(rename = "onSince")]
    pub on_since: BTreeMap<String, f64>,
}

pub fn watch_state_path() -> PathBuf {
    home().join("watch-state.json")
}

/// A missing file is a fresh start. A file that exists but cannot be read is an error, and a copy of it is kept (`watch-state.json.damaged`) before the next save replaces it.
pub fn load_watch_state() -> Result<WatchState, StoreError> {
    let path = watch_state_path();
    match read_text(&path) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| {
            keep_aside(&path);
            StoreError::Damaged { path: path.display().to_string(), why: e.to_string() }
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(WatchState::default()),
        Err(e) => Err(io(&path)(e)),
    }
}

/// What one scheduled check records about itself, so anything that looks (`status`, a prompt, an agent) can tell "nothing is wrong" from "nothing has run".
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Heartbeat {
    pub v: i64,
    #[serde(rename = "startedAt")]
    pub started_at: String,
    #[serde(rename = "startedAtEpoch")]
    pub started_at_epoch: i64,
    #[serde(rename = "finishedAt")]
    pub finished_at: String,
    #[serde(rename = "finishedAtEpoch")]
    pub finished_at_epoch: i64,
    /// The last time every input was read. It moves only when a run read all of them.
    #[serde(rename = "lastOkAt")]
    pub last_ok_at: Option<String>,
    #[serde(rename = "lastOkAtEpoch")]
    pub last_ok_at_epoch: Option<i64>,
    pub verdict: String,
    pub issues: usize,
    pub sources: BTreeMap<String, HeartbeatSource>,
    /// What happened to each way of telling the person: "attention-file", "history".
    pub delivery: BTreeMap<String, String>,
    /// What the planner decided this run: how many would be toasted, go in the digest, were acknowledged or snoozed, resolved, reopened.
    pub notify: BTreeMap<String, usize>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct HeartbeatSource {
    pub state: String,
    pub detail: String,
}

pub fn heartbeat_path() -> PathBuf {
    home().join("heartbeat.json")
}

pub fn attention_path() -> PathBuf {
    home().join("attention.md")
}

/// A missing file means no check has run. A file that cannot be understood is an error and a copy of it is kept (`heartbeat.json.damaged`) before the next run replaces it.
pub fn load_heartbeat() -> Result<Option<Heartbeat>, StoreError> {
    let path = heartbeat_path();
    match read_text(&path) {
        Ok(text) => serde_json::from_str(&text).map(Some).map_err(|e| {
            keep_aside(&path);
            StoreError::Damaged { path: path.display().to_string(), why: e.to_string() }
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io(&path)(e)),
    }
}

pub fn save_heartbeat(h: &Heartbeat) -> Result<(), StoreError> {
    write_atomic(&heartbeat_path(), &(serde_json::to_string_pretty(h).expect("heartbeat serialises") + "\n"))
}

/// The plain-text account a person or an agent can open to see what needs attention without running anything.
pub fn write_attention(text: &str) -> Result<(), StoreError> {
    write_atomic(&attention_path(), text)
}

pub fn acks_path() -> PathBuf {
    home().join("acks.json")
}

pub fn notify_state_path() -> PathBuf {
    home().join("notify-state.json")
}

/// What the person has said. A missing file is no acknowledgements; a file that cannot be understood is an error and a copy is kept (`acks.json.damaged`). Callers fail OPEN on the error: nothing is hidden.
pub fn load_acks() -> Result<Acks, StoreError> {
    let path = acks_path();
    match read_text(&path) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| {
            keep_aside(&path);
            StoreError::Damaged { path: path.display().to_string(), why: e.to_string() }
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Acks::default()),
        Err(e) => Err(io(&path)(e)),
    }
}

/// Read the acknowledgements fresh, let `change` edit them, save, all under a lock. Refuses (and changes nothing) when the stored file is damaged, so a decision is never written over a file the person could still repair.
pub fn update_acks<T>(change: impl FnOnce(&mut Acks) -> Result<T, String>) -> Result<Result<T, String>, StoreError> {
    let _guard = lock(&acks_path())?;
    let mut acks = load_acks()?;
    match change(&mut acks) {
        Ok(v) => {
            write_atomic(&acks_path(), &(serde_json::to_string_pretty(&acks).expect("acks serialise") + "\n"))?;
            Ok(Ok(v))
        }
        Err(msg) => Ok(Err(msg)),
    }
}

/// What the planner remembered. A file that cannot be understood costs only the memory (everything is treated as new), so it gives the defaults and says so.
pub fn load_notify_state() -> (NotifyState, Option<String>) {
    let path = notify_state_path();
    match read_text(&path) {
        Ok(text) => match serde_json::from_str(&text) {
            Ok(s) => (s, None),
            Err(e) => {
                let kept = if keep_aside(&path) { "a copy was kept as notify-state.json.damaged" } else { "nothing was changed" };
                (NotifyState::default(), Some(format!("{} is damaged ({e}); {kept}", path.display())))
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (NotifyState::default(), None),
        Err(e) => (NotifyState::default(), Some(format!("{}: {e}", path.display()))),
    }
}

pub fn save_notify_state(state: &NotifyState) -> Result<(), StoreError> {
    write_atomic(&notify_state_path(), &(serde_json::to_string_pretty(state).expect("notify state serialises") + "\n"))
}

pub fn save_watch_state(state: &WatchState, log_line: &str) -> Result<(), StoreError> {
    write_atomic(&watch_state_path(), &(serde_json::to_string_pretty(state).expect("state serialises") + "\n"))?;
    let path = home().join("watch.log");
    let mut f = fs::OpenOptions::new().create(true).append(true).open(&path).map_err(io(&path))?;
    f.write_all(format!("{log_line}\n").as_bytes()).map_err(io(&path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use jbod_core::types::DriveCfg;

    fn in_temp<T>(f: impl FnOnce(&Path) -> T) -> T {
        // tests in this module share the process environment: run them one at a time
        static GATE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _g = GATE.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        unsafe { std::env::set_var(hooks::HOME, dir.path()) };
        let r = f(dir.path());
        unsafe { std::env::remove_var(hooks::HOME) };
        r
    }

    fn drive_cfg(expected: &str) -> DriveCfg {
        DriveCfg { expected: Some(expected.to_string()), ..Default::default() }
    }

    #[test]
    fn a_missing_config_is_the_defaults_and_a_saved_one_round_trips_with_unknown_keys() {
        in_temp(|dir| {
            assert_eq!(load_config().unwrap(), Config::default());
            fs::write(dir.join("config.json"), "\u{FEFF}{\"staleDays\": 3, \"somethingNew\": {\"a\": 1}, \"drives\": {\"S1\": {\"expected\": \"offline\"}}}")
                .unwrap();
            update_config(|c| {
                c.drives.insert("S2".to_string(), drive_cfg("online"));
                Ok(())
            })
            .unwrap()
            .unwrap();
            let back = load_config().unwrap();
            assert_eq!(back.stale_days, 3.0);
            assert_eq!(back.drives.len(), 2);
            assert!(back.extra.contains_key("somethingNew"), "another version's key survived the save");
        });
    }

    #[test]
    fn finding_8_a_damaged_config_is_reported_and_never_overwritten() {
        in_temp(|dir| {
            let bad = "{\"drives\": {\"S1\": {\"expected\": \"online\"},}";
            fs::write(dir.join("config.json"), bad).unwrap();
            assert!(matches!(load_config(), Err(StoreError::Damaged { .. })));
            let r = update_config(|c| {
                c.drives.insert("S2".to_string(), drive_cfg("offline"));
                Ok(())
            });
            assert!(matches!(r, Err(StoreError::Damaged { .. })), "saving over a damaged file must be refused");
            assert_eq!(fs::read_to_string(dir.join("config.json")).unwrap(), bad, "the damaged bytes are untouched");
        });
    }

    fn fleet_with(names_and_serials: &[(&str, &str)]) -> jbod_core::types::Fleet {
        use jbod_core::model::{Inputs, build_fleet};
        use jbod_core::types::{Config, Events, InventoryEntry, SourceInfo, Sources};
        let inv: Vec<InventoryEntry> = names_and_serials
            .iter()
            .enumerate()
            .map(|(i, (name, serial))| InventoryEntry {
                name: Some(name.to_string()),
                serial: Some(serial.to_string()),
                model: Some(format!("Model {i}")),
                size_gb: Some(100.0 * (i as f64 + 1.0)),
                volumes: Some(format!("{}: x", (b'R' + i as u8) as char)),
                smart_health: Some("PASSED".to_string()),
                smart_date: Some("2026-10-27 08:00".to_string()),
                smart_summary: Some("realloc 0, hours 5".to_string()),
                ..Default::default()
            })
            .collect();
        let events = Events::default();
        let ok = || SourceInfo::ok("t");
        let inputs = Inputs {
            inventory: &inv,
            live: &[],
            events: &events,
            guard: &[],
            sources: Sources { inventory: ok(), live: SourceInfo::failed("none"), events: ok(), guard: ok(), history: ok() },
        };
        build_fleet(&inputs, &Config::default(), 0, &BTreeMap::new())
    }

    #[test]
    fn history_records_each_reading_once_and_keeps_drives_that_share_a_serial_apart() {
        in_temp(|_| {
            let fleet = fleet_with(&[("A", "S1"), ("B", "S2")]);
            assert_eq!(record_history(&fleet, "2026-10-27T12:00:00", 0).unwrap(), 2);
            assert_eq!(record_history(&fleet, "2026-10-27T12:05:00", 0).unwrap(), 0, "the same readings are not written twice");
            assert_eq!(load_history().values().map(Vec::len).sum::<usize>(), 2);
            let shared = fleet_with(&[("C", "0000000012AB"), ("D", "0000000012AB")]);
            assert_eq!(record_history(&shared, "2026-10-27T12:10:00", 0).unwrap(), 2, "two drives on one serial both get their line");
            assert_eq!(record_history(&shared, "2026-10-27T12:15:00", 0).unwrap(), 0);
        });
    }

    #[test]
    fn two_updates_do_not_lose_each_other() {
        in_temp(|_| {
            let handles: Vec<_> = (0..8)
                .map(|i| {
                    std::thread::spawn(move || {
                        update_config(|c| {
                            c.drives.insert(format!("S{i}"), DriveCfg { bay: Some(i), ..Default::default() });
                            Ok(())
                        })
                        .unwrap()
                        .unwrap();
                    })
                })
                .collect();
            for h in handles {
                h.join().unwrap();
            }
            assert_eq!(load_config().unwrap().drives.len(), 8, "every writer's change is in the file");
        });
    }

    #[test]
    fn an_update_that_refuses_changes_nothing() {
        in_temp(|dir| {
            let r = update_config::<()>(|_| Err("no".to_string())).unwrap();
            assert_eq!(r, Err("no".to_string()));
            assert!(!dir.join("config.json").exists());
        });
    }

    #[test]
    fn a_stale_lock_from_a_crashed_run_is_cleared() {
        in_temp(|dir| {
            fs::write(dir.join("config.lock"), "1").unwrap();
            let f = fs::File::options().write(true).open(dir.join("config.lock")).unwrap();
            f.set_modified(SystemTime::now() - Duration::from_secs(120)).unwrap();
            drop(f);
            assert!(update_config(|_| Ok(())).is_ok(), "an old lock from a crashed run does not block forever");
        });
    }

    #[test]
    fn history_skips_damaged_lines_and_lines_without_a_serial() {
        in_temp(|dir| {
            fs::write(
                dir.join("history.jsonl"),
                "{\"serial\":\"S1\",\"smartDate\":\"2026-10-25 08:00\",\"summary\":\"realloc 0\"}\n{broken\n{\"summary\":\"no serial\"}\n",
            )
            .unwrap();
            let h = load_history();
            assert_eq!((h.len(), h["S1"].len()), (1, 1));
        });
    }

    #[test]
    fn a_torn_last_line_does_not_swallow_the_next_record() {
        in_temp(|dir| {
            // a run killed in the middle of a write: a complete line, then a fragment with no newline
            fs::write(
                dir.join("history.jsonl"),
                "{\"serial\":\"S0\",\"smartDate\":\"2026-10-20 08:00\",\"summary\":\"realloc 0\"}
{\"serial\":\"S9\",\"smartD",
            )
            .unwrap();
            let fleet = fleet_with(&[("A", "S1")]);
            assert_eq!(record_history(&fleet, "2026-10-27T12:00:00", 0).unwrap(), 1);
            let text = fs::read_to_string(dir.join("history.jsonl")).unwrap();
            assert!(
                text.contains(
                    "
{\"serial\":\"S9\",\"smartD
"
                ),
                "the fragment keeps a line of its own: {text:?}"
            );
            let (h, info) = load_history_report();
            assert!(h.contains_key("S0") && h.contains_key("S1"), "the new record and the complete old one are both read");
            assert!(info.warnings[0].starts_with("1 line(s) of history.jsonl could not be read and were skipped (line 2)"), "{:?}", info.warnings);
            assert!(info.ok);
            // and a file that does end in a newline gets no blank line
            assert_eq!(record_history(&fleet_with(&[("B", "S2")]), "2026-10-27T12:05:00", 0).unwrap(), 1);
            let after = fs::read_to_string(dir.join("history.jsonl")).unwrap();
            assert!(
                !after.contains(
                    "

"
                ),
                "{after:?}"
            );
        });
    }

    #[test]
    fn new_history_lines_say_which_format_they_are_and_when_they_were_written() {
        in_temp(|dir| {
            record_history(&fleet_with(&[("A", "S1")]), "2026-10-27T12:00:00", 1_793_102_400).unwrap();
            let line: serde_json::Value = serde_json::from_str(fs::read_to_string(dir.join("history.jsonl")).unwrap().lines().next().unwrap()).unwrap();
            assert_eq!((line["v"].as_i64(), line["epoch"].as_i64()), (Some(2), Some(1_793_102_400)));
            assert!(line["id"].as_str().is_some_and(|i| !i.is_empty()), "the line is filed under the drive's identity: {line}");
        });
    }

    #[test]
    fn a_history_line_keeps_the_keys_this_version_does_not_know() {
        let r: HistoryRecord = serde_json::from_str("{\"serial\":\"S1\",\"future\":{\"a\":1},\"v\":3}").unwrap();
        let back = serde_json::to_value(&r).unwrap();
        assert_eq!(back["future"]["a"], 1);
        assert_eq!(back["v"], 3);
    }

    #[test]
    fn the_history_source_says_what_was_read() {
        in_temp(|dir| {
            let (h, info) = load_history_report();
            assert!(h.is_empty() && info.ok && info.warnings.is_empty() && info.detail == "no history yet", "{info:?}");
            fs::write(
                dir.join("history.jsonl"),
                "{\"serial\":\"S1\",\"smartDate\":\"2026-10-25 08:00\"}

{broken
{\"summary\":\"no serial\"}
",
            )
            .unwrap();
            let (h, info) = load_history_report();
            assert_eq!(h["S1"].len(), 1);
            assert_eq!(info.detail, "1 reading(s)");
            assert!(
                info.warnings[0].starts_with("2 line(s) of history.jsonl could not be read and were skipped (line 3, 4)"),
                "a blank line is not a damaged one: {:?}",
                info.warnings
            );
        });
    }

    #[test]
    fn repair_moves_unreadable_lines_aside_keeps_the_rest_in_order_and_deletes_nothing() {
        in_temp(|dir| {
            let a = "{\"serial\":\"S1\",\"smartDate\":\"2026-10-20 08:00\"}";
            let b = "{\"serial\":\"S2\",\"smartDate\":\"2026-10-21 08:00\"}";
            fs::write(dir.join("history.jsonl"), format!("{a}\n{{torn\n\n{b}\n{{\"summary\":\"no serial\"}}\n")).unwrap();
            assert_eq!(repair_history().unwrap(), (2, 2));
            assert_eq!(fs::read_to_string(dir.join("history.jsonl")).unwrap(), format!("{a}\n{b}\n"));
            assert_eq!(fs::read_to_string(dir.join("history.bad.jsonl")).unwrap(), "{torn\n{\"summary\":\"no serial\"}\n");
            assert_eq!(repair_history().unwrap(), (2, 0), "a clean file is left alone");
            assert!(load_history_report().1.warnings.is_empty());
            // a second repair after new damage appends to the side file
            fs::write(dir.join("history.jsonl"), format!("{a}\n{{again")).unwrap();
            assert_eq!(repair_history().unwrap(), (1, 1));
            assert!(fs::read_to_string(dir.join("history.bad.jsonl")).unwrap().ends_with("{again\n"));
        });
    }

    #[test]
    fn repair_leaves_a_clean_file_byte_for_byte() {
        in_temp(|dir| {
            let clean = "{\"serial\":\"S1\",\"smartDate\":\"2026-10-20 08:00\"}"; // no trailing newline on purpose: a rewrite would add one
            fs::write(dir.join("history.jsonl"), clean).unwrap();
            assert_eq!(repair_history().unwrap(), (1, 0));
            assert_eq!(fs::read_to_string(dir.join("history.jsonl")).unwrap(), clean);
        });
    }

    #[test]
    fn repair_with_no_history_file_is_nothing_to_do() {
        in_temp(|dir| {
            assert_eq!(repair_history().unwrap(), (0, 0));
            assert!(!dir.join("history.bad.jsonl").exists());
        });
    }

    #[test]
    fn the_warning_names_the_damaged_lines_and_the_remedy() {
        in_temp(|dir| {
            let mut text = String::new();
            for n in 1..=8 {
                text.push_str(if n % 2 == 0 { "{bad\n" } else { "{\"serial\":\"S1\",\"smartDate\":\"2026-10-20 08:00\"}\n" });
            }
            fs::write(dir.join("history.jsonl"), text).unwrap();
            let w = &load_history_report().1.warnings[0];
            assert!(w.starts_with("4 line(s) of history.jsonl could not be read and were skipped (line 2, 4, 6, 8)"), "{w}");
            assert!(w.contains("`jbod history --repair`"), "{w}");
            let mut many = String::new();
            for _ in 0..7 {
                many.push_str("{bad\n");
            }
            fs::write(dir.join("history.jsonl"), many).unwrap();
            assert!(load_history_report().1.warnings[0].contains("(line 1, 2, 3, 4, 5, ...)"), "five numbers, then an ellipsis");
        });
    }

    #[test]
    fn the_heartbeat_round_trips_keeps_unknown_keys_and_a_damaged_one_is_copied_aside() {
        in_temp(|dir| {
            assert!(load_heartbeat().unwrap().is_none(), "no file means no check has run");
            let mut h = Heartbeat {
                v: 1,
                finished_at: "2026-10-27T12:00:00".to_string(),
                finished_at_epoch: 5,
                last_ok_at: Some("2026-10-27T12:00:00".to_string()),
                ..Default::default()
            };
            h.extra.insert("future".to_string(), serde_json::json!(7));
            save_heartbeat(&h).unwrap();
            let back = load_heartbeat().unwrap().unwrap();
            assert_eq!(
                (back.v, back.finished_at_epoch, back.last_ok_at.as_deref(), back.extra["future"].as_i64()),
                (1, 5, Some("2026-10-27T12:00:00"), Some(7))
            );
            fs::write(dir.join("heartbeat.json"), "{nope").unwrap();
            assert!(matches!(load_heartbeat(), Err(StoreError::Damaged { .. })));
            assert_eq!(fs::read_to_string(dir.join("heartbeat.json.damaged")).unwrap(), "{nope");
        });
    }

    #[test]
    fn the_attention_file_is_replaced_whole() {
        in_temp(|dir| {
            write_attention("first\n").unwrap();
            write_attention("second\n").unwrap();
            assert_eq!(fs::read_to_string(dir.join("attention.md")).unwrap(), "second\n");
        });
    }

    #[test]
    fn acks_round_trip_keep_unknown_keys_and_a_missing_file_is_none_in_force() {
        in_temp(|dir| {
            assert_eq!(load_acks().unwrap(), Acks::default());
            update_acks(|a| {
                a.acks.push(jbod_core::notify::Ack { id: "a3f9".to_string(), key: "k".to_string(), expires_at_epoch: 5, ..Default::default() });
                a.extra.insert("future".to_string(), serde_json::json!(1));
                Ok(())
            })
            .unwrap()
            .unwrap();
            let back = load_acks().unwrap();
            assert_eq!((back.acks[0].id.as_str(), back.extra["future"].as_i64()), ("a3f9", Some(1)));
            assert!(dir.join("acks.json").exists());
        });
    }

    #[test]
    fn a_damaged_acks_file_is_copied_aside_and_never_written_over() {
        in_temp(|dir| {
            fs::write(dir.join("acks.json"), "{nope").unwrap();
            assert!(matches!(load_acks(), Err(StoreError::Damaged { .. })));
            assert_eq!(fs::read_to_string(dir.join("acks.json.damaged")).unwrap(), "{nope");
            let refused = update_acks(|a| {
                a.snoozes.push(Default::default());
                Ok(())
            });
            assert!(matches!(refused, Err(StoreError::Damaged { .. })), "a decision is not written over a file the person could still repair");
            assert_eq!(fs::read_to_string(dir.join("acks.json")).unwrap(), "{nope");
        });
    }

    #[test]
    fn a_refused_acks_change_writes_nothing() {
        in_temp(|dir| {
            let r = update_acks::<()>(|_| Err("no".to_string())).unwrap();
            assert_eq!(r, Err("no".to_string()));
            assert!(!dir.join("acks.json").exists());
        });
    }

    #[test]
    fn the_planner_state_round_trips_and_a_damaged_one_costs_only_the_memory() {
        in_temp(|dir| {
            assert_eq!(load_notify_state(), (NotifyState::default(), None));
            let mut s = NotifyState::default();
            s.keys.insert("k".to_string(), jbod_core::notify::KeyState { first_seen_epoch: 9, notify_count: 2, ..Default::default() });
            save_notify_state(&s).unwrap();
            assert_eq!(load_notify_state(), (s, None));
            fs::write(dir.join("notify-state.json"), "{nope").unwrap();
            let (state, problem) = load_notify_state();
            assert_eq!(state, NotifyState::default());
            assert!(problem.unwrap().contains("notify-state.json.damaged"));
            assert_eq!(fs::read_to_string(dir.join("notify-state.json.damaged")).unwrap(), "{nope");
        });
    }

    #[test]
    fn a_holder_only_removes_its_own_lock() {
        in_temp(|dir| {
            let path = dir.join("x.json");
            let held = lock(&path).unwrap();
            fs::write(dir.join("x.lock"), "someone else's token").unwrap(); // another run cleared ours as stale and took its own
            drop(held);
            assert!(dir.join("x.lock").exists(), "the lock now belongs to someone else and must stay");
        });
    }

    #[test]
    fn a_fresh_lock_blocks_for_a_while_and_then_says_so() {
        in_temp(|dir| {
            let path = dir.join("y.json");
            let _held = lock(&path).unwrap();
            let start = Instant::now();
            let second = lock(&path);
            assert!(matches!(second, Err(StoreError::Locked { .. })), "a fresh lock is not stolen");
            assert!(start.elapsed() >= Duration::from_secs(4), "it waited about five seconds first");
        });
    }

    #[test]
    fn six_runs_recording_at_once_write_each_reading_once() {
        in_temp(|_| {
            let fleet = std::sync::Arc::new(fleet_with(&[("A", "S1"), ("B", "S2")]));
            let handles: Vec<_> = (0..6)
                .map(|i| {
                    let f = fleet.clone();
                    std::thread::spawn(move || record_history(&f, &format!("2026-10-27T12:0{i}:00"), 0).unwrap())
                })
                .collect();
            let written: usize = handles.into_iter().map(|h| h.join().unwrap()).sum();
            assert_eq!(written, 2, "exactly one run wrote each reading");
            assert_eq!(fs::read_to_string(history_path()).unwrap().lines().count(), 2);
        });
    }

    #[test]
    fn a_damaged_watch_state_is_reported_and_a_copy_is_kept() {
        in_temp(|dir| {
            assert!(load_watch_state().unwrap().on_since.is_empty(), "no file is a fresh start");
            fs::write(dir.join("watch-state.json"), "{\"onSince\": {\"x\": 1").unwrap();
            assert!(matches!(load_watch_state(), Err(StoreError::Damaged { .. })));
            assert_eq!(fs::read_to_string(dir.join("watch-state.json.damaged")).unwrap(), "{\"onSince\": {\"x\": 1", "the damaged bytes are kept");
        });
    }

    #[test]
    fn write_atomic_waits_for_a_file_another_program_holds_open() {
        use std::os::windows::fs::OpenOptionsExt;
        in_temp(|dir| {
            let p = dir.join("held.json");
            fs::write(&p, "old").unwrap();
            let holder = fs::OpenOptions::new().read(true).share_mode(0).open(&p).unwrap(); // nobody else may open, replace or delete it
            let release = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(250));
                drop(holder);
            });
            write_atomic(&p, "new").unwrap();
            release.join().unwrap();
            assert_eq!(fs::read_to_string(&p).unwrap(), "new");
        });
    }

    #[test]
    fn nested_unknown_keys_survive_a_save() {
        in_temp(|dir| {
            fs::write(
                dir.join("config.json"),
                r#"{"limits": {"ssd": 80, "nvme": 95}, "drives": {"S1": {"expected": "online", "note": "keep me", "retired": false}}}"#,
            )
            .unwrap();
            update_config(|c| {
                c.drives.get_mut("S1").unwrap().bay = Some(2);
                Ok(())
            })
            .unwrap()
            .unwrap();
            let saved: serde_json::Value = serde_json::from_str(&fs::read_to_string(dir.join("config.json")).unwrap()).unwrap();
            assert_eq!(saved["limits"]["nvme"], 95, "{saved}");
            assert_eq!(saved["drives"]["S1"]["note"], "keep me");
            assert_eq!(saved["drives"]["S1"]["retired"], false);
            assert_eq!(saved["drives"]["S1"]["bay"], 2);
            assert_eq!(saved["limits"]["ssd"], 80.0);
        });
    }

    #[test]
    fn write_atomic_replaces_a_file_and_leaves_no_temp_file() {
        in_temp(|dir| {
            let p = dir.join("x.json");
            write_atomic(&p, "one").unwrap();
            write_atomic(&p, "two").unwrap();
            assert_eq!(fs::read_to_string(&p).unwrap(), "two");
            assert!(fs::read_dir(dir).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().ends_with(".tmp")));
        });
    }

    fn event(chan: &str, rid: i64, epoch: i64) -> LedgerEvent {
        LedgerEvent {
            v: 1,
            chan: chan.to_string(),
            rid,
            epoch,
            t: "2026-11-10T19:57:42".to_string(),
            provider: "disk".to_string(),
            id: 153,
            ..Default::default()
        }
    }

    fn state_at(epoch: i64) -> impl FnOnce(Option<LedgerState>) -> LedgerState {
        move |prev| LedgerState {
            v: 1,
            first_capture_epoch: prev.map(|p| p.first_capture_epoch).unwrap_or(epoch),
            last_capture_epoch: epoch,
            ..Default::default()
        }
    }

    #[test]
    fn no_ledger_files_is_missing_and_never_an_empty_ledger() {
        in_temp(|_| {
            let l = load_drops(false);
            assert!(matches!(l.status, LedgerStatus::Missing) && l.events.is_empty());
        });
    }

    #[test]
    fn events_are_appended_once_by_log_and_record_id_and_the_state_follows() {
        in_temp(|dir| {
            let first = [event("System", 5, 100), event("System", 6, 101), event("Kernel", 5, 102)];
            assert_eq!(append_drops(&first, state_at(1000)).unwrap(), 3, "a record id is only unique within one log: System 5 and Kernel 5 are two events");
            let again = [event("System", 6, 101), event("System", 7, 103), event("System", 7, 103)];
            assert_eq!(append_drops(&again, state_at(2000)).unwrap(), 1, "kept events are not added again, and a duplicate within one read counts once");
            let l = load_drops(false);
            assert_eq!(l.events.len(), 4);
            match l.status {
                LedgerStatus::Present(s) => assert_eq!((s.first_capture_epoch, s.last_capture_epoch), (1000, 2000), "the first capture stays the first"),
                other => panic!("{other:?}"),
            }
            let c = drops::cursors(&l.events, None);
            assert_eq!((c["System"].kept_max, c["Kernel"].kept_max), (7, 5));
            assert!(dir.join("drops.jsonl").is_file() && dir.join("drops-state.json").is_file());
        });
    }

    #[test]
    fn a_capture_that_found_nothing_still_leaves_both_files() {
        in_temp(|dir| {
            assert_eq!(append_drops(&[], state_at(10)).unwrap(), 0);
            assert!(dir.join("drops.jsonl").is_file(), "the state file must never stand without its ledger");
            assert!(matches!(load_drops(false).status, LedgerStatus::Present(_)));
        });
    }

    #[test]
    fn a_state_file_with_no_ledger_is_unreadable_not_missing() {
        in_temp(|dir| {
            fs::write(dir.join("drops-state.json"), r#"{"v":1,"lastCaptureEpoch":5}"#).unwrap();
            assert!(matches!(load_drops(false).status, LedgerStatus::Unreadable(_)), "captures were made and the ledger is gone");
        });
    }

    #[test]
    fn a_damaged_state_file_is_unreadable_and_a_copy_is_kept_only_by_a_writer() {
        in_temp(|dir| {
            fs::write(dir.join("drops.jsonl"), "").unwrap();
            fs::write(dir.join("drops-state.json"), "{broken").unwrap();
            // a read-only view writes nothing, not even the copy
            assert!(matches!(load_drops(false).status, LedgerStatus::Unreadable(_)));
            assert!(!dir.join("drops-state.json.damaged").exists(), "a read-only view keeps nothing aside");
            assert!(matches!(load_drops(true).status, LedgerStatus::Unreadable(_)));
            assert!(dir.join("drops-state.json.damaged").exists());
            assert_eq!(fs::read_to_string(dir.join("drops-state.json")).unwrap(), "{broken", "nothing was written over it");
        });
    }

    #[test]
    fn lines_that_cannot_be_read_are_counted_and_a_torn_last_line_does_not_swallow_the_next_event() {
        in_temp(|dir| {
            append_drops(&[event("System", 1, 10)], state_at(1)).unwrap();
            let mut text = fs::read_to_string(dir.join("drops.jsonl")).unwrap();
            text.push_str("{\"v\":1,\"chan\":\"Sys"); // a run killed in the middle of a write
            fs::write(dir.join("drops.jsonl"), &text).unwrap();
            append_drops(&[event("System", 2, 11)], state_at(2)).unwrap();
            let l = load_drops(false);
            assert_eq!(l.events.len(), 2, "the new event starts on a fresh line");
            assert_eq!(l.warnings.len(), 1, "{:?}", l.warnings);
            assert!(l.warnings[0].contains("1 line(s) of drops.jsonl could not be read") && l.warnings[0].contains("jbod drops --repair"));
        });
    }

    #[test]
    fn a_ledger_with_no_state_file_borrows_the_newest_capture_time_from_its_lines() {
        in_temp(|dir| {
            let mut e = event("System", 1, 10);
            e.captured = 777;
            fs::write(dir.join("drops.jsonl"), serde_json::to_string(&e).unwrap() + "\n").unwrap();
            match load_drops(false).status {
                LedgerStatus::Present(s) => assert_eq!(s.last_capture_epoch, 777),
                other => panic!("{other:?}"),
            }
        });
    }

    #[test]
    fn six_captures_at_once_write_each_event_once_and_leave_a_ledger_every_line_of_which_reads() {
        in_temp(|dir| {
            let events: Vec<LedgerEvent> = (1..=40).map(|r| event("System", r, 100 + r)).collect();
            let handles: Vec<_> = (0..6)
                .map(|i| {
                    let e = events.clone();
                    std::thread::spawn(move || append_drops(&e, state_at(1000 + i)).unwrap())
                })
                .collect();
            let written: usize = handles.into_iter().map(|h| h.join().unwrap()).sum();
            assert_eq!(written, 40, "exactly one run wrote each event");
            let l = load_drops(false);
            assert_eq!((l.events.len(), l.warnings.len()), (40, 0), "no line is torn or doubled");
            assert_eq!(fs::read_to_string(dir.join("drops.jsonl")).unwrap().lines().count(), 40);
        });
    }

    #[test]
    fn a_writer_that_read_the_ledger_earlier_reads_it_again_when_another_run_changed_it() {
        in_temp(|_| {
            append_drops(&[event("System", 1, 10)], state_at(1)).unwrap();
            let seen = load_drops(false);
            // another run adds an event after this one read the file
            append_drops(&[event("System", 2, 11)], state_at(2)).unwrap();
            let n = append_drops_known(&[event("System", 2, 11), event("System", 3, 12)], seen.known.as_ref(), state_at(3)).unwrap();
            assert_eq!(n, 1, "record 2 was written by the other run and is not written twice");
            // and when nothing changed, what was read is trusted
            let seen = load_drops(false);
            assert_eq!(append_drops_known(&[event("System", 3, 12)], seen.known.as_ref(), state_at(4)).unwrap(), 0);
            assert_eq!(load_drops(false).events.len(), 3);
        });
    }

    #[test]
    fn a_batch_is_written_one_log_after_another_each_in_record_id_order() {
        in_temp(|dir| {
            // the epochs run against the record ids: the newest record id must never be written before an older one of its log
            let batch = [event("System", 9, 100), event("Kernel", 4, 150), event("System", 7, 200), event("System", 8, 50)];
            append_drops(&batch, state_at(1)).unwrap();
            let order: Vec<(String, i64)> = fs::read_to_string(dir.join("drops.jsonl"))
                .unwrap()
                .lines()
                .map(|l| serde_json::from_str::<LedgerEvent>(l).unwrap())
                .map(|e| (e.chan, e.rid))
                .collect();
            assert_eq!(order, [("Kernel".to_string(), 4), ("System".to_string(), 7), ("System".to_string(), 8), ("System".to_string(), 9)]);
        });
    }

    #[test]
    fn a_log_that_started_over_hands_out_old_record_ids_that_are_new_events() {
        in_temp(|_| {
            append_drops(&[event("System", 5, 100)], state_at(1)).unwrap();
            // the log was cleared: record 5 again, three weeks later
            assert_eq!(append_drops(&[event("System", 5, 100), event("System", 5, 1_900_000)], state_at(2)).unwrap(), 1);
            assert_eq!(load_drops(false).events.len(), 2);
        });
    }

    #[test]
    fn repair_moves_unreadable_ledger_lines_aside_keeps_the_rest_in_order_and_deletes_nothing() {
        in_temp(|dir| {
            append_drops(&[event("System", 1, 10), event("System", 2, 11)], state_at(1)).unwrap();
            let mut text = fs::read_to_string(dir.join("drops.jsonl")).unwrap();
            text.push_str("{\"v\":1,\"chan\":\"Sys\n");
            text.push_str("not json at all\n");
            fs::write(dir.join("drops.jsonl"), &text).unwrap();
            let before = load_drops(false);
            assert!(before.warnings[0].contains("2 line(s)") && before.warnings[0].contains("--repair"), "{:?}", before.warnings);
            assert_eq!(repair_drops().unwrap(), (2, 2));
            let after = load_drops(false);
            assert!(after.warnings.is_empty() && after.events.len() == 2, "{:?}", after.warnings);
            let bad = fs::read_to_string(dir.join("drops.bad.jsonl")).unwrap();
            assert!(bad.contains("not json at all") && bad.contains("\"chan\":\"Sys"), "{bad}");
            assert_eq!(repair_drops().unwrap(), (2, 0), "a clean ledger is left as it is");
        });
    }

    #[test]
    fn compaction_keeps_a_copy_of_the_whole_ledger_the_counts_and_the_unreadable_lines() {
        in_temp(|dir| {
            let mut batch: Vec<LedgerEvent> =
                (0..60).map(|n| LedgerEvent { data: vec![r"\Device\Harddisk7\DR12".to_string()], ..event("System", 100 + n, 1_000 + n) }).collect();
            batch.push(event("System", 500, 5_000));
            append_drops(&batch, state_at(1)).unwrap();
            let raw = fs::read_to_string(dir.join("drops.jsonl")).unwrap();
            let mut with_bad = raw.clone();
            with_bad.push_str("junk\n");
            fs::write(dir.join("drops.jsonl"), &with_bad).unwrap();
            let (st, name) = compact_drops("drops.precompact-test.jsonl").unwrap();
            assert_eq!((st.runs, st.collapsed), (1, 58));
            assert_eq!(name, "drops.precompact-test.jsonl");
            assert_eq!(fs::read_to_string(dir.join("drops.precompact-test.jsonl")).unwrap(), with_bad, "the ledger as it was is kept");
            let l = load_drops(false);
            assert_eq!(l.events.len(), 4);
            assert_eq!(l.events.iter().map(|e| e.weight()).sum::<u32>(), 61, "the counts survive");
            assert_eq!(l.warnings.len(), 1, "the unreadable line stays for `--repair` to move");
            // reading the logs again does not bring the collapsed events back
            assert_eq!(append_drops(&batch, state_at(2)).unwrap(), 0);
            assert_eq!(drops::cursors(&l.events, None)["System"].kept_max, 500);
        });
    }

    #[test]
    fn a_second_compaction_writes_its_own_backup_and_keeps_every_line_the_reader_rejects() {
        in_temp(|dir| {
            let run = |from: i64| -> Vec<LedgerEvent> {
                (0..30).map(|n| LedgerEvent { data: vec![r"\Device\Harddisk7\DR12".to_string()], ..event("System", from + n, 1_000 * from + n) }).collect()
            };
            append_drops(&run(100), state_at(1)).unwrap();
            // a backup of the same day is there already, cut short by a run that failed halfway
            fs::write(dir.join("drops.precompact-test.jsonl"), "{\"v\":1,\"chan\":\"Sys").unwrap();
            // lines that are JSON but no event the reader accepts: no log, no record id, no time
            let mut text = fs::read_to_string(dir.join("drops.jsonl")).unwrap();
            let odd = [
                "{\"v\":1,\"chan\":\"\",\"rid\":5,\"epoch\":7}",
                "{\"v\":1,\"chan\":\"System\",\"rid\":0,\"epoch\":9}",
                "{\"v\":1,\"chan\":\"System\",\"rid\":6,\"epoch\":0}",
            ];
            for l in odd {
                text.push_str(l);
                text.push('\n');
            }
            fs::write(dir.join("drops.jsonl"), &text).unwrap();
            let (st, name) = compact_drops("drops.precompact-test.jsonl").unwrap();
            assert_eq!(st.runs, 1);
            assert_eq!(name, "drops.precompact-test-2.jsonl", "an existing backup is never taken as this one");
            assert_eq!(fs::read_to_string(dir.join(&name)).unwrap(), text, "this compaction's backup is the whole ledger as it was");
            assert_eq!(fs::read_to_string(dir.join("drops.precompact-test.jsonl")).unwrap(), "{\"v\":1,\"chan\":\"Sys", "the earlier file is left alone");
            let after = fs::read_to_string(dir.join("drops.jsonl")).unwrap();
            for l in odd {
                assert!(after.lines().any(|x| x == l), "a line the reader rejects stays for `--repair`: {l}\n{after}");
            }
            assert_eq!(load_drops(false).bad_lines, 3);
            // a second compaction of an already compacted ledger with a new run writes a third backup
            append_drops(&run(200), state_at(2)).unwrap();
            let (st, name) = compact_drops("drops.precompact-test.jsonl").unwrap();
            assert_eq!((st.runs, name.as_str()), (1, "drops.precompact-test-3.jsonl"));
            assert!(dir.read_dir().unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().ends_with(".tmp")), "no temporary file is left behind");
        });
    }
}
