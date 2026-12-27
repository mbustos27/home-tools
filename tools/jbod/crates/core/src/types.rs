//! The data the core reads and the data it hands back. Input types are lenient (unknown keys ignored, missing keys defaulted) because they come from files written by other tools.
//! Output types serialise to the same JSON shape as the Python suite's `status --json`, so the two can be compared.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// One entry of the drive inventory.json (only the fields the suite uses; everything else is ignored). Every field is read tolerantly: a wrong type means "unknown", never a lost record.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct InventoryEntry {
    #[serde(rename = "Model", deserialize_with = "crate::lenient::string_opt")]
    pub model: Option<String>,
    #[serde(rename = "Serial", deserialize_with = "crate::lenient::string_opt")]
    pub serial: Option<String>,
    #[serde(rename = "Type", deserialize_with = "crate::lenient::string_opt")]
    pub kind: Option<String>,
    #[serde(rename = "SizeGB", deserialize_with = "crate::lenient::f64_opt")]
    pub size_gb: Option<f64>,
    #[serde(rename = "Connection", deserialize_with = "crate::lenient::string_opt")]
    pub connection: Option<String>,
    #[serde(rename = "Role", deserialize_with = "crate::lenient::string_opt")]
    pub role: Option<String>,
    #[serde(rename = "Volumes", deserialize_with = "crate::lenient::string_opt")]
    pub volumes: Option<String>,
    #[serde(rename = "Connected", deserialize_with = "crate::lenient::bool_opt")]
    pub connected: Option<bool>,
    #[serde(rename = "Name", deserialize_with = "crate::lenient::string_opt")]
    pub name: Option<String>,
    #[serde(rename = "UsedGB", deserialize_with = "crate::lenient::f64_opt")]
    pub used_gb: Option<f64>,
    #[serde(rename = "FreeGB", deserialize_with = "crate::lenient::f64_opt")]
    pub free_gb: Option<f64>,
    #[serde(rename = "SmartHealth", deserialize_with = "crate::lenient::string_opt")]
    pub smart_health: Option<String>,
    #[serde(rename = "SmartDate", deserialize_with = "crate::lenient::string_opt")]
    pub smart_date: Option<String>,
    #[serde(rename = "SmartSummary", deserialize_with = "crate::lenient::string_opt")]
    pub smart_summary: Option<String>,
    #[serde(rename = "PrevSmartSummary", deserialize_with = "crate::lenient::string_opt")]
    pub prev_smart_summary: Option<String>,
    #[serde(rename = "PrevSmartDate", deserialize_with = "crate::lenient::string_opt")]
    pub prev_smart_date: Option<String>,
    #[serde(rename = "Verdict", deserialize_with = "crate::lenient::string_opt")]
    pub verdict: Option<String>,
    #[serde(rename = "Notes", deserialize_with = "crate::lenient::string_opt")]
    pub notes: Option<String>,
    #[serde(rename = "DiskIds", deserialize_with = "crate::lenient::strings")]
    pub disk_ids: Vec<String>,
}

