//! Who gets told, and when. The planner is pure: it takes what is wrong now, what the person has said (acknowledgements and snoozes) and what it remembered from earlier runs, and says what to
//! interrupt for, what goes in the daily digest, and what is held back and why. It never delivers anything; a delivery channel reports back which keys it reached, and only those are marked.
//!
//! Rules (docs/MIGRATION.md D35):
//! - Tier 1 (data at risk): told on first sight, again after 4 h, then daily for 3 days, then at 2, 4 and 8 days, then weekly.
//! - Tier 2 (worth a look): one digest a day, not before 09:00 local; reminders at 1, 2, 4, 8, 16 and 32 days, then it stays in `status` and stops interrupting.
//! - Tier 3 (standing): listed, never told.
//! - A condition must be clear for two runs before its history resets (the bridges drop and return); a drive expected online must be missing in two runs before it is told.
//! - An acknowledgement stops reminders for one finding, never for a failure or an alert, expires, and reopens when the number gets worse. Blindness (could not read, could not tell) is capped at 3 days.
//! - A snooze covers a scope for maintenance, at most 7 days, and never a failure or an alert.
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::types::Code;

pub const DEFAULT_ACK_SECS: i64 = 7 * 86_400;
pub const BLINDNESS_CAP_SECS: i64 = 3 * 86_400;
pub const FOREVER_CAP_SECS: i64 = 30 * 86_400;
pub const DEFAULT_SNOOZE_SECS: i64 = 4 * 3_600;
pub const SNOOZE_CAP_SECS: i64 = 7 * 86_400;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    T1,
    T2,
    T3,
}

/// The tier of an issue: a failure or an alert is always tier 1; otherwise it follows the code. No wildcard: a new code is not compiled until someone decides how loudly it speaks.
pub fn tier_of(code: Code, level: &str) -> Tier {
    if matches!(level, "fail" | "alert") {
        return Tier::T1;
    }
    match code {
        Code::ExpectedOnlineMissing
        | Code::StorageTrouble
        | Code::CounterRose
        | Code::DifferentDiskAtLetter
        | Code::ProtectionShort
        | Code::WindowsHealth
        | Code::DropRecent
        | Code::DockDropsRepeated
        | Code::DriveResetsRepeated
        | Code::FailedWrites => Tier::T1,
        Code::SmartStale
        | Code::SmartMissing
        | Code::SmartUnrecognised
        | Code::SmartUnchecked
        | Code::SmartDateUnusable
        | Code::SourceUnreadable
        | Code::SourceWarning
        | Code::SourceSkipped
        | Code::LiveEmpty
        | Code::NoDrives
        | Code::TemperatureHigh
        | Code::OfflineLeftOn
        | Code::LifeUsed
        | Code::SpareLow
        | Code::SmartHealth
        | Code::DriveUnknown
        | Code::DuplicateLetterClaim
        | Code::ProtectionEmpty
        | Code::ConfigDamaged
        | Code::WatchStateDamaged
        | Code::HeartbeatDamaged
        | Code::AcksDamaged
        | Code::OfflineDriveOnWhileDropping
        | Code::DropHistoryUnavailable
        | Code::PowerHoursLag
        | Code::PreviousReadingIgnored => Tier::T2,
        Code::BadBlocks | Code::OverGuardrail | Code::ExpectedOfflinePresent => Tier::T3,
    }
}

/// Codes about not seeing: an acknowledgement of one of these cannot last more than three days.
pub fn is_blindness(code: Code) -> bool {
    matches!(
        code,
        Code::SourceUnreadable
            | Code::SourceSkipped
            | Code::SmartMissing
            | Code::SmartUnrecognised
            | Code::SmartUnchecked
            | Code::SmartDateUnusable
            | Code::SmartStale
            | Code::LiveEmpty
            | Code::NoDrives
            | Code::HeartbeatDamaged
            | Code::DropHistoryUnavailable
    )
}

/// How many runs in a row a condition must be seen before anyone is told. A USB bridge that drops for one run must not page.
fn confirm_runs(code: Code) -> u32 {
    if code == Code::ExpectedOnlineMissing { 2 } else { 1 }
}

