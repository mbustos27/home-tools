//! Where the facts come from. Every source returns its data AND whether it could be read: a failure is reported, never turned into "nothing found". Items inside a readable file
//! that cannot be understood are skipped but COUNTED, and the count travels as a warning on the source, so the alerts say what was lost (review finding 1).
//! Phase 2 reads fixtures through the test hooks; the native Windows volume and event-log sources arrive in Phase 3 (docs/PHASE0.md proved they work unelevated).
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use jbod_core::clock::round1;
use jbod_core::doctor::TaskView;
use jbod_core::types::{Events, GuardSet, InventoryEntry, LiveVolume, SourceInfo};
use serde::de::DeserializeOwned;

use crate::proc::run_capture;
use crate::store::read_text;
use crate::{hooks, store};

pub struct Loaded<T> {
    pub data: T,
    pub info: SourceInfo,
}

impl<T: Default> Loaded<T> {
    fn failed(detail: impl Into<String>) -> Self {
        Loaded { data: T::default(), info: SourceInfo::failed(detail) }
    }
    pub fn skipped(why: &str) -> Self {
        Loaded { data: T::default(), info: SourceInfo::skipped(why) }
    }
}

fn ok_with<T>(data: T, detail: impl Into<String>, warnings: Vec<String>) -> Loaded<T> {
    let mut info = SourceInfo::ok(detail);
    info.warnings = warnings;
    Loaded { data, info }
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var(name).ok().filter(|s| !s.is_empty()).map(PathBuf::from)
}

/// Turn JSON values into records. What cannot be turned into one is counted, never silently dropped.
pub fn parse_items<T: DeserializeOwned>(items: Vec<serde_json::Value>, what: &str) -> (Vec<T>, Vec<String>) {
    let mut out = Vec::new();
    let (mut not_objects, mut bad) = (0usize, 0usize);
    let mut first_error = String::new();
    for v in items {
        if !v.is_object() {
            not_objects += 1;
            continue;
        }
        match serde_json::from_value::<T>(v) {
            Ok(t) => out.push(t),
            Err(e) => {
                bad += 1;
                if first_error.is_empty() {
                    first_error = e.to_string();
                }
            }
        }
    }
    let mut warnings = Vec::new();
    if bad > 0 {
        warnings.push(format!("{bad} {what} item(s) could not be understood and were left out (first problem: {first_error})"));
    }
    if not_objects > 0 {
        warnings.push(format!("{not_objects} {what} item(s) were not records and were ignored"));
    }
    (out, warnings)
}

/// A JSON file holding one object or a list of objects. The records come back with warnings about anything that was skipped.
fn read_list<T: DeserializeOwned>(path: &Path, what: &str) -> Result<(Vec<T>, Vec<String>), String> {
    let text = read_text(path).map_err(|e| e.to_string())?;
    let value: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let items = match value {
        serde_json::Value::Array(a) => a,
        obj @ serde_json::Value::Object(_) => vec![obj],
        other => return Err(format!("expected a list or an object, found {other}")),
    };
    Ok(parse_items(items, what))
}

pub fn inventory_path() -> PathBuf {
    env_path(hooks::INVENTORY)
        .unwrap_or_else(|| PathBuf::from(std::env::var("USERPROFILE").unwrap_or_default()).join(".jbod-suite").join("inventory.json"))
}

pub fn load_inventory() -> Loaded<Vec<InventoryEntry>> {
    let path = inventory_path();
    match read_list::<InventoryEntry>(&path, "inventory") {
        Ok((data, warnings)) => {
            let age = std::fs::metadata(&path).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).map(|d| round1(d.as_secs_f64() / 3600.0));
            let mut l = ok_with(data, path.display().to_string(), warnings);
            l.info.age_hours = age;
            l
        }
        Err(e) => Loaded::failed(format!("drive inventory not readable ({}): {e}", path.display())),
    }
}

