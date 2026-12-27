//! The fleet model: join the drive inventory, Windows' live view, storage events and Copy Guardian into one list of drives with a verdict each.
//! Pure functions over plain data. This is the Python suite's `model.py` with the independent review's findings applied (see docs/MIGRATION.md for each difference).
use std::collections::{BTreeMap, BTreeSet};

use crate::clock::{age_hours, format_local, parse_local, round1};
use crate::messages;
use crate::summary::parse_summary;
use crate::types::*;

/// Verdicts that can be reached by findings, worst last. OFFLINE, NOT CONNECTED and UNKNOWN are set apart.
pub const VERDICTS: [&str; 6] = ["OK", "STALE", "WARN", "WATCH", "FAILING", "ALERT"];
pub const BAD_BLOCK_KEYS: [&str; 5] = ["realloc", "pending", "uncorrectable", "runtime_bad_blocks", "media_errors"];
/// Counters whose growth is a finding. `cmd_resets` and `hw_resets` are the link counters (smartctl -x "Resets Between Cmd Acceptance and Completion" and "Number of Hardware Resets"): the drive
/// inventory does not carry them yet (docs/MIGRATION.md D45 says what would have to export them); when it does they are recorded in history and their growth is reported like a CRC rise.
pub const RISING_KEYS: [&str; 9] =
    ["realloc", "pending", "uncorrectable", "runtime_bad_blocks", "media_errors", "crc", "reserve_used", "cmd_resets", "hw_resets"];
/// A summary that yields none of these keys is a format the suite does not understand (finding 7).
pub const KNOWN_KEYS: [&str; 15] = [
    "realloc",
    "realloc_events",
    "pending",
    "uncorrectable",
    "reserve_used",
    "runtime_bad_blocks",
    "crc",
    "hours",
    "media_errors",
    "spare",
    "used",
    "temp",
    "cmd_resets",
    "hw_resets",
    "power_cycles",
];
pub const NEEDS_ATTENTION: [&str; 7] = ["DIVERGED", "MISSING", "SAME DRIVE", "NEEDS COPY", "NOT VERIFIED", "UNKNOWN DRIVE", "STALE"];
/// Event keys ("provider id") that are trouble. Not here, on purpose: `Microsoft-Windows-Ntfs 98` ("Volume X is healthy", about 16 a day) and `disk 158` (duplicate disk
/// identifiers, logged at every boot with these USB bridges and so far harmless): both are shown in the events line, neither raises an alert (docs/PHASE0.md).
pub const STORAGE_TROUBLE: [&str; 12] = [
    "disk 7",
    "disk 11",
    "disk 51",
    "disk 153",
    "disk 154",
    "disk 157",
    "UASPStor 129",
    "storahci 129",
    "stornvme 129",
    "Ntfs 55",
    "Microsoft-Windows-Ntfs 55",
    "Microsoft-Windows-Ntfs 140",
];
/// The serial every USB bridge reports. Never an identity.
pub const SHARED_BRIDGE_SERIALS: [&str; 1] = ["0000000012AB"];
/// A drive's live volumes must add up to at least this share of the disk the inventory describes, or it is a different disk (finding 2).
const MIN_SIZE_SHARE: f64 = 0.6;

fn text(o: &Option<String>) -> &str {
    o.as_deref().unwrap_or("")
}

/// Drive letters named in an inventory "Volumes" text such as "E: System Reserved, L: Backup HDD".
pub fn letters_of(volumes: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (i, seg) in volumes.split(',').enumerate() {
        let seg = if i == 0 { seg } else { seg.trim_start() };
        let mut chars = seg.chars();
        if let (Some(c), Some(':')) = (chars.next(), chars.next())
            && c.is_ascii_alphabetic()
        {
            out.push(c.to_ascii_uppercase().to_string());
        }
    }
    out
}

pub fn kind_of(e: &InventoryEntry, letters: &[String]) -> &'static str {
    if letters.iter().any(|l| l == "C") {
        return "boot";
    }
    let t = text(&e.kind).to_uppercase();
    if t.contains("SSD") || t.contains("NVME") { "ssd" } else { "hdd" }
}

/// The raw shell-property integer to a word. Only 1 (on) and 2 (off) have been seen; everything else, and a failed read, is "unknown", never "off".
pub fn bitlocker_state(code: Option<i64>) -> &'static str {
    match code {
        Some(1) => "on",
        Some(2) => "off",
        _ => "unknown",
    }
}

fn norm_model(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase()
}