/// One mounted volume as Windows reports it.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct LiveVolume {
    #[serde(rename = "Letter", deserialize_with = "crate::lenient::string_default")]
    pub letter: String,
    #[serde(rename = "Label", deserialize_with = "crate::lenient::string_opt")]
    pub label: Option<String>,
    #[serde(rename = "FileSystem", deserialize_with = "crate::lenient::string_opt")]
    pub file_system: Option<String>,
    #[serde(rename = "SizeGB", deserialize_with = "crate::lenient::f64_opt")]
    pub size_gb: Option<f64>,
    #[serde(rename = "FreeGB", deserialize_with = "crate::lenient::f64_opt")]
    pub free_gb: Option<f64>,
    #[serde(rename = "DiskNumber", deserialize_with = "crate::lenient::i64_opt")]
    pub disk_number: Option<i64>,
    #[serde(rename = "Bus", deserialize_with = "crate::lenient::string_opt")]
    pub bus: Option<String>,
    #[serde(rename = "Model", deserialize_with = "crate::lenient::string_opt")]
    pub model: Option<String>,
    #[serde(rename = "Health", deserialize_with = "crate::lenient::string_opt")]
    pub health: Option<String>,
    /// The serial Windows reports for the disk (`MSFT_Disk.SerialNumber`). Behind a USB bridge it is the bridge's, shared by every drive in the enclosure (the USB dock reports 0000000012AB for all four).
    #[serde(rename = "Serial", deserialize_with = "crate::lenient::string_opt")]
    pub serial: Option<String>,
    /// The raw BitLocker shell-property integer (1 = on, 2 = off; anything else is not understood). None when it could not be read.
    #[serde(rename = "BitLocker", deserialize_with = "crate::lenient::i64_opt")]
    pub bitlocker: Option<i64>,
}

/// Counts of Windows storage events in the window, keyed "provider id" (for example "disk 153").
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Events {
    #[serde(rename = "sinceHours")]
    pub since_hours: u32,
    pub counts: BTreeMap<String, u32>,
    pub last: BTreeMap<String, String>,
    pub total: u32,
}

/// One protected set as Copy Guardian's `check --json` reports it (the fields the suite reads), read tolerantly.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct GuardSet {
    #[serde(deserialize_with = "crate::lenient::string_opt")]
    pub name: Option<String>,
    #[serde(deserialize_with = "crate::lenient::i64_opt")]
    pub tier: Option<i64>,
    #[serde(deserialize_with = "crate::lenient::string_opt")]
    pub status: Option<String>,
    #[serde(rename = "haveSound", deserialize_with = "crate::lenient::i64_opt")]
    pub have_sound: Option<i64>,
    #[serde(deserialize_with = "crate::lenient::i64_opt")]
    pub wanted: Option<i64>,
    #[serde(deserialize_with = "crate::lenient::bool_default")]
    pub sensitive: bool,
    #[serde(deserialize_with = "crate::lenient::strings")]
    pub problems: Vec<String>,
    /// The copies of the set, with the volume each is on and when it was last scanned (what the drop ledger needs to say a volume was re-verified).
    #[serde(deserialize_with = "guard_copies")]
    pub copies: Vec<GuardCopy>,
}

/// One copy of a protected set as Copy Guardian reports it.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct GuardCopy {
    #[serde(deserialize_with = "guard_copy_drive")]
    pub drive: GuardCopyDrive,
    /// Days since the copy was last scanned. A plain scan reuses the hashes of files whose size and time did not change, so this proves nothing about what is on the disk.
    #[serde(rename = "ageDays", deserialize_with = "crate::lenient::f64_opt")]
    pub age_days: Option<f64>,
    /// When a full rehash of this copy began (seconds since the epoch, Copy Guardian's `rehashStartedAt`); absent or null: never fully rehashed.
    #[serde(rename = "rehashStartedAt", deserialize_with = "crate::lenient::f64_opt")]
    pub rehash_started_at: Option<f64>,
    /// When that rehash ended (`rehashedAt`): set only when every file was re-read with no error and none skipped.
    #[serde(rename = "rehashedAt", deserialize_with = "crate::lenient::f64_opt")]
    pub rehashed_at: Option<f64>,
    #[serde(deserialize_with = "crate::lenient::bool_default")]
    pub good: bool,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct GuardCopyDrive {
    #[serde(deserialize_with = "crate::lenient::string_default")]
    pub letter: String,
}

fn guard_copy_drive<'de, D: serde::Deserializer<'de>>(d: D) -> Result<GuardCopyDrive, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(v).unwrap_or_default())
}

/// A copy that cannot be understood is left out; the set itself is still read.
fn guard_copies<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<GuardCopy>, D::Error> {
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::Array(items) => items.into_iter().filter_map(|i| serde_json::from_value(i).ok()).collect(),
        _ => Vec::new(),
    })
}