pub fn load_live() -> Loaded<Vec<LiveVolume>> {
    match env_path(hooks::LIVE_FILE) {
        Some(p) => match read_list::<LiveVolume>(&p, "volume") {
            Ok((data, warnings)) => ok_with(data, p.display().to_string(), warnings),
            Err(e) => Loaded::failed(format!("live volume query failed: {e}")),
        },
        None => {
            let (volumes, warnings) = crate::native::live_volumes();
            if volumes.is_empty() && !warnings.is_empty() {
                return Loaded::failed(format!("live volume query failed: {}", warnings.join("; ")));
            }
            ok_with(volumes, "Windows (volumes, disks, BitLocker)".to_string(), warnings)
        }
    }
}

#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct RawEvent {
    #[serde(rename = "Provider", deserialize_with = "jbod_core::lenient::string_default")]
    provider: String,
    #[serde(rename = "Id", deserialize_with = "jbod_core::lenient::i64_opt")]
    id: Option<i64>,
    #[serde(rename = "Time", deserialize_with = "jbod_core::lenient::string_default")]
    time: String,
}

pub fn load_events(hours: u32) -> Loaded<Events> {
    let empty = Events { since_hours: hours, ..Default::default() };
    let Some(p) = env_path(hooks::EVENTS_FILE) else {
        return match crate::native::events_bounded(hours) {
            Ok(events) => Loaded { data: events, info: SourceInfo::ok("Windows System log") },
            Err(e) => Loaded { data: empty, info: SourceInfo::failed(format!("event log not read: {e}")) },
        };
    };
    match read_list::<RawEvent>(&p, "event") {
        Ok((list, mut warnings)) => {
            let mut e = empty;
            let mut no_id = 0;
            for ev in list {
                let Some(id) = ev.id else {
                    no_id += 1;
                    continue;
                };
                let key = format!("{} {id}", ev.provider);
                *e.counts.entry(key.clone()).or_default() += 1;
                let last = e.last.entry(key).or_default();
                if ev.time > *last {
                    *last = ev.time;
                }
                e.total += 1;
            }
            if no_id > 0 {
                warnings.push(format!("{no_id} event(s) had no usable id and were not counted"));
            }
            ok_with(e, p.display().to_string(), warnings)
        }
        Err(err) => Loaded { data: empty, info: SourceInfo::failed(format!("event log not read: {err}")) },
    }
}

#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct RawLedgerEvent {
    #[serde(rename = "Chan", deserialize_with = "jbod_core::lenient::string_default")]
    chan: String,
    #[serde(rename = "Rid", deserialize_with = "jbod_core::lenient::i64_opt")]
    rid: Option<i64>,
    #[serde(rename = "Provider", deserialize_with = "jbod_core::lenient::string_default")]
    provider: String,
    #[serde(rename = "Id", deserialize_with = "jbod_core::lenient::i64_opt")]
    id: Option<i64>,
    #[serde(rename = "Time", deserialize_with = "jbod_core::lenient::string_default")]
    time: String,
    #[serde(rename = "Epoch", deserialize_with = "jbod_core::lenient::i64_opt")]
    epoch: Option<i64>,
    #[serde(rename = "Data", deserialize_with = "jbod_core::lenient::strings")]
    data: Vec<String>,
}