/// The name of a code as the JSON and the commands spell it.
pub fn code_name(code: Code) -> String {
    serde_json::to_value(code).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

/// A stable identity for one finding: what it is, which drive, which counter or letter. It leaves out the numbers, so a rise from 8 to 12 is the same finding.
pub fn key_of(code: Code, drive_id: &str, subject: &str) -> String {
    format!("{drive_id}|{}|{subject}", code_name(code))
}

/// Four hex characters of the key, for a person to type. Not a secret and not unique by construction; `ack` refuses an id that matches two findings.
pub fn short_id(key: &str) -> String {
    let mut h: u32 = 0x811c_9dc5;
    for b in key.bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    format!("{:04x}", h & 0xffff)
}

/// One thing the planner decides about.
#[derive(Debug, Clone, PartialEq)]
pub struct Issue {
    pub key: String,
    pub id: String,
    pub tier: Tier,
    pub level: String,
    pub code: Code,
    pub subject: String,
    pub drive: String,
    pub drive_id: String,
    pub text: String,
    /// The number the finding is about (a counter's value, the count of storage events), so an acknowledgement can tell worse from the same.
    pub value: Option<f64>,
    /// What stands in for a number when there is none: the finding's text (so a different problem under the same key is not covered by the old acknowledgement), or for a stale
    /// reading the date of the reading (it is stale for as long as the same reading stays).
    pub basis: Option<String>,
}

impl Issue {
    pub fn new(code: Code, level: &str, subject: &str, drive: &str, drive_id: &str, text: &str, value: Option<f64>) -> Issue {
        let key = key_of(code, drive_id, subject);
        Issue {
            id: short_id(&key),
            key,
            tier: tier_of(code, level),
            level: level.to_string(),
            code,
            subject: subject.to_string(),
            drive: drive.to_string(),
            drive_id: drive_id.to_string(),
            text: text.to_string(),
            value,
            basis: if value.is_none() { Some(text.to_string()) } else { None },
        }
    }
    pub fn with_basis(mut self, basis: Option<String>) -> Issue {
        self.basis = basis;
        self
    }
    /// Whether `ack` would take this finding: not a failure, not an alert, not a standing condition.
    pub fn can_be_acknowledged(&self) -> bool {
        !self.cannot_be_silenced() && self.tier != Tier::T3
    }
    /// A failure or an alert, and the two files the suite itself needs to read to do what the person asked: they stay until the cause is gone.
    fn cannot_be_silenced(&self) -> bool {
        matches!(self.level.as_str(), "fail" | "alert") || matches!(self.code, Code::ConfigDamaged | Code::AcksDamaged)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Ack {
    pub id: String,
    pub key: String,
    pub acked_at: String,
    pub acked_at_epoch: i64,
    pub expires_at: String,
    pub expires_at_epoch: i64,
    /// What the finding said when it was acknowledged.
    pub text: String,
    /// The number it had; the acknowledgement lapses when the number gets worse.
    pub value_at_ack: Option<f64>,
    /// What stood in for a number when there was none; the acknowledgement lapses when it changes.
    pub basis_at_ack: Option<String>,
    pub note: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Snooze {
    /// "all", "drive" or "kind".
    pub scope: String,
    pub drive: String,
    pub kind: String,
    pub made_at: String,
    pub until: String,
    pub until_epoch: i64,
    pub note: String,
}

/// What the person has said: acknowledgements and snoozes. Written only by `ack`, `unack` and `snooze`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Acks {
    pub acks: Vec<Ack>,
    pub snoozes: Vec<Snooze>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct KeyState {
    pub first_seen_epoch: i64,
    pub last_notified_epoch: Option<i64>,
    pub notify_count: u32,
    pub clear_runs: u32,
    pub seen_runs: u32,
}

/// What the planner remembers between runs. Written only by the scheduled check.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct NotifyState {
    pub keys: BTreeMap<String, KeyState>,
    pub last_digest_epoch: Option<i64>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// Tier 3: listed, never told.
    Standing,
    Snoozed,
    /// Not seen in enough runs in a row yet.
    NotConfirmed,
    /// Told recently enough; the next reminder is not due.
    NotDue,
    /// Due, but a digest was already sent today or it is before 09:00.
    DigestNotDue,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub to_toast: Vec<Issue>,
    pub digest: Vec<Issue>,
    pub acknowledged: Vec<(Issue, Ack)>,
    pub suppressed: Vec<(Issue, Why)>,
    /// Keys whose history was cleared because they stayed clear for two runs.
    pub resolved: Vec<String>,
    /// Keys whose acknowledgement lapsed because the number got worse: told again at once. The caller removes those acknowledgements (`drop_acks`), or the next run would reopen them again.
    pub reopened: Vec<String>,
    /// The state to keep. It records what was seen; "told" is recorded by `mark_notified` after delivery.
    pub next: NotifyState,
}

/// Hours to wait after the n-th telling before a tier 1 issue is told again.
pub fn t1_interval_hours(count: u32) -> f64 {
    match count {
        0 => 0.0,
        1 => 4.0,
        2..=4 => 24.0,
        5 => 48.0,
        6 => 96.0,
        _ => 168.0,
    }
}

/// Hours to wait after the n-th telling before a tier 2 issue joins a digest again; `None` once it has stopped interrupting.
pub fn t2_interval_hours(count: u32) -> Option<f64> {
    match count {
        0 => Some(0.0),
        1 => Some(24.0),
        2 => Some(48.0),
        3 => Some(96.0),
        4 => Some(192.0),
        5 => Some(384.0),
        6 => Some(768.0),
        _ => None,
    }
}

/// The acknowledgement that covers this issue right now, if any: same key, not expired, and the number has not got worse.
fn covering_ack<'a>(acks: &'a Acks, issue: &Issue, now: i64) -> Option<&'a Ack> {
    if issue.cannot_be_silenced() {
        return None;
    }
    acks.acks.iter().find(|a| a.key == issue.key && now < a.expires_at_epoch && !worse_than_acked(a, issue))
}

fn worse_than_acked(a: &Ack, issue: &Issue) -> bool {
    matches!((a.value_at_ack, issue.value), (Some(then), Some(now)) if now > then)
        || matches!((&a.basis_at_ack, &issue.basis), (Some(then), Some(now)) if then != now)
}

fn covering_snooze<'a>(acks: &'a Acks, issue: &Issue, now: i64) -> Option<&'a Snooze> {
    if issue.cannot_be_silenced() {
        return None;
    }
    acks.snoozes.iter().find(|s| {
        now < s.until_epoch
            && match s.scope.as_str() {
                "all" => true,
                "drive" => !issue.drive.is_empty() && s.drive.eq_ignore_ascii_case(&issue.drive),
                "kind" => s.kind == code_name(issue.code) && (s.drive.is_empty() || s.drive.eq_ignore_ascii_case(&issue.drive)),
                _ => false,
            }
    })
}