/// What happened to one input. `Skipped` is the caller's choice (`--no-live`); `Unreadable` is a failure and is never read as "nothing found".
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum SourceState {
    #[default]
    Read,
    Unreadable,
    Skipped,
}

/// Whether a source could be read. A source that could not is reported, never treated as "nothing found".
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SourceInfo {
    pub ok: bool,
    #[serde(default)]
    pub state: SourceState,
    pub detail: String,
    #[serde(rename = "ageHours", default, skip_serializing_if = "Option::is_none")]
    pub age_hours: Option<f64>,
    /// Things that were read but not fully: items skipped because they could not be understood. A source with warnings is still ok, and the alerts say what was lost.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

impl SourceInfo {
    pub fn ok(detail: impl Into<String>) -> Self {
        SourceInfo { ok: true, state: SourceState::Read, detail: detail.into(), age_hours: None, warnings: Vec::new() }
    }
    pub fn failed(detail: impl Into<String>) -> Self {
        SourceInfo { ok: false, state: SourceState::Unreadable, detail: detail.into(), age_hours: None, warnings: Vec::new() }
    }
    /// A source the caller chose not to read (`--no-live`): not a failure and not an alert.
    pub fn skipped(why: &str) -> Self {
        SourceInfo { ok: false, state: SourceState::Skipped, detail: format!("skipped ({why})"), age_hours: None, warnings: Vec::new() }
    }
    pub fn is_skipped(&self) -> bool {
        self.state == SourceState::Skipped
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Sources {
    pub inventory: SourceInfo,
    pub live: SourceInfo,
    pub events: SourceInfo,
    pub guard: SourceInfo,
    /// The suite's own history.jsonl: lines that could not be read are counted here, never dropped silently.
    pub history: SourceInfo,
}

/// The user's statement about one drive. Keys this version does not know are kept and written back.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct DriveCfg {
    /// Unset settings are left out of the file (a `null` would be read by the Python suite as a value).
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "crate::lenient::string_opt")]
    pub expected: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "crate::lenient::i64_opt")]
    pub bay: Option<i64>,
    #[serde(rename = "bayConfirmed", skip_serializing_if = "Option::is_none", deserialize_with = "crate::lenient::bool_opt")]
    pub bay_confirmed: Option<bool>,
    #[serde(rename = "limitPercent", skip_serializing_if = "Option::is_none", deserialize_with = "crate::lenient::f64_opt")]
    pub limit_percent: Option<f64>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Limits {
    pub ssd: f64,
    pub boot: f64,
    pub hdd: f64,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { ssd: 85.0, boot: 70.0, hdd: 90.0, extra: BTreeMap::new() }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Config {
    pub limits: Limits,
    #[serde(rename = "staleDays")]
    pub stale_days: f64,
    #[serde(rename = "tempWarnC")]
    pub temp_warn_c: f64,
    #[serde(rename = "eventHours")]
    pub event_hours: u32,
    #[serde(rename = "offlineMaxHours")]
    pub offline_max_hours: f64,
    /// A counter that rose within this many days still alerts, even after the drive inventory has moved on (finding 6).
    #[serde(rename = "riseWindowDays")]
    pub rise_window_days: f64,
    /// USB devices that are the dock itself (matched as text inside the device instance id). Unset means `drops::DEFAULT_DOCK_DEVICES`; it is left out of the file when unset.
    #[serde(rename = "dockDevices", skip_serializing_if = "Option::is_none")]
    pub dock_devices: Option<Vec<String>>,
    /// Which of those carry the disks' data (the USB3 hub): its removal alone says the disks went. Unset means `drops::DEFAULT_DOCK_DATA_DEVICES`; `[]` turns the rule off.
    #[serde(rename = "dockDataDevices", skip_serializing_if = "Option::is_none")]
    pub dock_data_devices: Option<Vec<String>>,
    /// By the drive's identity key (see `model::identity_key`); older files key by plain serial and are still read.
    pub drives: BTreeMap<String, DriveCfg>,
    /// Keys this version does not know are kept and written back, so another version's settings survive a save.
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl Config {
    /// The device patterns that mean "the dock itself".
    pub fn dock_patterns(&self) -> Vec<String> {
        self.dock_devices.clone().unwrap_or_else(|| crate::drops::DEFAULT_DOCK_DEVICES.iter().map(|s| s.to_string()).collect())
    }
    /// The device patterns that carry the disks' data.
    pub fn dock_data_patterns(&self) -> Vec<String> {
        self.dock_data_devices.clone().unwrap_or_else(|| crate::drops::DEFAULT_DOCK_DATA_DEVICES.iter().map(|s| s.to_string()).collect())
    }
}

impl Default for Config {
    fn default() -> Self {
        Config {
            limits: Limits::default(),
            stale_days: 7.0,
            temp_warn_c: 55.0,
            event_hours: 24,
            offline_max_hours: 24.0,
            rise_window_days: 30.0,
            dock_devices: None,
            dock_data_devices: None,
            drives: BTreeMap::new(),
            extra: BTreeMap::new(),
        }
    }
}

/// One SMART reading kept in history.jsonl.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct HistoryRecord {
    pub t: String,
    pub serial: String,
    pub name: String,
    #[serde(rename = "smartDate")]
    pub smart_date: String,
    pub health: String,
    pub summary: String,
    pub counters: BTreeMap<String, i64>,
    #[serde(rename = "usedGB", deserialize_with = "crate::lenient::f64_opt")]
    pub used_gb: Option<f64>,
    #[serde(rename = "freeGB", deserialize_with = "crate::lenient::f64_opt")]
    pub free_gb: Option<f64>,
    /// The drive's identity key, so drives that share a serial keep separate histories. Older lines have none.
    #[serde(skip_serializing_if = "String::is_empty", deserialize_with = "crate::lenient::string_default")]
    pub id: String,
    /// Line format: 2 for lines written by this version. Older lines have none.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "crate::lenient::i64_opt")]
    pub v: Option<i64>,
    /// Real seconds since the Unix epoch when the line was written (`t` is local wall-clock text and can be ambiguous across a clock change).
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "crate::lenient::i64_opt")]
    pub epoch: Option<i64>,
    /// Keys this version does not know are kept if a line is ever rewritten.
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// What a finding or an alert is about, stable across rewordings of its text. New codes may be added; a consumer ignores one it does not know. The wording is `text`, and may change.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "kebab-case")]
pub enum Code {
    PreviousReadingIgnored,
    DifferentDiskAtLetter,
    ExpectedOnlineMissing,
    ExpectedOfflinePresent,
    SmartMissing,
    SmartHealth,
    SmartUnrecognised,
    SmartDateUnusable,
    SmartStale,
    SmartUnchecked,
    BadBlocks,
    CounterRose,
    SpareLow,
    LifeUsed,
    TemperatureHigh,
    OverGuardrail,
    WindowsHealth,
    DriveUnknown,
    DuplicateLetterClaim,
    OfflineLeftOn,
    StorageTrouble,
    ProtectionShort,
    ProtectionEmpty,
    SourceUnreadable,
    SourceWarning,
    SourceSkipped,
    LiveEmpty,
    NoDrives,
    ConfigDamaged,
    WatchStateDamaged,
    HeartbeatDamaged,
    AcksDamaged,
    /// A storage incident (a drop) in the last 24 hours.
    DropRecent,
    /// The dock dropped as a whole more than once in 14 days.
    DockDropsRepeated,
    /// One drive, alone, reset or retried again and again.
    DriveResetsRepeated,
    /// Failed writes were logged for a drive: what was written then may be incomplete.
    FailedWrites,
    /// A drive expected offline is connected while its dock keeps dropping.
    OfflineDriveOnWhileDropping,
    /// The drop history was not kept, could not be read, or has a gap: "no drops" cannot be said.
    DropHistoryUnavailable,
    /// Power-on hours did not keep up with the clock.
    PowerHoursLag,
}

