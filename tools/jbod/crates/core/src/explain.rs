//! Why a drive has the verdict it has: every rule the model applies, whether it passed, fired or was not run, with the number it measured, what it compared with and where that number came from.
//! The state of a rule is read from the drive's own findings, so this view cannot disagree with the verdict: a rule is "fired" exactly when the model produced its finding.
use std::collections::BTreeMap;

use serde::Serialize;

use crate::messages;
use crate::model::{BAD_BLOCK_KEYS, KNOWN_KEYS, RISING_KEYS, config_key};
use crate::types::{Code, Config, Drive, Fleet};

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum RuleState {
    Passed,
    Fired,
    NotRun,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Rule {
    pub code: Code,
    pub subject: String,
    pub title: String,
    pub state: RuleState,
    /// The level of the finding when the rule fired.
    pub level: Option<String>,
    pub measured: String,
    #[serde(rename = "comparedWith")]
    pub compared_with: String,
    pub source: String,
    /// Why a rule was not run.
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct BaselineLine {
    pub counter: String,
    pub value: i64,
    pub since: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ReadingNote {
    pub now: String,
    #[serde(rename = "nowSummary")]
    pub now_summary: String,
    pub previous: String,
    #[serde(rename = "previousSummary")]
    pub previous_summary: String,
    /// What each rising-counter rule compared with: the lowest plausible value in the window.
    pub baseline: Vec<BaselineLine>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ConfigNote {
    pub expected: String,
    #[serde(rename = "expectedFrom")]
    pub expected_from: String,
    #[serde(rename = "limitPercent")]
    pub limit_percent: Option<f64>,
    #[serde(rename = "limitFrom")]
    pub limit_from: String,
    pub bay: Option<i64>,
    #[serde(rename = "bayConfirmed")]
    pub bay_confirmed: bool,
    /// The key in config.json that applies to this drive, when one does.
    pub key: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Explanation {
    pub drive: String,
    pub id: String,
    pub verdict: String,
    pub rules: Vec<Rule>,
    pub passed: usize,
    pub fired: usize,
    #[serde(rename = "notRun")]
    pub not_run: usize,
    pub reading: ReadingNote,
    pub config: ConfigNote,
    /// What each counter in the reading counts. A definition, never a cause.
    pub reference: Vec<(String, String)>,
}

/// Codes a per-drive explanation has rows for.
pub const EXPLAINED: [Code; 18] = [
    Code::PreviousReadingIgnored,
    Code::DifferentDiskAtLetter,
    Code::ExpectedOnlineMissing,
    Code::ExpectedOfflinePresent,
    Code::SmartMissing,
    Code::SmartHealth,
    Code::SmartUnrecognised,
    Code::SmartDateUnusable,
    Code::SmartStale,
    Code::BadBlocks,
    Code::CounterRose,
    Code::SpareLow,
    Code::LifeUsed,
    Code::TemperatureHigh,
    Code::OverGuardrail,
    Code::WindowsHealth,
    Code::DriveUnknown,
    Code::DuplicateLetterClaim,
];

/// Codes that are not about one drive (an input, a file, Copy Guardian, a letter two entries claim, a check only `watch` makes). A new code must be placed in one list or the other.
pub const NOT_PER_DRIVE: [Code; 21] = [
    Code::SmartUnchecked,
    Code::OfflineLeftOn,
    Code::StorageTrouble,
    Code::ProtectionShort,
    Code::ProtectionEmpty,
    Code::SourceUnreadable,
    Code::SourceWarning,
    Code::SourceSkipped,
    Code::LiveEmpty,
    Code::NoDrives,
    Code::ConfigDamaged,
    Code::WatchStateDamaged,
    Code::HeartbeatDamaged,
    Code::AcksDamaged,
    Code::DropRecent,
    Code::DockDropsRepeated,
    Code::DriveResetsRepeated,
    Code::FailedWrites,
    Code::OfflineDriveOnWhileDropping,
    Code::DropHistoryUnavailable,
    Code::PowerHoursLag,
];

/// What a counter counts.
pub fn counter_reference(key: &str) -> Option<&'static str> {
    Some(match key {
        "realloc" => "Sectors the drive has moved to its spare area after a failed read or write.",
        "pending" => "Sectors waiting to be remapped after a failed read.",
        "uncorrectable" => "Sectors whose data error correction could not recover.",
        "runtime_bad_blocks" => "Blocks that went bad while the drive was in use.",
        "media_errors" => "Errors the drive reports reading or writing its flash.",
        "crc" => "Transfers on the interface that failed their checksum; this does not measure the media.",
        "reserve_used" => "Spare blocks used so far.",
        "spare" => "Spare capacity left, as a percent of the original.",
        "used" => "Percent of the rated endurance the drive reports it has used.",
        "temp" => "Temperature the drive reported when the reading was taken.",
        "hours" => "Power-on hours.",
        "cmd_resets" => "Times the host reset the drive while a command it had accepted was not yet complete (device statistics log).",
        "hw_resets" => "Times the interface was reset (device statistics log).",
        "power_cycles" => "Times the drive was powered up.",
        _ => return None,
    })
}

fn verdict_of_level(level: &str, code: Code) -> &'static str {
    if code == Code::SmartStale {
        return "STALE";
    }
    // findings the model writes without raising the verdict: a note about a trend, a reading it could not judge (UNKNOWN is decided separately), a drive that is simply away
    if matches!(
        code,
        Code::PreviousReadingIgnored
            | Code::SmartUnrecognised
            | Code::SmartMissing
            | Code::DriveUnknown
            | Code::DifferentDiskAtLetter
            | Code::ExpectedOfflinePresent
            | Code::DuplicateLetterClaim
    ) {
        return "OK";
    }
    match level {
        "alert" => "ALERT",
        "fail" => "FAILING",
        "watch" => "WATCH",
        "warn" => "WARN",
        _ => "OK",
    }
}

/// The verdict the fired rules add up to: the worst of them, in the model's own order. A drive nothing fired for is OK, or UNKNOWN when it could not be read.
pub fn verdict_from_rules(rules: &[Rule]) -> &'static str {
    let rank = |v: &str| crate::model::VERDICTS.iter().position(|x| *x == v).unwrap_or(0);
    rules
        .iter()
        .filter(|r| r.state == RuleState::Fired)
        .filter_map(|r| r.level.as_deref().map(|l| verdict_of_level(l, r.code)))
        .fold("OK", |worst, v| if rank(v) > rank(worst) { v } else { worst })
}

fn age_text(hours: Option<f64>) -> String {
    hours.map(|h| format!("{} old", messages::age(h))).unwrap_or_else(|| "age unknown".to_string())
}

pub fn explain(fleet: &Fleet, d: &Drive, cfg: &Config) -> Explanation {
    let reading_source =
        if d.smart.date.is_empty() { "no SMART reading".to_string() } else { format!("SMART reading {} ({})", d.smart.date, age_text(d.smart.age_hours)) };
    let live_source = if d.connected_basis == "live" { "Windows query, read now".to_string() } else { "The drive inventory (no live query)".to_string() };
    let away = !d.connected;
    let fired_by = |code: Code, subject: Option<&str>| d.findings.iter().find(|f| f.code == code && subject.is_none_or(|s| f.subject == s));
    let mut rules: Vec<Rule> = Vec::new();
    let mut add =
        |code: Code, subject: &str, title: String, measured: String, compared: String, source: String, not_run: Option<String>, subject_match: bool| {
            let finding = fired_by(code, if subject_match { Some(subject) } else { None });
            let (state, level, reason) = match (finding, not_run) {
                (Some(f), _) => (RuleState::Fired, Some(f.level.clone()), None),
                (None, Some(why)) => (RuleState::NotRun, None, Some(why)),
                (None, None) => (RuleState::Passed, None, None),
            };
            rules.push(Rule { code, subject: subject.to_string(), title, state, level, measured, compared_with: compared, source, reason });
        };
    let unlisted = d.identity.starts_with("unknown|");
    let gone = |why: &str| {
        if unlisted {
            Some(format!("{why}: the drive inventory has no record of this drive, so there is no SMART reading"))
        } else {
            away.then(|| format!("{why}: the drive is not connected"))
        }
    };
    let counters = &d.smart.counters;
    let has_reading = !d.smart.health.is_empty() || !d.smart.summary.is_empty();

    add(
        Code::SmartMissing,
        "",
        "A SMART reading exists".to_string(),
        if has_reading { format!("read {}", d.smart.date) } else { "never read".to_string() },
        "at least a health word or a counter summary".to_string(),
        "The drive inventory".to_string(),
        gone("not checked"),
        false,
    );
    add(
        Code::SmartHealth,
        "",
        "SMART overall health".to_string(),
        if d.smart.health.is_empty() { "none".to_string() } else { d.smart.health.clone() },
        "PASSED".to_string(),
        reading_source.clone(),
        gone("not checked").or_else(|| d.smart.health.is_empty().then(|| "no health word was read".to_string())),
        false,
    );
    add(
        Code::SmartUnrecognised,
        "",
        "SMART summary recognised".to_string(),
        format!("{} of {} known counters present", KNOWN_KEYS.iter().filter(|k| counters.contains_key(**k)).count(), KNOWN_KEYS.len()),
        "at least one known counter".to_string(),
        reading_source.clone(),
        gone("not checked").or_else(|| d.smart.summary.is_empty().then(|| "no counter summary was read".to_string())),
        false,
    );
    add(
        Code::SmartDateUnusable,
        "",
        "SMART read date usable".to_string(),
        if d.smart.date.is_empty() { "none".to_string() } else { format!("{:?}", d.smart.date) },
        "a date as YYYY-MM-DD HH:MM".to_string(),
        reading_source.clone(),
        gone("not checked").or_else(|| (!has_reading).then(|| "no reading".to_string())),
        false,
    );
    add(
        Code::SmartStale,
        "",
        "SMART reading age".to_string(),
        age_text(d.smart.age_hours),
        format!("limit {:.0} d", cfg.stale_days),
        reading_source.clone(),
        gone("not checked").or_else(|| {
            if !has_reading {
                Some("there is no reading to age".to_string())
            } else {
                d.smart.age_hours.is_none().then(|| "the date could not be read".to_string())
            }
        }),
        false,
    );
    for k in BAD_BLOCK_KEYS {
        add(
            Code::BadBlocks,
            k,
            messages::counter_name(k),
            counters.get(k).map(|v| v.to_string()).unwrap_or_else(|| "not in the reading".to_string()),
            "0 (a nonzero count is listed as a standing condition)".to_string(),
            reading_source.clone(),
            gone("not checked").or_else(|| (!counters.contains_key(k)).then(|| "the counter is not in this reading".to_string())),
            true,
        );
    }
    for k in RISING_KEYS {
        let base = d.baseline.get(k);
        add(
            Code::CounterRose,
            k,
            format!("{}: rise", messages::counter_name(k)),
            counters.get(k).map(|v| v.to_string()).unwrap_or_else(|| "not in the reading".to_string()),
            base.map(|(v, date)| format!("{v} on {}", if date.is_empty() { "an undated reading" } else { date }))
                .unwrap_or_else(|| "no earlier reading".to_string()),
            reading_source.clone(),
            gone("not checked").or_else(|| {
                if !counters.contains_key(k) {
                    Some("the counter is not in this reading".to_string())
                } else if base.is_none() {
                    Some("no earlier plausible reading to compare with".to_string())
                } else {
                    None
                }
            }),
            true,
        );
    }
    add(
        Code::SpareLow,
        "spare",
        "Available spare".to_string(),
        counters.get("spare").map(|v| format!("{v}%")).unwrap_or_else(|| "not in the reading".to_string()),
        "failing below 10%".to_string(),
        reading_source.clone(),
        gone("not checked").or_else(|| (!counters.contains_key("spare")).then(|| "the counter is not in this reading".to_string())),
        false,
    );
    add(
        Code::LifeUsed,
        "used",
        "Rated life used".to_string(),
        counters.get("used").map(|v| format!("{v}%")).unwrap_or_else(|| "not in the reading".to_string()),
        "warn at 90%, failing at 100%".to_string(),
        reading_source.clone(),
        gone("not checked").or_else(|| (!counters.contains_key("used")).then(|| "the counter is not in this reading".to_string())),
        false,
    );
    add(
        Code::TemperatureHigh,
        "temp",
        "Temperature".to_string(),
        counters.get("temp").map(|v| format!("{v} C")).unwrap_or_else(|| "not in the reading".to_string()),
        format!("warn at {:.0} C", cfg.temp_warn_c),
        reading_source.clone(),
        gone("not checked").or_else(|| (!counters.contains_key("temp")).then(|| "the counter is not in this reading".to_string())),
        false,
    );
    add(
        Code::OverGuardrail,
        "",
        "Space used".to_string(),
        d.used_percent.map(|p| format!("{p:.0}%")).unwrap_or_else(|| "unknown".to_string()),
        d.limit_percent.map(|l| format!("guardrail {l:.0}%")).unwrap_or_else(|| "no guardrail".to_string()),
        live_source.clone(),
        gone("not checked").or_else(|| d.used_percent.is_none().then(|| "used space is unknown".to_string())),
        false,
    );
    for l in &d.letters {
        add(
            Code::WindowsHealth,
            l,
            format!("Windows volume health, {l}:"),
            d.findings
                .iter()
                .find(|f| f.code == Code::WindowsHealth && f.subject == *l)
                .map(|f| f.text.clone())
                .unwrap_or_else(|| "Healthy, or not reported".to_string()),
            "anything but Healthy or Unknown fires".to_string(),
            live_source.clone(),
            gone("not checked").or_else(|| (d.connected_basis != "live").then(|| "no live Windows query".to_string())),
            true,
        );
    }
    add(
        Code::DifferentDiskAtLetter,
        "",
        "The disk at the drive letter is this drive".to_string(),
        if d.connected { "model and size fit".to_string() } else { "not connected".to_string() },
        "model, one disk number, and at least 60% of the inventory's size".to_string(),
        live_source.clone(),
        (d.connected_basis != "live").then(|| "no live Windows query".to_string()),
        false,
    );
    add(
        Code::ExpectedOnlineMissing,
        "",
        "Expected state".to_string(),
        format!("expected {}; {}", d.expected, if d.connected { "connected" } else { "not connected" }),
        "a drive expected online must be connected".to_string(),
        "config.json and the live query".to_string(),
        None,
        false,
    );
    add(
        Code::ExpectedOfflinePresent,
        "",
        "Offline between backups".to_string(),
        format!("expected {}; {}", d.expected, if d.connected { "connected" } else { "not connected" }),
        "informational only".to_string(),
        "config.json and the live query".to_string(),
        (d.expected != "offline").then(|| "the drive is not expected offline".to_string()),
        false,
    );
    for l in &d.letters {
        add(
            Code::DuplicateLetterClaim,
            l,
            format!("Only one inventory entry claims {l}:"),
            d.findings
                .iter()
                .find(|f| f.code == Code::DuplicateLetterClaim && f.subject == *l)
                .map(|f| f.text.clone())
                .unwrap_or_else(|| "one entry".to_string()),
            "each letter belongs to one connected entry".to_string(),
            "The drive inventory".to_string(),
            (!d.connected).then(|| "the drive is not connected".to_string()),
            true,
        );
    }
    add(
        Code::PreviousReadingIgnored,
        "",
        "The previous reading fits this drive".to_string(),
        if d.previous.summary.is_empty() { "none".to_string() } else { format!("{} ({})", d.previous.summary, d.previous.date) },
        "power-on hours that grew by no more than the time that passed".to_string(),
        "The drive inventory and history".to_string(),
        d.previous.summary.is_empty().then(|| "there is no earlier reading".to_string()),
        false,
    );
    add(
        Code::DriveUnknown,
        "",
        "The drive inventory knows this drive".to_string(),
        if d.serial.is_empty() { "no serial on record".to_string() } else { "listed".to_string() },
        "every volume belongs to an inventory entry".to_string(),
        "The drive inventory".to_string(),
        None,
        false,
    );

    let (passed, fired, not_run) = (
        rules.iter().filter(|r| r.state == RuleState::Passed).count(),
        rules.iter().filter(|r| r.state == RuleState::Fired).count(),
        rules.iter().filter(|r| r.state == RuleState::NotRun).count(),
    );
    let baseline = d.baseline.iter().map(|(k, (v, date))| BaselineLine { counter: k.clone(), value: *v, since: date.clone() }).collect();
    let key = config_key(fleet, d).ok();
    let found = |k: &String| cfg.drives.get(k);
    let (entry, origin) = match &key {
        Some(c) => match found(&c.key).map(|e| (e, c.key.clone())).or_else(|| c.others.iter().find_map(|o| found(o).map(|e| (e, o.clone())))) {
            Some((e, k)) => (Some(e), Some(k)),
            None => (None, None),
        },
        None => (None, None),
    };
    let from = |set: bool| match (&origin, set) {
        (Some(k), true) => format!("config.json, key {k}"),
        _ => "default".to_string(),
    };
    let config = ConfigNote {
        expected: d.expected.clone(),
        expected_from: from(entry.is_some_and(|e| e.expected.is_some())),
        limit_percent: d.limit_percent,
        limit_from: if entry.is_some_and(|e| e.limit_percent.is_some()) { from(true) } else { format!("default for a {} drive", d.kind) },
        bay: d.bay,
        bay_confirmed: d.bay_confirmed,
        key: origin,
    };
    let reference: Vec<(String, String)> = counters.keys().filter_map(|k| counter_reference(k).map(|r| (messages::counter_name(k), r.to_string()))).collect();
    Explanation {
        drive: d.name.clone(),
        id: d.identity.clone(),
        verdict: d.verdict.clone(),
        rules,
        passed,
        fired,
        not_run,
        reading: ReadingNote {
            now: d.smart.date.clone(),
            now_summary: d.smart.summary.clone(),
            previous: d.previous.date.clone(),
            previous_summary: d.previous.summary.clone(),
            baseline,
        },
        config,
        reference,
    }
}

/// The counters of a reading as `name value` pairs, for the history view.
pub fn counters_line(counters: &BTreeMap<String, i64>) -> String {
    counters.iter().filter(|(k, _)| k.as_str() != "hours").map(|(k, v)| format!("{} {v}", k.replace('_', " "))).collect::<Vec<_>>().join(", ")
}