/// Is the live volume set plausibly the disk the inventory entry describes? Err carries the reason (finding 2: a USB stick on E: is not the Backup HDD's E:).
pub fn check_identity(e: &InventoryEntry, vols: &[&LiveVolume]) -> Result<(), String> {
    let inv_model = norm_model(text(&e.model));
    for v in vols {
        let live_model = norm_model(text(&v.model));
        if !inv_model.is_empty() && !live_model.is_empty() && inv_model != live_model && !inv_model.contains(&live_model) && !live_model.contains(&inv_model) {
            return Err(format!("it is a {:?}, not a {:?}", text(&v.model), text(&e.model)));
        }
    }
    let numbers: BTreeSet<i64> = vols.iter().filter_map(|v| v.disk_number).collect();
    if numbers.len() > 1 {
        return Err("its volumes are on different disks".to_string());
    }
    if let Some(size) = e.size_gb.filter(|s| *s > 0.0)
        && vols.iter().all(|v| v.size_gb.is_some())
    {
        let live: f64 = vols.iter().map(|v| v.size_gb.unwrap_or(0.0)).sum();
        if live < size * MIN_SIZE_SHARE {
            return Err(format!("its volumes add up to {live:.0} GB but the drive is {size:.0} GB"));
        }
    }
    Ok(())
}

fn key_of(serial: &str, model: &str, size_gb: Option<f64>, disk_ids: &[String]) -> String {
    let mut key = format!("{serial}|{}|{}", norm_model(model), size_gb.map(|s| s.round() as i64).unwrap_or(0));
    if !disk_ids.is_empty() {
        let mut ids: Vec<&str> = disk_ids.iter().map(String::as_str).collect();
        ids.sort_unstable();
        key.push('|');
        key.push_str(&ids.join("+"));
    }
    key
}

/// A key for the drive that does not rely on the serial alone (four drives share the bridge serial): serial, model, size, and the disk's own signature or GUID when the inventory has it.
pub fn identity_key(e: &InventoryEntry) -> String {
    key_of(text(&e.serial), text(&e.model), e.size_gb, &e.disk_ids)
}

/// The same key without the disk ids: what an earlier version of this tool wrote.
fn legacy_key(e: &InventoryEntry) -> String {
    key_of(text(&e.serial), text(&e.model), e.size_gb, &[])
}

/// Where a setting for one drive is filed, and the other places an older entry for the same drive may be hiding.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyChoice {
    /// The key to write: the plain serial when it is unique (compatible with older files), the identity key when the serial is shared.
    pub key: String,
    /// Other keys that would also match this drive. A writer must fold them into `key` and remove them, or an old entry keeps overriding the new one (finding 5).
    pub others: Vec<String>,
}

/// None, with the reason, when a setting cannot safely be attached to this drive: no serial of its own, or two drives look exactly alike.
pub fn config_key(fleet: &Fleet, d: &Drive) -> Result<KeyChoice, String> {
    if d.serial.is_empty() {
        return Err(format!("{} has no serial of its own to attach a setting to", d.name));
    }
    if fleet.drives.iter().filter(|x| x.identity == d.identity).count() > 1 {
        return Err(format!(
            "{} looks exactly like another drive (same serial, model, size and disk id), so a setting cannot be filed under one of them",
            d.name
        ));
    }
    let legacy = d.identity.splitn(4, '|').take(3).collect::<Vec<_>>().join("|");
    let shared = SHARED_BRIDGE_SERIALS.contains(&d.serial.as_str()) || fleet.drives.iter().filter(|x| x.serial == d.serial).count() > 1;
    let (key, mut others) = if shared { (d.identity.clone(), vec![d.serial.clone(), legacy]) } else { (d.serial.clone(), vec![d.identity.clone(), legacy]) };
    others.retain(|o| *o != key);
    others.dedup();
    Ok(KeyChoice { key, others })
}

/// Whether more than one drive could claim this drive's serial.
pub fn serial_is_shared(fleet: &Fleet, d: &Drive) -> bool {
    SHARED_BRIDGE_SERIALS.contains(&d.serial.as_str()) || fleet.drives.iter().filter(|x| x.serial == d.serial).count() > 1
}

/// The history lines that belong to ONE drive: by identity when the line carries it, otherwise by serial, and for a shared serial also by name.
pub fn records_for<'a>(hist: &'a BTreeMap<String, Vec<HistoryRecord>>, serial: &str, identity: &str, name: &str, shared: bool) -> Vec<&'a HistoryRecord> {
    hist.get(serial).map(|v| v.iter().filter(|r| if r.id.is_empty() { !shared || r.name == name } else { r.id == identity }).collect()).unwrap_or_default()
}