impl Code {
    /// Every code, for tests and for the `explain` view to check it has a row for each.
    pub const ALL: [Code; 39] = [
        Code::PreviousReadingIgnored,
        Code::DifferentDiskAtLetter,
        Code::ExpectedOnlineMissing,
        Code::ExpectedOfflinePresent,
        Code::SmartMissing,
        Code::SmartHealth,
        Code::SmartUnrecognised,
        Code::SmartDateUnusable,
        Code::SmartStale,
        Code::SmartUnchecked,
        Code::BadBlocks,
        Code::CounterRose,
        Code::SpareLow,
        Code::LifeUsed,
        Code::TemperatureHigh,
        Code::OverGuardrail,
        Code::WindowsHealth,
        Code::DriveUnknown,
        Code::DuplicateLetterClaim,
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
}

/// Where a finding's number or state comes from.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Basis {
    /// A SMART reading (taken when `readAt` says, not now).
    Reading,
    /// A query made now.
    Live,
    /// A field of the drive inventory.
    Inventory,
}

/// The structured part of a finding: the numbers and dates its text is made from, so a consumer does not parse the text.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Detail {
    pub value: Option<f64>,
    pub limit: Option<f64>,
    pub from: Option<f64>,
    pub since: Option<String>,
    pub basis: Option<Basis>,
    pub read_at: Option<String>,
}