/// The storage events the drop ledger keeps that are newer than each log's cursor (record id), read from the Windows logs, or from `JBOD_DROPS_FILE` in tests (a list that stands for the whole of each
/// log: the oldest and newest record id in it are what the log "holds"). An Err means the System log could not be read at all: the caller reports the drop history as unavailable, never as empty.
pub fn capture_drop_events(
    cursors: &std::collections::BTreeMap<String, jbod_core::drops::Cursor>,
    query_current: bool,
    now: i64,
    stamp: &str,
) -> Result<crate::native::Capture, String> {
    use jbod_core::drops::{self, Bounds, ChannelNote, GapNote, LedgerEvent};
    let Some(p) = env_path(hooks::DROPS_FILE) else {
        return crate::native::capture_bounded(cursors, query_current, now, stamp);
    };
    let (list, _warnings) = read_list::<RawLedgerEvent>(&p, "drop event").map_err(|e| format!("drop events not read: {e}"))?;
    let mut out = crate::native::Capture::default();
    let mut by_chan: std::collections::BTreeMap<String, Vec<RawLedgerEvent>> = std::collections::BTreeMap::new();
    for chan in [drops::CHAN_SYSTEM, drops::CHAN_PNP_CONFIG, drops::CHAN_PNP_DEVICES] {
        by_chan.entry(chan.to_string()).or_default();
    }
    let mut no_rid: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for r in list {
        let chan = if r.chan.is_empty() { drops::CHAN_SYSTEM.to_string() } else { r.chan.clone() };
        if r.rid.is_none() {
            *no_rid.entry(chan).or_default() += 1;
        } else {
            by_chan.entry(chan).or_default().push(r);
        }
    }
    let blind = std::env::var(hooks::DROPS_BLIND).unwrap_or_default();
    for (chan, rows) in by_chan {
        if chan == blind {
            out.channels.push(ChannelNote::new(&chan, "unavailable", "access was refused (test)"));
            continue;
        }
        let rids: Vec<i64> = rows.iter().filter_map(|r| r.rid).collect();
        let bounds = rids.iter().min().zip(rids.iter().max()).map(|(a, b)| Bounds { oldest: *a, newest: *b });
        let plan = drops::plan_read(&chan, cursors.get(&chan), bounds, query_current, now, stamp);
        out.notes.extend(plan.note);
        let mut kept = 0usize;
        for r in rows {
            let Some(rid) = r.rid else { continue };
            if plan.after.is_some_and(|a| rid <= a) {
                continue;
            }
            let epoch = r.epoch.or_else(|| jbod_core::clock::parse_local(&r.time));
            match (r.id, epoch) {
                (Some(id), Some(epoch)) => {
                    if !drops::keeps(&r.provider, id as u32, &r.data) {
                        continue;
                    }
                    kept += 1;
                    out.events.push(LedgerEvent {
                        v: 1,
                        chan: chan.clone(),
                        rid,
                        epoch,
                        t: r.time,
                        provider: r.provider,
                        id: id as u32,
                        data: r.data,
                        ..Default::default()
                    });
                }
                _ => out.events.push(LedgerEvent::unparsed(&chan, rid, now, stamp, "the record has no usable event id or time")),
            }
        }
        let mut note = ChannelNote::new(&chan, "read", if rids.is_empty() { "fixture, the log holds no events" } else { "fixture" });
        if let Some(b) = bounds {
            (note.oldest_rid, note.newest_rid) = (b.oldest, b.newest);
        }
        let skipped = no_rid.get(&chan).copied().unwrap_or(0);
        if skipped > 0 {
            out.notes.push(GapNote {
                chan: chan.clone(),
                at_epoch: now,
                at: stamp.to_string(),
                kind: "skipped".to_string(),
                detail: format!("{skipped} event(s) could not be rendered at all and have no record id to keep; the next read starts before them"),
            });
            note.newest_rid = cursors.get(&chan).map(|c| c.have()).unwrap_or(0);
        }
        let _ = kept;
        out.channels.push(note);
    }
    out.events.sort_by(|a, b| (&a.chan, a.rid).cmp(&(&b.chan, b.rid)));
    let oldest = std::env::var(hooks::LOG_OLDEST).ok().and_then(|t| jbod_core::clock::parse_local(&t).map(|e| (e, t)));
    let first = out.events.iter().filter(|e| e.kind() != Some(drops::Kind::Unparsed)).min_by_key(|e| e.epoch).map(|e| (e.epoch, e.t.clone()));
    if let Some((e, t)) = oldest.or(first) {
        (out.log_oldest_epoch, out.log_oldest_at) = (Some(e), t);
    }
    Ok(out)
}

fn guard_script() -> PathBuf {
    env_path(hooks::GUARD)
        .unwrap_or_else(|| PathBuf::from(std::env::var("USERPROFILE").unwrap_or_default()).join(".jbod-suite").join("guard.py"))
}