/// Serials that appear on more than one inventory entry, plus the known shared bridge serial: a setting or history line must not be attached to those by serial alone.
pub fn ambiguous_serials(inv: &[InventoryEntry]) -> BTreeSet<String> {
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    for e in inv {
        let s = text(&e.serial);
        if !s.is_empty() {
            *seen.entry(s).or_default() += 1;
        }
    }
    let mut out: BTreeSet<String> = seen.into_iter().filter(|(_, n)| *n > 1).map(|(s, _)| s.to_string()).collect();
    out.extend(SHARED_BRIDGE_SERIALS.iter().map(|s| s.to_string()));
    out
}

/// The user's statement about this drive: by identity key first, then by the older key form, then by plain serial when the serial is not ambiguous.
pub fn drive_cfg<'a>(cfg: &'a Config, e: &InventoryEntry, ambiguous: &BTreeSet<String>) -> Option<&'a DriveCfg> {
    cfg.drives.get(&identity_key(e)).or_else(|| cfg.drives.get(&legacy_key(e))).or_else(|| {
        let s = text(&e.serial);
        if s.is_empty() || ambiguous.contains(s) { None } else { cfg.drives.get(s) }
    })
}

fn worse(a: &'static str, b: &'static str) -> &'static str {
    let rank = |v: &str| VERDICTS.iter().position(|x| *x == v).unwrap_or(0);
    if rank(b) > rank(a) { b } else { a }
}

fn finding(findings: &mut Vec<Finding>, level: &str, code: Code, subject: &str, text: impl Into<String>) {
    findings.push(Finding::new(level, code, subject, text, Detail::default()));
}

fn finding_with(findings: &mut Vec<Finding>, level: &str, code: Code, subject: &str, text: impl Into<String>, detail: Detail) {
    findings.push(Finding::new(level, code, subject, text, detail));
}

fn counters_of(rec: &HistoryRecord) -> BTreeMap<String, i64> {
    if rec.counters.is_empty() { parse_summary(&rec.summary) } else { rec.counters.clone() }
}

/// What each counter is compared with: its LOWEST value among the plausible readings of the last `riseWindowDays` (the inventory's previous reading and every history line), so a rise
/// keeps alerting after a second SMART reading has made the inventory's previous reading equal the new one (finding 6).
/// A reading is implausible, and ignored, when its power-on hours could not belong to this drive: more hours than now, or hours that grew by more than the time that passed
/// (the real inventory's previous reading for H: carries 314 hours against 16,512 a minute later: another drive's record).
struct Baseline {
    values: BTreeMap<String, (i64, String)>,
    previous_summary: String,
    previous_date: String,
    ignored_previous: Option<String>,
}

struct Reading {
    when: Option<i64>,
    date: String,
    summary: String,
    counters: BTreeMap<String, i64>,
}

fn plausible(was: &Reading, counters: &BTreeMap<String, i64>, cur_when: Option<i64>) -> bool {
    let (Some(p), Some(c)) = (was.counters.get("hours"), counters.get("hours")) else { return true };
    if p > c {
        return false;
    }
    match (was.when, cur_when) {
        (Some(pw), Some(cw)) => ((c - p) as f64) <= (cw - pw) as f64 / 3600.0 + 2.0,
        _ => true,
    }
}