/// One thing a rule found about a drive. `subject` names what it is about (a counter, a letter), empty when the drive itself is the subject.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Finding {
    pub level: String,
    pub code: Code,
    pub subject: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<f64>,
    /// For a counter that rose: the value it had.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<f64>,
    /// For a counter that rose: the date of the reading it is compared with.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub basis: Option<Basis>,
    /// When the reading behind the number was taken.
    #[serde(rename = "readAt", skip_serializing_if = "Option::is_none")]
    pub read_at: Option<String>,
}

impl Finding {
    pub fn new(level: &str, code: Code, subject: &str, text: impl Into<String>, d: Detail) -> Finding {
        Finding {
            level: level.to_string(),
            code,
            subject: subject.to_string(),
            text: text.into(),
            value: d.value,
            limit: d.limit,
            from: d.from,
            since: d.since,
            basis: d.basis,
            read_at: d.read_at,
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Smart {
    pub health: String,
    pub summary: String,
    pub counters: BTreeMap<String, i64>,
    pub date: String,
    #[serde(rename = "ageHours")]
    pub age_hours: Option<f64>,
    pub stale: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Previous {
    pub summary: String,
    pub date: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Drive {
    pub name: String,
    pub letters: Vec<String>,
    pub model: String,
    pub serial: String,
    #[serde(rename = "type")]
    pub kind_text: String,
    pub bus: String,
    pub role: String,
    pub bay: Option<i64>,
    #[serde(rename = "bayConfirmed")]
    pub bay_confirmed: bool,
    pub expected: String,
    pub connected: bool,
    #[serde(rename = "connectedBasis")]
    pub connected_basis: String,
    pub kind: String,
    #[serde(rename = "sizeGB")]
    pub size_gb: Option<f64>,
    #[serde(rename = "usedGB")]
    pub used_gb: Option<f64>,
    #[serde(rename = "freeGB")]
    pub free_gb: Option<f64>,
    #[serde(rename = "usedPercent")]
    pub used_percent: Option<f64>,
    #[serde(rename = "limitPercent")]
    pub limit_percent: Option<f64>,
    pub bitlocker: String,
    pub smart: Smart,
    pub previous: Previous,
    pub verdict: String,
    #[serde(rename = "doctorVerdict")]
    pub doctor_verdict: String,
    pub notes: String,
    pub findings: Vec<Finding>,
    /// The key settings and history are filed under for this drive: what a consumer keys a row or an acknowledgement on.
    #[serde(rename = "id")]
    pub identity: String,
    /// What each rising-counter rule compared with (the lowest plausible value in the window, and its date). Internal: `explain` shows it.
    #[serde(skip)]
    pub baseline: BTreeMap<String, (i64, String)>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ProtectionSet {
    pub name: Option<String>,
    pub tier: Option<i64>,
    pub status: Option<String>,
    pub have: Option<i64>,
    pub wanted: Option<i64>,
    pub sensitive: bool,
    pub problems: Vec<String>,
    #[serde(rename = "needsAttention")]
    pub needs_attention: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Protection {
    pub ok: bool,
    pub detail: String,
    #[serde(rename = "needsAttention")]
    pub needs_attention: Option<usize>,
    pub sets: Vec<ProtectionSet>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Alert {
    pub level: String,
    pub code: Code,
    /// What the alert is about besides the drive: a counter, a letter, a source. Empty when there is nothing more to say.
    pub subject: String,
    pub drive: String,
    #[serde(rename = "driveId")]
    pub drive_id: String,
    pub text: String,
}

impl Alert {
    /// An alert that belongs to no drive.
    pub fn general(level: &str, code: Code, subject: &str, text: String) -> Alert {
        Alert { level: level.to_string(), code, subject: subject.to_string(), drive: String::new(), drive_id: String::new(), text }
    }
}

/// An acknowledgement that currently covers a finding.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Acknowledged {
    pub id: String,
    pub drive: String,
    pub text: String,
    /// When it lapses by itself.
    pub until: String,
    pub note: String,
    /// It reopens if the finding's number rises above this.
    #[serde(rename = "valueAtAck")]
    pub value_at_ack: Option<f64>,
}

/// The proof of life a scheduled check writes (heartbeat.json), as `status` reports it.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct LastCheck {
    #[serde(rename = "finishedAt")]
    pub finished_at: String,
    #[serde(rename = "ageHours")]
    pub age_hours: Option<f64>,
    /// The last time every input was read; a check that could not read one does not move it.
    #[serde(rename = "lastOkAt")]
    pub last_ok_at: Option<String>,
    #[serde(rename = "lastOkAgeHours")]
    pub last_ok_age_hours: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct ToolInfo {
    pub name: String,
    pub version: String,
}

pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Fleet {
    /// Additive changes keep the number; a removed or retyped key raises it.
    #[serde(rename = "schemaVersion")]
    pub schema_version: u32,
    pub tool: ToolInfo,
    #[serde(rename = "generatedAt")]
    pub generated_at: String,
    /// Real seconds since the Unix epoch, set by the caller (the core does not read the clock).
    #[serde(rename = "generatedAtEpoch")]
    pub generated_at_epoch: Option<i64>,
    pub sources: Sources,
    pub drives: Vec<Drive>,
    pub events: Events,
    pub protection: Protection,
    pub alerts: Vec<Alert>,
    /// Findings the person has acknowledged. They stay in `needsAttention` and in the verdict: an acknowledgement stops reminders, it does not make the fleet fine.
    pub acknowledged: Vec<Acknowledged>,
    /// What the last scheduled check (`jbod watch`) left behind; null when it has never run.
    #[serde(rename = "lastCheck")]
    pub last_check: Option<LastCheck>,
    /// The drop history: incidents, what they were, and whether the history could be read at all.
    pub drops: crate::drops::DropsView,
    /// The complete account of what needs a look and whether the fleet may be called fine (`alerts` is only what interrupts).
    #[serde(flatten)]
    pub summary: crate::attention::Summary,
}