/// Decide what to do about `issues` now. `now` is real seconds; `local_now` is the wall clock as naive seconds (for "not before 09:00" and "once a day").
pub fn plan(issues: &[Issue], acks: &Acks, state: &NotifyState, now: i64, local_now: i64) -> Plan {
    let mut next = state.clone();
    let present: BTreeSet<&str> = issues.iter().map(|i| i.key.as_str()).collect();
    let mut resolved = Vec::new();
    next.keys.retain(|key, ks| {
        if present.contains(key.as_str()) {
            return true;
        }
        ks.clear_runs += 1;
        ks.seen_runs = 0;
        if ks.clear_runs >= 2 {
            resolved.push(key.clone());
            return false;
        }
        true
    });
    let digest_open = local_now.rem_euclid(86_400) >= 9 * 3_600
        && state.last_digest_epoch.is_none_or(|d| (d + (local_now - now)).div_euclid(86_400) < local_now.div_euclid(86_400));
    let (mut to_toast, mut digest, mut acknowledged, mut suppressed, mut reopened) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for issue in issues {
        let ks = next.keys.entry(issue.key.clone()).or_insert_with(|| KeyState { first_seen_epoch: now, ..KeyState::default() });
        ks.clear_runs = 0;
        ks.seen_runs += 1;
        if issue.tier == Tier::T3 {
            suppressed.push((issue.clone(), Why::Standing));
            continue;
        }
        let lapsed = !issue.cannot_be_silenced() && acks.acks.iter().any(|a| a.key == issue.key && now < a.expires_at_epoch && worse_than_acked(a, issue));
        if lapsed {
            // the number got worse after the acknowledgement: it no longer covers this, and the finding is told as if new
            ks.notify_count = 0;
            ks.last_notified_epoch = None;
            reopened.push(issue.key.clone());
        } else if let Some(a) = covering_ack(acks, issue, now) {
            acknowledged.push((issue.clone(), a.clone()));
            continue;
        }
        if covering_snooze(acks, issue, now).is_some() {
            suppressed.push((issue.clone(), Why::Snoozed));
            continue;
        }
        if ks.notify_count == 0 && ks.seen_runs < confirm_runs(issue.code) {
            suppressed.push((issue.clone(), Why::NotConfirmed));
            continue;
        }
        let since_told_hours = ks.last_notified_epoch.map(|t| (now - t) as f64 / 3_600.0);
        match issue.tier {
            Tier::T1 => {
                if since_told_hours.is_none_or(|h| h >= t1_interval_hours(ks.notify_count)) {
                    to_toast.push(issue.clone());
                } else {
                    suppressed.push((issue.clone(), Why::NotDue));
                }
            }
            Tier::T2 => {
                let due = match t2_interval_hours(ks.notify_count) {
                    None => false,
                    Some(wait) => since_told_hours.is_none_or(|h| h >= wait),
                };
                if !due {
                    suppressed.push((issue.clone(), Why::NotDue));
                } else if digest_open {
                    digest.push(issue.clone());
                } else {
                    suppressed.push((issue.clone(), Why::DigestNotDue));
                }
            }
            Tier::T3 => {}
        }
    }
    Plan { to_toast, digest, acknowledged, suppressed, resolved, reopened, next }
}