fn baseline(e: &InventoryEntry, counters: &BTreeMap<String, i64>, hist: &[&HistoryRecord], cfg: &Config, now: i64) -> Baseline {
    let mut b = Baseline { values: BTreeMap::new(), previous_summary: String::new(), previous_date: String::new(), ignored_previous: None };
    let current_date = text(&e.smart_date);
    let cur_when = parse_local(current_date);
    let window = (cfg.rise_window_days * 86_400.0) as i64;
    let mut readings: Vec<(bool, Reading)> = Vec::new(); // (is the inventory's previous reading, the reading)
    let prev_summary = text(&e.prev_smart_summary);
    if !prev_summary.is_empty() {
        let date = text(&e.prev_smart_date).to_string();
        readings.push((true, Reading { when: parse_local(&date), date, summary: prev_summary.to_string(), counters: parse_summary(prev_summary) }));
    }
    for r in hist.iter().filter(|r| !r.smart_date.is_empty() && r.smart_date != current_date) {
        readings.push((false, Reading { when: parse_local(&r.smart_date), date: r.smart_date.clone(), summary: r.summary.clone(), counters: counters_of(r) }));
    }
    readings.sort_by_key(|(_, r)| r.when.unwrap_or(i64::MIN));
    let in_window = |r: &Reading| r.when.is_none_or(|w| now - w <= window);
    let usable_now: Vec<&(bool, Reading)> = readings.iter().filter(|(_, r)| plausible(r, counters, cur_when)).collect();
    // when nothing plausible falls inside the window (the backup drive is read rarely), the newest plausible reading of any age is still compared with: it is better than no comparison
    let fallback = if usable_now.iter().any(|(_, r)| in_window(r)) { None } else { usable_now.last().map(|(_, r)| r.date.clone()) };
    for (is_inventory, r) in &readings {
        if !plausible(r, counters, cur_when) {
            if *is_inventory {
                b.ignored_previous = Some(r.date.clone());
            }
            continue;
        }
        if in_window(r) || fallback.as_deref() == Some(r.date.as_str()) {
            for (k, v) in &r.counters {
                if b.values.get(k).is_none_or(|(low, _)| v <= low) {
                    b.values.insert(k.clone(), (*v, r.date.clone()));
                }
            }
        }
    }
    // the previous reading shown: the inventory's if it is plausible, otherwise the newest older history line
    let usable = |inventory: bool| readings.iter().rev().find(|(i, r)| *i == inventory && plausible(r, counters, cur_when)).map(|(_, r)| r);
    let previous = usable(true).or_else(|| usable(false));
    if let Some(p) = previous {
        b.previous_summary = p.summary.clone();
        b.previous_date = p.date.clone();
    }
    b
}

fn cap(n: Option<f64>) -> f64 {
    n.unwrap_or(0.0)
}

fn display_name(e: &InventoryEntry, serial: &str) -> String {
    [text(&e.name), text(&e.model), serial].into_iter().find(|s| !s.is_empty()).unwrap_or("unnamed drive").to_string()
}