/// Copy Guardian's per-set verdicts (`guard.py check --json`). Its exit code 1 only means something needs attention; the JSON is still valid, and any text before it is cut away.
pub fn load_guard() -> Loaded<Vec<GuardSet>> {
    if let Some(p) = env_path(hooks::GUARD_FILE) {
        return match read_list::<GuardSet>(&p, "protected-set") {
            Ok((data, warnings)) => ok_with(data, p.display().to_string(), warnings),
            Err(e) => Loaded::failed(format!("Copy Guardian could not be read: {e}")),
        };
    }
    let script = guard_script();
    if !script.exists() {
        return Loaded::failed(format!("Copy Guardian not found at {}", script.display()));
    }
    let mut cmd = Command::new("python");
    cmd.arg(&script).args(["check", "--json"]);
    let out = match run_capture(cmd, Duration::from_secs(300)) {
        Ok(o) => o,
        Err(e) => return Loaded::failed(format!("Copy Guardian could not be read: {e}")),
    };
    if out.timed_out {
        return Loaded::failed("Copy Guardian could not be read: it did not answer within 300 seconds");
    }
    let Some(start) = out.stdout.find('[') else {
        let why = out.stderr.lines().last().or_else(|| out.stdout.lines().last()).unwrap_or("nothing");
        return Loaded::failed(format!("Copy Guardian printed no result: {why}"));
    };
    match serde_json::from_str::<Vec<serde_json::Value>>(&out.stdout[start..]) {
        Ok(items) => {
            let (data, warnings) = parse_items(items, "protected-set");
            ok_with(data, script.display().to_string(), warnings)
        }
        Err(e) => Loaded::failed(format!("Copy Guardian could not be read: {e}")),
    }
}

/// The stamp the suite writes into history lines for "now".
pub fn stamp(now_local: i64) -> String {
    jbod_core::clock::format_local(now_local)
}

pub fn state_home() -> PathBuf {
    store::home()
}

/// Where smartctl is, if it is installed: the test hook, then PATH, then the usual install folder.
pub fn find_smartctl() -> Option<PathBuf> {
    if let Ok(hooked) = std::env::var(hooks::SMARTCTL) {
        let p = PathBuf::from(hooked);
        return p.is_file().then_some(p);
    }
    let on_path = std::env::var_os("PATH").into_iter().flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>());
    on_path.chain(std::iter::once(PathBuf::from(r"C:\Program Files\smartmontools\bin"))).map(|d| d.join("smartctl.exe")).find(|p| p.is_file())
}