/// Record that these keys were told about at `now`. Call it only for the keys a channel really delivered.
pub fn mark_notified(state: &mut NotifyState, keys: impl IntoIterator<Item = String>, now: i64) {
    for k in keys {
        if let Some(ks) = state.keys.get_mut(&k) {
            ks.notify_count += 1;
            ks.last_notified_epoch = Some(now);
        }
    }
}

/// Remove the acknowledgements that lapsed (see `Plan::reopened`), and any that have expired. Returns how many went.
pub fn drop_acks(acks: &mut Acks, lapsed: &[String], now: i64) -> usize {
    let before = acks.acks.len();
    acks.acks.retain(|a| !lapsed.contains(&a.key) && now < a.expires_at_epoch);
    acks.snoozes.retain(|s| now < s.until_epoch);
    before - acks.acks.len()
}

/// Record that a digest went out at `now`.
pub fn mark_digest(state: &mut NotifyState, now: i64) {
    state.last_digest_epoch = Some(now);
}

/// How long the person asked an acknowledgement to last, after the caps: the default is 7 days, a blindness code is capped at 3, and "forever" is 30 days (3 for blindness).
/// Returns the seconds it will last and a note when the request was shortened.
pub fn ack_duration(code: Code, requested: Option<i64>, forever: bool) -> (i64, Option<String>) {
    let cap = if is_blindness(code) { BLINDNESS_CAP_SECS } else { FOREVER_CAP_SECS };
    let wanted = if forever { cap } else { requested.unwrap_or(DEFAULT_ACK_SECS) };
    let limit = if is_blindness(code) { BLINDNESS_CAP_SECS } else { FOREVER_CAP_SECS };
    if wanted > limit {
        let why =
            if is_blindness(code) { "a finding about not seeing can be acknowledged for at most 3 days" } else { "an acknowledgement lasts at most 30 days" };
        (limit, Some(format!("shortened: {why}")))
    } else {
        (wanted, None)
    }
}

/// The count of storage-trouble events in the window: the number an acknowledgement of storage trouble lapses on.
fn storage_events(fleet: &crate::types::Fleet) -> f64 {
    fleet.events.counts.iter().filter(|(k, _)| crate::model::STORAGE_TROUBLE.contains(&k.as_str())).map(|(_, n)| f64::from(*n)).sum()
}

fn value_of(fleet: &crate::types::Fleet, code: Code, drive_id: &str, subject: &str) -> Option<f64> {
    // the drop findings carry their own number (incidents, events, hours), so a worse count reopens an acknowledgement
    if let Some(f) = fleet.drops.findings.iter().find(|f| f.code == code && f.drive_id == drive_id && f.subject == subject) {
        return f.value;
    }
    if code == Code::StorageTrouble {
        return Some(storage_events(fleet));
    }
    if code == Code::SmartStale {
        return None; // its age rises every hour; it is stale for as long as the same reading stays (see `basis_of`)
    }
    fleet
        .drives
        .iter()
        .filter(|d| d.identity == drive_id)
        .flat_map(|d| d.findings.iter())
        .find(|f| f.code == code && f.subject == subject)
        .and_then(|f| f.value)
}

/// A stale reading is acknowledged for as long as it is the same reading; every other finding without a number is judged by what it says.
fn basis_of(fleet: &crate::types::Fleet, code: Code, drive_id: &str, subject: &str, text: &str, value: Option<f64>) -> Option<String> {
    if code == Code::SmartStale {
        return fleet.drives.iter().filter(|d| d.identity == drive_id).flat_map(|d| d.findings.iter()).find(|f| f.code == code).and_then(|f| f.read_at.clone());
    }
    let _ = subject;
    if value.is_none() { Some(text.to_string()) } else { None }
}