/// One drive: identity and space first, then every rule adds findings and may raise the verdict. The worst finding wins.
#[allow(clippy::too_many_arguments)]
pub fn build_drive(
    e: &InventoryEntry,
    live_rows: &BTreeMap<String, &LiveVolume>,
    live_ok: bool,
    cfg: &Config,
    ambiguous: &BTreeSet<String>,
    now: i64,
    hist: &[&HistoryRecord],
) -> Drive {
    let serial = text(&e.serial).to_string();
    let letters = letters_of(text(&e.volumes));
    let matched: Vec<&LiveVolume> = letters.iter().filter_map(|l| live_rows.get(l).copied()).collect();
    let mismatch = if live_ok && !matched.is_empty() { check_identity(e, &matched).err() } else { None };
    let connected = if live_ok { !matched.is_empty() && mismatch.is_none() } else { e.connected.unwrap_or(false) };
    let vols: Vec<&LiveVolume> = if mismatch.is_some() { Vec::new() } else { matched };
    let dcfg = drive_cfg(cfg, e, ambiguous);
    let kind = kind_of(e, &letters);
    let limit = dcfg.and_then(|d| d.limit_percent).unwrap_or(match kind {
        "boot" => cfg.limits.boot,
        "ssd" => cfg.limits.ssd,
        _ => cfg.limits.hdd,
    });

    let mut total: f64 = vols.iter().map(|v| cap(v.size_gb)).sum();
    let mut free = Some(vols.iter().map(|v| cap(v.free_gb)).sum::<f64>());
    let used = if !vols.is_empty() && total != 0.0 {
        Some(round1(total - free.unwrap_or(0.0)))
    } else {
        free = e.free_gb;
        total = e.used_gb.unwrap_or(0.0) + e.free_gb.unwrap_or(0.0);
        e.used_gb
    };
    let used_percent = used.filter(|_| total != 0.0).map(|u| round1(100.0 * u / total));
    let mut biggest: Option<&LiveVolume> = None;
    for v in &vols {
        if biggest.is_none_or(|b| cap(v.size_gb) > cap(b.size_gb)) {
            biggest = Some(v); // strictly greater: the first of equal volumes wins, as Python's max() does
        }
    }

    let summary = text(&e.smart_summary).to_string();
    let counters = parse_summary(&summary);
    let sdate = text(&e.smart_date).to_string();
    let s_age = age_hours(&sdate, now);
    let base = baseline(e, &counters, hist, cfg, now);
    let stale = s_age.is_some_and(|a| a > cfg.stale_days * 24.0);

    let mut d = Drive {
        name: display_name(e, &serial),
        letters: letters.clone(),
        model: text(&e.model).to_string(),
        serial,
        kind_text: text(&e.kind).to_string(),
        bus: biggest.and_then(|b| b.bus.clone()).filter(|b| !b.is_empty()).unwrap_or_else(|| text(&e.connection).to_string()),
        role: text(&e.role).to_string(),
        bay: dcfg.and_then(|c| c.bay),
        bay_confirmed: dcfg.and_then(|c| c.bay_confirmed).unwrap_or(false),
        expected: dcfg.and_then(|c| c.expected.clone()).unwrap_or_else(|| "any".to_string()),
        connected,
        connected_basis: if live_ok { "live" } else { "inventory" }.to_string(),
        kind: kind.to_string(),
        size_gb: e.size_gb,
        used_gb: used,
        free_gb: free,
        used_percent,
        limit_percent: Some(limit),
        bitlocker: bitlocker_state(biggest.and_then(|b| b.bitlocker)).to_string(),
        smart: Smart { health: text(&e.smart_health).to_string(), summary: summary.clone(), counters: counters.clone(), date: sdate, age_hours: s_age, stale },
        previous: Previous { summary: base.previous_summary.clone(), date: base.previous_date.clone() },
        verdict: "OK".to_string(),
        doctor_verdict: text(&e.verdict).to_string(),
        notes: text(&e.notes).to_string(),
        findings: Vec::new(),
        identity: identity_key(e),
        baseline: base.values.clone(),
    };
    let mut verdict: &'static str = "OK";
    let findings = &mut d.findings;
    if let Some(date) = &base.ignored_previous {
        finding_with(
            findings,
            "warn",
            Code::PreviousReadingIgnored,
            "",
            messages::no_trend(date, counters.get("hours").copied()),
            Detail { since: Some(date.clone()), basis: Some(Basis::Inventory), ..Detail::default() },
        );
    }

    if !connected {
        if let Some(why) = &mismatch {
            let at = letters.iter().map(|l| format!("{l}:")).collect::<Vec<_>>().join("/");
            finding_with(
                findings,
                "warn",
                Code::DifferentDiskAtLetter,
                &at,
                messages::different_disk(&at, why),
                Detail { basis: Some(Basis::Live), ..Detail::default() },
            );
        }
        if d.expected == "online" {
            verdict = "ALERT";
            finding(findings, "alert", Code::ExpectedOnlineMissing, "", messages::expected_online_missing(&d.smart.date));
        }
        d.verdict = match (verdict, d.expected.as_str()) {
            ("ALERT", _) => "ALERT",
            (_, "offline") => "OFFLINE",
            _ => "NOT CONNECTED",
        }
        .to_string();
        return d;
    }

    if d.expected == "offline" {
        finding(findings, "info", Code::ExpectedOfflinePresent, "", messages::expected_offline_present());
    }
    let health = d.smart.health.clone();
    let mut unknown = false;
    if health.is_empty() && summary.is_empty() {
        unknown = true;
        finding(findings, "info", Code::SmartMissing, "", messages::smart_missing());
    } else {
        if !health.is_empty() && !health.eq_ignore_ascii_case("PASSED") {
            verdict = worse(verdict, "FAILING");
            finding_with(
                findings,
                "fail",
                Code::SmartHealth,
                "",
                messages::smart_health(&health, &d.smart.date),
                Detail { basis: Some(Basis::Reading), read_at: Some(d.smart.date.clone()), ..Detail::default() },
            );
        }
        if !summary.is_empty() && !KNOWN_KEYS.iter().any(|k| counters.contains_key(*k)) {
            unknown = true;
            finding(findings, "warn", Code::SmartUnrecognised, "", messages::smart_unrecognised(&summary));
        }
        if s_age.is_none() {
            verdict = worse(verdict, "WARN");
            finding(findings, "warn", Code::SmartDateUnusable, "", messages::smart_date_unusable(&d.smart.date));
        }
        if stale {
            verdict = worse(verdict, "STALE");
            let age_hours = s_age.unwrap_or(0.0);
            finding_with(
                findings,
                "warn",
                Code::SmartStale,
                "",
                messages::smart_stale(&d.smart.date, age_hours, cfg.stale_days),
                Detail {
                    value: Some(age_hours / 24.0),
                    limit: Some(cfg.stale_days),
                    basis: Some(Basis::Reading),
                    read_at: Some(d.smart.date.clone()),
                    ..Detail::default()
                },
            );
        }
        for k in BAD_BLOCK_KEYS {
            if counters.get(k).copied().unwrap_or(0) > 0 {
                verdict = worse(verdict, "WATCH");
                finding_with(
                    findings,
                    "watch",
                    Code::BadBlocks,
                    k,
                    messages::bad_blocks(k, counters[k]),
                    Detail { value: Some(counters[k] as f64), basis: Some(Basis::Reading), read_at: Some(d.smart.date.clone()), ..Detail::default() },
                );
            }
        }
        for k in RISING_KEYS {
            if let (Some(now_v), Some((was, date))) = (counters.get(k), base.values.get(k))
                && now_v > was
            {
                let bad = BAD_BLOCK_KEYS.contains(&k);
                verdict = worse(verdict, if bad { "FAILING" } else { "WARN" });
                finding_with(
                    findings,
                    if bad { "fail" } else { "warn" },
                    Code::CounterRose,
                    k,
                    messages::counter_rose(k, *was, *now_v, date),
                    Detail {
                        value: Some(*now_v as f64),
                        from: Some(*was as f64),
                        since: Some(date.clone()),
                        basis: Some(Basis::Reading),
                        read_at: Some(d.smart.date.clone()),
                        ..Detail::default()
                    },
                );
            }
        }
        if let Some(spare) = counters.get("spare").filter(|s| **s < 10) {
            verdict = worse(verdict, "FAILING");
            finding_with(
                findings,
                "fail",
                Code::SpareLow,
                "spare",
                messages::spare_low(*spare),
                Detail { value: Some(*spare as f64), limit: Some(10.0), basis: Some(Basis::Reading), read_at: Some(d.smart.date.clone()), ..Detail::default() },
            );
        }
        match counters.get("used") {
            Some(life) if *life >= 100 => {
                verdict = worse(verdict, "FAILING");
                finding_with(
                    findings,
                    "fail",
                    Code::LifeUsed,
                    "used",
                    messages::life_used(*life),
                    Detail {
                        value: Some(*life as f64),
                        limit: Some(100.0),
                        basis: Some(Basis::Reading),
                        read_at: Some(d.smart.date.clone()),
                        ..Detail::default()
                    },
                );
            }
            Some(life) if *life >= 90 => {
                verdict = worse(verdict, "WARN");
                finding_with(
                    findings,
                    "warn",
                    Code::LifeUsed,
                    "used",
                    messages::life_used(*life),
                    Detail {
                        value: Some(*life as f64),
                        limit: Some(90.0),
                        basis: Some(Basis::Reading),
                        read_at: Some(d.smart.date.clone()),
                        ..Detail::default()
                    },
                );
            }
            _ => {}
        }
        if let Some(t) = counters.get("temp").filter(|t| **t as f64 >= cfg.temp_warn_c) {
            verdict = worse(verdict, "WARN");
            finding_with(
                findings,
                "warn",
                Code::TemperatureHigh,
                "temp",
                messages::temperature(*t, &d.smart.date, cfg.temp_warn_c),
                Detail {
                    value: Some(*t as f64),
                    limit: Some(cfg.temp_warn_c),
                    basis: Some(Basis::Reading),
                    read_at: Some(d.smart.date.clone()),
                    ..Detail::default()
                },
            );
        }
    }
    if let Some(p) = used_percent.filter(|p| *p > limit) {
        verdict = worse(verdict, "WARN");
        finding_with(
            findings,
            "warn",
            Code::OverGuardrail,
            "",
            messages::over_guardrail(p, used, total, free, limit),
            Detail { value: Some(p), limit: Some(limit), basis: Some(Basis::Live), ..Detail::default() },
        );
    }
    for v in &vols {
        let h = text(&v.health).to_lowercase();
        if !h.is_empty() && h != "healthy" && h != "unknown" {
            let bad = h == "unhealthy";
            verdict = worse(verdict, if bad { "FAILING" } else { "WARN" });
            finding(
                findings,
                if bad { "fail" } else { "warn" },
                Code::WindowsHealth,
                &v.letter.to_uppercase(),
                messages::windows_health(&v.letter, text(&v.health)),
            );
        }
    }
    d.verdict = if unknown && verdict == "OK" { "UNKNOWN" } else { verdict }.to_string();
    d
}