/// Ask the scheduler about one task (read-only, no elevation). "Not there" and "could not ask" are different answers.
pub fn query_task(name: &str) -> TaskView {
    if let Some(p) = env_path(hooks::SCHTASKS_FILE) {
        return match std::fs::read_to_string(&p) {
            Ok(text) => jbod_core::doctor::pick_task_block(&text, name).map_or(TaskView::NotFound, |b| jbod_core::doctor::parse_task_answer(&b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => TaskView::NotFound,
            Err(e) => TaskView::Failed(e.to_string()),
        };
    }
    let mut cmd = Command::new("schtasks");
    cmd.args(["/query", "/tn", name, "/fo", "LIST", "/v"]);
    match run_capture(cmd, Duration::from_secs(15)) {
        Ok(c) if c.timed_out => TaskView::Failed("schtasks did not answer within 15 s".to_string()),
        Ok(c) if c.code == Some(0) => jbod_core::doctor::parse_task_answer(&c.stdout),
        Ok(c) => {
            let said = format!("{}{}", c.stdout, c.stderr);
            if said.to_lowercase().contains("cannot find the file specified") {
                TaskView::NotFound
            } else {
                TaskView::Failed(said.lines().find(|l| !l.trim().is_empty()).unwrap_or("schtasks failed").trim().to_string())
            }
        }
        Err(e) => TaskView::Failed(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn with_env<T>(pairs: &[(&str, &Path)], f: impl FnOnce() -> T) -> T {
        static GATE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _g = GATE.lock().unwrap_or_else(|e| e.into_inner());
        for (k, v) in pairs {
            unsafe { std::env::set_var(k, v) };
        }
        let r = f();
        for (k, _) in pairs {
            unsafe { std::env::remove_var(k) };
        }
        r
    }

    #[test]
    fn a_missing_inventory_is_reported_not_treated_as_empty_and_fine() {
        let dir = tempfile::tempdir().unwrap();
        let l = with_env(&[(hooks::INVENTORY, &dir.path().join("nope.json"))], load_inventory);
        assert!(!l.info.ok && l.data.is_empty());
    }

    #[test]
    fn the_inventory_may_be_a_single_object_and_may_carry_a_bom() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("inv.json");
        fs::write(&p, b"\xEF\xBB\xBF{\"Serial\": \"S1\", \"Name\": \"A\", \"SizeGB\": 931}").unwrap();
        let l = with_env(&[(hooks::INVENTORY, &p)], load_inventory);
        assert!(l.info.ok);
        assert_eq!((l.data.len(), l.data[0].size_gb), (1, Some(931.0)), "an integer in the file reads as a float");
    }

    #[test]
    fn non_object_items_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("g.json");
        fs::write(&p, "[{\"name\": \"A\", \"tier\": 1, \"status\": \"OK\"}, \"junk\", 3]").unwrap();
        let l = with_env(&[(hooks::GUARD_FILE, &p)], load_guard);
        assert_eq!((l.data.len(), l.info.ok), (1, true));
    }

    #[test]
    fn finding_1_wrongly_typed_fields_keep_the_record_and_items_that_are_not_records_are_counted() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("g.json");
        fs::write(&p, r#"[{"name": "A", "tier": "1", "status": "DIVERGED", "problems": null}, "junk", 3, null]"#).unwrap();
        let l = with_env(&[(hooks::GUARD_FILE, &p)], load_guard);
        assert_eq!(l.data.len(), 1);
        assert_eq!((l.data[0].tier, l.data[0].problems.len()), (Some(1), 0), "tier written as a string still reads");
        assert!(l.info.ok);
        assert_eq!(l.info.warnings.len(), 1, "{:?}", l.info.warnings);
        assert!(l.info.warnings[0].contains("3 protected-set item(s) were not records"), "{:?}", l.info.warnings);
    }

    #[test]
    fn finding_1_an_inventory_with_empty_strings_for_numbers_keeps_every_entry() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("inv.json");
        let one = |n: u32| format!(r#"{{"Serial": "S{n}", "Name": "D{n}", "UsedGB": "", "FreeGB": "", "SizeGB": 931.5}}"#);
        fs::write(&p, format!("[{}]", (0..14).map(one).collect::<Vec<_>>().join(","))).unwrap();
        let l = with_env(&[(hooks::INVENTORY, &p)], load_inventory);
        assert_eq!(l.data.len(), 14, "all 14 entries, as in the real inventory");
        assert!(l.info.warnings.is_empty());
    }

    #[test]
    fn events_without_a_usable_id_are_counted_not_dropped_silently() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("ev.json");
        fs::write(&p, r#"[{"Provider":"disk","Id":153,"Time":"t"},{"Provider":"disk","Id":"abc","Time":"t"},{"Provider":"disk","Time":"t"}]"#).unwrap();
        let l = with_env(&[(hooks::EVENTS_FILE, &p)], || load_events(24));
        assert_eq!((l.data.counts["disk 153"], l.data.total), (1, 1));
        assert!(l.info.warnings.iter().any(|w| w.contains("2 event(s) had no usable id")), "{:?}", l.info.warnings);
    }

    #[test]
    fn events_are_counted_by_provider_and_id_with_the_latest_time() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("ev.json");
        fs::write(&p, r#"[{"Provider":"disk","Id":153,"Time":"2026-10-27T01:00:00"},{"Provider":"disk","Id":153,"Time":"2026-10-27T02:00:00"},{"Provider":"disk","Id":158,"Time":"2026-10-27T03:00:00"}]"#).unwrap();
        let l = with_env(&[(hooks::EVENTS_FILE, &p)], || load_events(24));
        assert_eq!((l.data.counts["disk 153"], l.data.counts["disk 158"], l.data.last["disk 153"].as_str(), l.data.total), (2, 1, "2026-10-27T02:00:00", 3));
    }

    #[test]
    fn a_damaged_events_file_is_a_reported_failure_not_zero_events() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("ev.json");
        fs::write(&p, "{not json").unwrap();
        let l = with_env(&[(hooks::EVENTS_FILE, &p)], || load_events(24));
        assert!(!l.info.ok && l.data.counts.is_empty());
    }

    #[test]
    fn the_live_hook_replaces_the_windows_query() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("live.json");
        fs::write(&p, r#"[{"Letter":"R","SizeGB":931.5,"FreeGB":800,"BitLocker":2}]"#).unwrap();
        let l = with_env(&[(hooks::LIVE_FILE, &p)], load_live);
        assert_eq!((l.data[0].letter.as_str(), l.data[0].bitlocker, l.info.ok), ("R", Some(2), true));
    }

    #[test]
    fn the_hooks_still_win_over_the_native_sources() {
        let dir = tempfile::tempdir().unwrap();
        let live = dir.path().join("live.json");
        std::fs::write(&live, r#"[{"Letter": "Q", "SizeGB": 5.0}]"#).unwrap();
        let l = with_env(&[(hooks::LIVE_FILE, live.as_path())], load_live);
        assert!(l.info.ok && l.data.len() == 1 && l.data[0].letter == "Q", "{:?}", l.info);
        let events = dir.path().join("ev.json");
        std::fs::write(&events, "[]").unwrap();
        let e = with_env(&[(hooks::EVENTS_FILE, events.as_path())], || load_events(24));
        assert!(e.info.ok && e.data.total == 0 && e.info.detail.contains("ev.json"), "{:?}", e.info);
    }

    fn cur(kept_max: i64, read_through: i64) -> jbod_core::drops::Cursor {
        jbod_core::drops::Cursor { kept_max, read_through }
    }

    fn capture(p: &Path, cursors: &std::collections::BTreeMap<String, jbod_core::drops::Cursor>, current: bool) -> Result<crate::native::Capture, String> {
        with_env(&[(hooks::DROPS_FILE, p)], || capture_drop_events(cursors, current, 5_000, "2026-11-12T16:00:00"))
    }

    #[test]
    fn the_drop_capture_hook_reads_a_file_applies_the_cursors_and_keeps_only_what_means_something() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("d.json");
        fs::write(
            &p,
            r#"[{"Rid":5,"Provider":"disk","Id":153,"Time":"2026-11-10T19:57:00","Data":["\\Device\\Harddisk3\\DR3"]},
                {"Rid":6,"Provider":"disk","Id":153,"Time":"2026-11-10T19:58:00"},
                {"Rid":7,"Provider":"disk","Id":999,"Time":"2026-11-10T19:59:00"},
                {"Chan":"Microsoft-Windows-Kernel-PnP/Device Management","Rid":6,"Provider":"Microsoft-Windows-Kernel-PnP","Id":1010,"Time":"2026-11-10T19:59:30","Data":["SWD\\x"]},
                {"Rid":"x","Provider":"disk","Id":153,"Time":"t"}]"#,
        )
        .unwrap();
        let cursors = std::collections::BTreeMap::from([("System".to_string(), cur(5, 5))]);
        let c = capture(&p, &cursors, true).unwrap();
        let rids: Vec<(String, i64)> = c.events.iter().map(|e| (e.chan.clone(), e.rid)).collect();
        assert_eq!(rids, [("System".to_string(), 6)], "rid 5 is at the cursor, id 999 means nothing, a software device is not kept");
        assert_eq!(c.channels.len(), 3);
        assert!(c.channels.iter().all(|c| c.state == "read"));
        assert_eq!(c.log_oldest_at, "2026-11-10T19:58:00");
        let system = c.channels.iter().find(|c| c.name == "System").unwrap();
        // the record with no usable record id is counted, never dropped silently, and reading is not moved past it: the next read starts at the cursor it had
        assert!(c.notes.iter().any(|n| n.kind == "skipped" && n.detail.contains("1 event(s) could not be rendered")), "{:?}", c.notes);
        assert_eq!((system.oldest_rid, system.newest_rid), (5, 5), "read through the cursor it had, not the newest record of the log");
    }

    #[test]
    fn a_record_with_an_id_but_no_usable_event_is_kept_as_an_unparsed_line() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("d.json");
        fs::write(&p, r#"[{"Rid":9,"Provider":"disk","Time":"2026-11-10T19:57:00"},{"Rid":10,"Provider":"disk","Id":153,"Time":"2026-11-10T19:58:00"}]"#)
            .unwrap();
        let c = capture(&p, &Default::default(), true).unwrap();
        let kinds: Vec<(i64, Option<jbod_core::drops::Kind>)> = c.events.iter().map(|e| (e.rid, e.kind())).collect();
        assert_eq!(
            kinds,
            [(9, Some(jbod_core::drops::Kind::Unparsed)), (10, Some(jbod_core::drops::Kind::Retry))],
            "in record id order, the unread one kept by its id"
        );
    }

    #[test]
    fn a_log_that_was_cleared_is_read_again_from_the_start_and_the_reset_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("d.json");
        // the ledger had read through record 900 and the log now holds records 1 to 3
        fs::write(
            &p,
            r#"[{"Rid":2,"Provider":"disk","Id":153,"Time":"2026-11-12T10:00:00"},{"Rid":3,"Provider":"disk","Id":153,"Time":"2026-11-12T10:01:00"}]"#,
        )
        .unwrap();
        let cursors = std::collections::BTreeMap::from([("System".to_string(), cur(850, 900))]);
        let c = capture(&p, &cursors, true).unwrap();
        assert_eq!(c.events.len(), 2, "the reused record ids are read, not discarded as old");
        let n = c.notes.iter().find(|n| n.kind == "reset" && n.chan == "System").expect("the reset is said");
        assert!(n.detail.contains("cleared"), "{}", n.detail);
    }

    #[test]
    fn a_log_with_nothing_in_it_that_was_read_before_is_a_reset_and_one_never_read_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("d.json");
        fs::write(&p, "[]").unwrap();
        let none = capture(&p, &Default::default(), true).unwrap();
        assert!(none.notes.is_empty() && none.events.is_empty(), "an empty log is not an error and not a reset: {:?}", none.notes);
        assert!(none.channels.iter().all(|c| c.state == "read" && c.detail.contains("no events")));
        let cursors = std::collections::BTreeMap::from([(jbod_core::drops::CHAN_PNP_CONFIG.to_string(), cur(0, 40))]);
        let was = capture(&p, &cursors, true).unwrap();
        assert!(was.notes.iter().any(|n| n.kind == "reset" && n.chan == jbod_core::drops::CHAN_PNP_CONFIG), "{:?}", was.notes);
    }

    #[test]
    fn a_log_whose_oldest_record_is_past_the_last_one_read_is_a_gap_in_every_log() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("d.json");
        fs::write(
            &p,
            r#"[{"Rid":300,"Provider":"disk","Id":153,"Time":"2026-11-12T10:00:00"},
                {"Chan":"Microsoft-Windows-Kernel-PnP/Device Management","Rid":80,"Provider":"Microsoft-Windows-Kernel-PnP","Id":1010,"Time":"2026-11-12T10:00:00","Data":["USB\\VID_1DA0&PID_2188\\x"]}]"#,
        )
        .unwrap();
        let cursors = std::collections::BTreeMap::from([("System".to_string(), cur(100, 120)), (jbod_core::drops::CHAN_PNP_DEVICES.to_string(), cur(10, 20))]);
        let c = capture(&p, &cursors, true).unwrap();
        let mut gaps: Vec<&str> = c.notes.iter().filter(|n| n.kind == "gap").map(|n| n.chan.as_str()).collect();
        gaps.sort_unstable();
        assert_eq!(gaps, [jbod_core::drops::CHAN_PNP_DEVICES, "System"]);
    }

    #[test]
    fn the_drop_capture_hook_can_make_a_channel_unreadable_and_a_missing_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("d.json");
        fs::write(&p, "[]").unwrap();
        let c =
            with_env(&[(hooks::DROPS_FILE, &p), (hooks::DROPS_BLIND, Path::new("System"))], || capture_drop_events(&Default::default(), true, 1, "t")).unwrap();
        let system = c.channels.iter().find(|c| c.name == "System").unwrap();
        assert_eq!(system.state, "unavailable");
        assert!(c.channels.iter().filter(|c| c.name != "System").all(|c| c.state == "read"), "one refused log does not hide the others");
        let gone = dir.path().join("nope.json");
        assert!(capture(&gone, &Default::default(), true).is_err(), "a log that cannot be read is an error, never an empty capture");
    }
}