fn issue_with(fleet: &crate::types::Fleet, code: Code, level: &str, subject: &str, drive: &str, drive_id: &str, text: &str) -> Issue {
    let value = value_of(fleet, code, drive_id, subject);
    Issue::new(code, level, subject, drive, drive_id, text, value).with_basis(basis_of(fleet, code, drive_id, subject, text, value))
}

/// The planner's input from what `watch` would report: its issue list (alerts plus the warnings it adds).
pub fn issues_from_alerts(fleet: &crate::types::Fleet, alerts: &[crate::types::Alert]) -> Vec<Issue> {
    alerts.iter().map(|a| issue_with(fleet, a.code, &a.level, &a.subject, &a.drive, &a.drive_id, &a.text)).collect()
}

/// The planner's input from the account `status` shows: every entry that is not a standing condition.
pub fn issues_from_items(fleet: &crate::types::Fleet) -> Vec<Issue> {
    use crate::attention::Severity;
    fleet
        .summary
        .needs_attention
        .iter()
        .filter(|i| i.severity != Severity::Standing)
        .map(|i| {
            let level = match i.severity {
                Severity::Fail => "fail",
                Severity::Alert => "alert",
                _ => "warn",
            };
            issue_with(fleet, i.code, level, &i.subject, &i.drive, &i.drive_id, &i.text)
        })
        .collect()
}

/// The acknowledgements that cover something in `issues` right now, for `status` to list.
pub fn acknowledged_view(acks: &Acks, issues: &[Issue], now: i64) -> Vec<crate::types::Acknowledged> {
    issues
        .iter()
        .filter_map(|i| {
            covering_ack(acks, i, now).map(|a| crate::types::Acknowledged {
                id: i.id.clone(),
                drive: i.drive.clone(),
                text: i.text.clone(),
                until: a.expires_at.clone(),
                note: a.note.clone(),
                value_at_ack: a.value_at_ack,
            })
        })
        .collect()
}

/// Build an acknowledgement, or say why this finding cannot have one.
pub fn make_ack(issue: &Issue, now: i64, now_text: &str, expires_text: &str, seconds: i64, note: &str) -> Result<Ack, String> {
    if matches!(issue.code, Code::ConfigDamaged | Code::AcksDamaged) {
        return Err(format!("{} is about a file the suite needs to read to do what you asked, and it cannot be acknowledged: fix or move the file", issue.id));
    }
    if issue.cannot_be_silenced() {
        return Err(format!("{} is a {}, and a failure or an alert cannot be acknowledged: it stays until the cause is gone", issue.id, issue.level));
    }
    if issue.tier == Tier::T3 {
        return Err(format!("{} is a standing condition: it is listed and never told, so there is nothing to acknowledge", issue.id));
    }
    Ok(Ack {
        id: issue.id.clone(),
        key: issue.key.clone(),
        acked_at: now_text.to_string(),
        acked_at_epoch: now,
        expires_at: expires_text.to_string(),
        expires_at_epoch: now + seconds,
        text: issue.text.clone(),
        value_at_ack: issue.value,
        basis_at_ack: issue.basis.clone(),
        note: note.to_string(),
    })
}

/// A snooze for maintenance. `scope` is "all", "drive" or "kind"; at most 7 days.
pub fn snooze_duration(requested: Option<i64>) -> (i64, Option<String>) {
    let wanted = requested.unwrap_or(DEFAULT_SNOOZE_SECS);
    if wanted > SNOOZE_CAP_SECS { (SNOOZE_CAP_SECS, Some("shortened: a snooze lasts at most 7 days".to_string())) } else { (wanted, None) }
}

/// "7d", "4h", "30m", "90s" as seconds.
pub fn parse_duration(text: &str) -> Result<i64, String> {
    let t = text.trim();
    let (num, unit) = t.split_at(t.find(|c: char| !c.is_ascii_digit()).unwrap_or(t.len()));
    let n: i64 = num.parse().map_err(|_| format!("`{text}` is not a duration (try 7d, 4h or 30m)"))?;
    let mult = match unit {
        "d" => 86_400,
        "h" => 3_600,
        "m" => 60,
        "s" | "" => 1,
        _ => return Err(format!("`{text}` is not a duration (try 7d, 4h or 30m)")),
    };
    n.checked_mul(mult).filter(|s| *s > 0).ok_or_else(|| format!("`{text}` is not a usable duration"))
}