/// A volume Windows shows that the drive inventory does not know.
pub fn unknown_drive(row: &LiveVolume) -> Drive {
    let size = row.size_gb.unwrap_or(0.0);
    let shown_name = row.label.clone().filter(|l| !l.is_empty()).unwrap_or_else(|| format!("{}:", row.letter));
    let mut findings = vec![Finding::new(
        "warn",
        Code::DriveUnknown,
        &row.letter.to_uppercase(),
        messages::unknown_drive(&shown_name, &row.letter.to_uppercase(), row.size_gb, text(&row.bus)),
        Detail { value: row.size_gb, basis: Some(Basis::Live), ..Detail::default() },
    )];
    let mut verdict = "UNKNOWN";
    let h = text(&row.health).to_lowercase();
    if !h.is_empty() && h != "healthy" && h != "unknown" {
        let bad = h == "unhealthy";
        if bad {
            verdict = "FAILING";
        }
        finding(
            &mut findings,
            if bad { "fail" } else { "warn" },
            Code::WindowsHealth,
            &row.letter.to_uppercase(),
            messages::windows_health(&row.letter, text(&row.health)),
        );
    }
    Drive {
        name: shown_name,
        letters: vec![row.letter.to_uppercase()],
        model: text(&row.model).to_string(),
        serial: String::new(),
        kind_text: String::new(),
        bus: text(&row.bus).to_string(),
        role: String::new(),
        bay: None,
        bay_confirmed: false,
        expected: "any".to_string(),
        connected: true,
        connected_basis: "live".to_string(),
        kind: "hdd".to_string(),
        size_gb: row.size_gb,
        used_gb: Some(round1(size - row.free_gb.unwrap_or(0.0))),
        free_gb: row.free_gb,
        used_percent: None,
        limit_percent: None,
        bitlocker: bitlocker_state(row.bitlocker).to_string(),
        smart: Smart { health: String::new(), summary: String::new(), counters: BTreeMap::new(), date: String::new(), age_hours: None, stale: false },
        previous: Previous { summary: String::new(), date: String::new() },
        verdict: verdict.to_string(),
        doctor_verdict: String::new(),
        notes: String::new(),
        findings,
        identity: format!("unknown|{}", row.letter.to_uppercase()),
        baseline: BTreeMap::new(),
    }
}

pub fn protection_summary(sets: &[GuardSet], info: &SourceInfo) -> Protection {
    if !info.ok {
        return Protection { ok: false, detail: info.detail.clone(), needs_attention: None, sets: Vec::new() };
    }
    let mut needs = 0;
    let rows = sets
        .iter()
        .map(|s| {
            let bad = s.status.as_deref().is_some_and(|st| NEEDS_ATTENTION.contains(&st)) && s.tier.unwrap_or(9) <= 2;
            if bad {
                needs += 1;
            }
            ProtectionSet {
                name: s.name.clone(),
                tier: s.tier,
                status: s.status.clone(),
                have: s.have_sound,
                wanted: s.wanted,
                sensitive: s.sensitive,
                problems: s.problems.clone(),
                needs_attention: bad,
            }
        })
        .collect();
    Protection { ok: true, detail: info.detail.clone(), needs_attention: Some(needs), sets: rows }
}

pub fn build_alerts(drives: &[Drive], events: &Events, protection: &Protection, sources: &Sources) -> Vec<Alert> {
    let mut alerts = Vec::new();
    for d in drives {
        for f in &d.findings {
            if f.level == "alert" || f.level == "fail" {
                alerts.push(Alert {
                    level: f.level.clone(),
                    code: f.code,
                    subject: f.subject.clone(),
                    drive: d.name.clone(),
                    drive_id: d.identity.clone(),
                    text: f.text.clone(),
                });
            }
        }
    }
    let trouble: Vec<String> = events.counts.iter().filter(|(k, _)| STORAGE_TROUBLE.contains(&k.as_str())).map(|(k, n)| format!("{k} x{n}")).collect();
    if !trouble.is_empty() {
        alerts.push(Alert::general("warn", Code::StorageTrouble, "", messages::storage_trouble(events.since_hours, &trouble.join(", "))));
    }
    if protection.ok && protection.needs_attention.unwrap_or(0) > 0 {
        let names: Vec<String> = protection.sets.iter().filter(|s| s.needs_attention).map(|s| s.name.clone().unwrap_or_default()).collect();
        alerts.push(Alert::general("warn", Code::ProtectionShort, "", messages::protection_short(names.len(), &names.join(", "))));
    }
    if protection.ok && protection.sets.is_empty() {
        alerts.push(Alert::general("warn", Code::ProtectionEmpty, "", messages::protection_empty()));
    }
    for (name, info) in
        [("inventory", &sources.inventory), ("live", &sources.live), ("events", &sources.events), ("guard", &sources.guard), ("history", &sources.history)]
    {
        if !info.ok && !info.is_skipped() {
            alerts.push(Alert::general("warn", Code::SourceUnreadable, name, messages::source_unreadable(name, &info.detail, events.since_hours)));
        }
        for (n, w) in info.warnings.iter().enumerate() {
            // numbered, so two warnings about one input stay two entries in the account
            alerts.push(Alert::general("warn", Code::SourceWarning, &format!("{name}#{}", n + 1), messages::source_warning(name, w)));
        }
    }
    alerts
}

/// Everything the fleet is built from, already read by the caller.
pub struct Inputs<'a> {
    pub inventory: &'a [InventoryEntry],
    pub live: &'a [LiveVolume],
    pub events: &'a Events,
    pub guard: &'a [GuardSet],
    pub sources: Sources,
}

pub fn build_fleet(inputs: &Inputs, cfg: &Config, now: i64, hist: &BTreeMap<String, Vec<HistoryRecord>>) -> Fleet {
    let live_ok = inputs.sources.live.ok;
    let live_rows: BTreeMap<String, &LiveVolume> = inputs.live.iter().map(|r| (r.letter.to_uppercase(), r)).collect();
    let ambiguous = ambiguous_serials(inputs.inventory);
    let mut drives: Vec<Drive> = inputs
        .inventory
        .iter()
        .map(|e| {
            let serial = text(&e.serial);
            let records = records_for(hist, serial, &identity_key(e), &display_name(e, serial), ambiguous.contains(serial));
            build_drive(e, &live_rows, live_ok, cfg, &ambiguous, now, &records)
        })
        .collect();
    // a live volume is "known" only when a CONNECTED inventory drive owns its letter: a disk that took over the letter of a retired or absent entry is listed and judged on its own (finding 7)
    let claimed: BTreeSet<String> = drives.iter().filter(|d| d.connected).flat_map(|d| d.letters.iter().cloned()).collect();
    for (letter, row) in &live_rows {
        if !claimed.contains(letter) && !letter.is_empty() && letter != "\0" {
            drives.push(unknown_drive(row));
        }
    }
    let mut owners: BTreeMap<&str, usize> = BTreeMap::new();
    for d in drives.iter().filter(|d| d.connected && !d.serial.is_empty()) {
        for l in &d.letters {
            *owners.entry(l.as_str()).or_default() += 1;
        }
    }
    let doubled: BTreeMap<String, usize> = owners.into_iter().filter(|(_, n)| *n > 1).map(|(l, n)| (l.to_string(), n)).collect();
    for d in drives.iter_mut().filter(|d| d.connected) {
        for l in d.letters.clone().iter().filter(|l| doubled.contains_key(*l)) {
            finding(&mut d.findings, "warn", Code::DuplicateLetterClaim, l, messages::duplicate_claim(l, doubled[l]));
        }
    }
    let protection = protection_summary(inputs.guard, &inputs.sources.guard);
    let alerts = build_alerts(&drives, inputs.events, &protection, &inputs.sources);
    let summary = crate::attention::summarize(&drives, &alerts, &inputs.sources, inputs.live.len());
    Fleet {
        schema_version: SCHEMA_VERSION,
        tool: ToolInfo { name: "jbod".to_string(), version: String::new() },
        generated_at: format_local(now),
        generated_at_epoch: None,
        last_check: None,
        drops: crate::drops::DropsView::not_read("this view was built without the drop ledger"),
        acknowledged: Vec::new(),
        sources: inputs.sources.clone(),
        drives,
        events: inputs.events.clone(),
        protection,
        alerts,
        summary,
    }
}

/// A drive by letter ("R" or "R:"), serial, or name (case-insensitive). When it is not exactly one drive the error lists the choices.
pub fn resolve<'a>(fleet: &'a Fleet, target: &str) -> Result<&'a Drive, String> {
    let t = target.trim();
    let low = t.trim_end_matches(':').to_uppercase();
    let by_letter: Vec<&Drive> = if low.chars().count() == 1 { fleet.drives.iter().filter(|d| d.letters.contains(&low)).collect() } else { Vec::new() };
    let hits = if !by_letter.is_empty() {
        by_letter
    } else {
        let by_serial: Vec<&Drive> = fleet.drives.iter().filter(|d| !d.serial.is_empty() && d.serial.eq_ignore_ascii_case(t)).collect();
        if !by_serial.is_empty() { by_serial } else { fleet.drives.iter().filter(|d| d.name.eq_ignore_ascii_case(t)).collect() }
    };
    if hits.len() == 1 {
        return Ok(hits[0]);
    }
    let choices: Vec<String> = fleet
        .drives
        .iter()
        .map(|d| {
            format!(
                "{}  {}  {}",
                if d.letters.is_empty() { "-".to_string() } else { d.letters.join("/") },
                d.name,
                if d.serial.is_empty() { "(no serial)" } else { d.serial.as_str() }
            )
        })
        .collect();
    Err(format!("'{t}' does not name exactly one drive. Use a letter, a serial or a name:\n  {}", choices.join("\n  ")))
}
