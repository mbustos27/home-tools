//! The drop ledger's rules. Windows keeps its System log in a circular buffer, so what it says about a dock that drops out is lost within weeks. `jbod watch` appends the storage-relevant events
//! to `drops.jsonl` (the sys crate reads and writes; this module only judges what it is handed), and this module turns the events into incidents, says whether an incident hit the whole
//! enclosure or one drive, ties it to drives where the evidence allows, and states the findings that follow.
//!
//! What it never does: guess. A drive named only by a disk number or a drive letter is named "unconfirmed" unless the event was read within minutes and nothing renumbered the disks since;
//! a disk number from before a restart or a re-enumeration is not resolved to a drive at all; a drive letter is checked against the identity the event itself carries when it carries one, and against
//! the other events of the same start when it carries none; and a history that was not kept, or could not be read, is "unavailable", never "no drops".
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::clock::{parse_local, round1};
use crate::types::{Code, Drive, GuardSet, LiveVolume};

pub const CHAN_SYSTEM: &str = "System";
pub const CHAN_PNP_CONFIG: &str = "Microsoft-Windows-Kernel-PnP/Configuration";
pub const CHAN_PNP_DEVICES: &str = "Microsoft-Windows-Kernel-PnP/Device Management";

/// The System log events the ledger keeps: provider and ids. Both the native query and the classification below are built from this one table (a test pins that they agree).
/// Kernel-Power 42 and 107 (sleep, resume), Kernel-General 12 and 13 (start, shutdown) and User32 1074 (a shutdown or restart was started) are kept so that a dock event next to one of them says so.
pub const SYSTEM_EVENTS: [(&str, &[u32]); 9] = [
    ("disk", &[7, 11, 51, 153, 154, 157, 158]),
    ("UASPStor", &[129]),
    ("storahci", &[129]),
    ("stornvme", &[129]),
    ("Ntfs", &[50, 55]),
    ("Microsoft-Windows-Ntfs", &[50, 55, 140]),
    ("Microsoft-Windows-Kernel-Power", &[41, 42, 107]),
    ("Microsoft-Windows-Kernel-General", &[12, 13]),
    ("User32", &[1074]),
];
/// Kernel-PnP events kept from their own logs: 411 (a device had a problem starting; kept for USB devices) and 1010 (a device was surprise removed; kept for USB devices, which is where a dock's hub and
/// front end show up).
pub const PNP_CONFIG_EVENTS: [u32; 1] = [411];
pub const PNP_DEVICE_EVENTS: [u32; 1] = [1010];
/// The version of the queries above. A ledger written under an older one is read again from the start of each log once (events already kept are not added twice), so the new kinds reach back.
pub const QUERY_VERSION: i64 = 2;

/// Events closer together than this belong to one incident.
pub const GAP_SECS: i64 = 300;
/// A re-enumeration (disk 158) within this long after an operating-system start or a resume is the start, not a drop.
pub const BOOT_WINDOW_SECS: i64 = 300;
/// An incident this close after a start or a resume, or this close before a sleep or a shutdown, is labelled as next to it. A start's own enumeration of the dock's disks is over within about a minute
/// (measured: every disk 158 that follows a start came within 66 s of it, bar a dock switched on later), so this is longer than that and no longer: a dock event minutes after a start is not the start's.
pub const NEAR_POWER_SECS: i64 = 120;
/// An event read within this long, with no renumbering since, has its drive confirmed.
pub const CONFIRM_LAG_SECS: i64 = 600;
/// Ntfs events that name one `\Device\HarddiskVolumeN` are joined to the letter another event of the same start gave that volume only when it was logged within this long.
pub const VOLUME_JOIN_SECS: i64 = 600;
pub const RECENT_HOURS: f64 = 24.0;
pub const REPEAT_DAYS: f64 = 14.0;
/// Whole-enclosure drops (or single-drive incidents of one drive) in the window that make a pattern.
pub const REPEAT_MIN: usize = 2;
/// The schedule is every 4 hours: a ledger not refreshed for twice that and an hour is stale.
pub const STALE_CAPTURE_HOURS: f64 = 9.0;
/// Power-on hours may trail the clock by this much (and 1% of the span) before it is a finding.
pub const LAG_HOURS_MIN: f64 = 6.0;
/// The shortest span between two SMART readings that a power-on-hours comparison is made over.
pub const LAG_SPAN_HOURS: f64 = 48.0;
/// A run of this many identical events in a row is collapsed by `jbod drops --compact`.
pub const COMPACT_MIN_RUN: usize = 20;
/// USB devices that are the dock itself: its hubs and its front end. Matched as text inside the device instance id. Every dock is different, so the list is empty until `dockDevices` in
/// config.json names them. A generic hub (05E3:0610 and 05E3:0625 are in many products) is best named with its instance path, which carries the parent it hangs from.
pub const DEFAULT_DOCK_DEVICES: [&str; 0] = [];
/// Which of the dock's devices carry the disks' data: the USB3 hub every bay hangs behind. Its removal alone says the disks went; `dockDataDevices` in config.json names it (empty: the rule is off).
pub const DEFAULT_DOCK_DATA_DEVICES: [&str; 0] = [];
pub const ENCLOSURE_DOCK: &str = "dock";

/// What an event means for this suite.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// The storage driver reset a device that did not answer (UASPStor, storahci, stornvme 129).
    Reset,
    /// A command had to be retried (disk 153).
    Retry,
    /// An error was detected on a device during a paging operation (disk 51): a read or a write.
    Paging,
    /// disk 7 or 11 or 154: an I/O or controller error.
    IoError,
    /// disk 157: a disk was removed without warning.
    Removed,
    /// Ntfs 50 or 140: data could not be written.
    FailedWrite,
    /// Ntfs 55: the file system structure is corrupt.
    FsCorrupt,
    /// A USB device failed to start (Kernel-PnP 411).
    Enumeration,
    /// A USB device was surprise removed (Kernel-PnP 1010).
    UsbRemoved,
    /// Windows saw disks with the same identifiers again (disk 158): logged at every start and whenever the dock's disks come back.
    Reenumerated,
    /// The operating system started (Kernel-General 12). Not trouble: it separates a restart from a return.
    Boot,
    /// The PC lost power or crashed (Kernel-Power 41, logged at the next start).
    PowerLoss,
    /// The PC went to sleep (Kernel-Power 42).
    Sleep,
    /// The PC woke from sleep (Kernel-Power 107).
    Resume,
    /// The PC was shut down or a shutdown or restart was started (Kernel-General 13, User32 1074).
    Shutdown,
    /// An event of the log that the suite could not read; only its record id is kept.
    Unparsed,
}

/// The provider and id the ledger gives a line for an event it could not read.
pub const UNPARSED_PROVIDER: &str = "jbod-ledger";
pub const UNPARSED_ID: u32 = 1;

pub fn kind_of(provider: &str, id: u32) -> Option<Kind> {
    Some(match (provider, id) {
        ("UASPStor" | "storahci" | "stornvme", 129) => Kind::Reset,
        ("disk", 153) => Kind::Retry,
        ("disk", 51) => Kind::Paging,
        ("disk", 7 | 11 | 154) => Kind::IoError,
        ("disk", 157) => Kind::Removed,
        ("disk", 158) => Kind::Reenumerated,
        ("Ntfs" | "Microsoft-Windows-Ntfs", 50 | 140) => Kind::FailedWrite,
        ("Ntfs" | "Microsoft-Windows-Ntfs", 55) => Kind::FsCorrupt,
        ("Microsoft-Windows-Kernel-Power", 41) => Kind::PowerLoss,
        ("Microsoft-Windows-Kernel-Power", 42) => Kind::Sleep,
        ("Microsoft-Windows-Kernel-Power", 107) => Kind::Resume,
        ("Microsoft-Windows-Kernel-General", 12) => Kind::Boot,
        ("Microsoft-Windows-Kernel-General", 13) | ("User32", 1074) => Kind::Shutdown,
        ("Microsoft-Windows-Kernel-PnP", 411) => Kind::Enumeration,
        ("Microsoft-Windows-Kernel-PnP", 1010) => Kind::UsbRemoved,
        (UNPARSED_PROVIDER, UNPARSED_ID) => Kind::Unparsed,
        _ => return None,
    })
}

/// One kept event: a line of `drops.jsonl`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct LedgerEvent {
    /// Line format.
    pub v: i64,
    /// The log it came from; a record id is only unique within one log (and within one life of it: a cleared log starts over).
    pub chan: String,
    pub rid: i64,
    /// Real seconds since the Unix epoch.
    pub epoch: i64,
    /// Local wall-clock text of the event.
    pub t: String,
    pub provider: String,
    pub id: u32,
    /// The event's own data values (a device path, a volume letter, a device instance id), without lengths and empties.
    pub data: Vec<String>,
    /// When the suite read it (epoch); 0 for an event read now and not yet kept.
    pub captured: i64,
    /// The drives the event named, resolved when it was read. Letters are not trusted from here (they are derived again from the raw event); disk numbers cannot be, so these stand for them.
    pub who: Vec<Who>,
    /// A compacted line stands for this many identical events in a row (0: an ordinary line of one event); `rid` and `epoch` are the first of them, `end_rid` and `end_epoch` the last.
    #[serde(skip_serializing_if = "is_zero")]
    pub n: u32,
    #[serde(skip_serializing_if = "is_zero_i")]
    pub end_rid: i64,
    #[serde(skip_serializing_if = "is_zero_i")]
    pub end_epoch: i64,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}
fn is_zero_i(n: &i64) -> bool {
    *n == 0
}

/// A drive an event was tied to.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Who {
    pub id: String,
    pub name: String,
    /// What the tie rests on: "volume R:" or "disk 3".
    pub by: String,
    /// True only when the event was read within minutes and nothing renumbered the disks since.
    pub confirmed: bool,
}

impl LedgerEvent {
    /// What makes an event one event: its log, its record id and when it happened (a log that was cleared hands the same record ids out again).
    pub fn key(&self) -> String {
        // an unread event has no time of its own: it is kept once per record id however often it is found
        if self.kind() == Some(Kind::Unparsed) { format!("{}#{}@unparsed", self.chan, self.rid) } else { format!("{}#{}@{}", self.chan, self.rid, self.epoch) }
    }
    pub fn kind(&self) -> Option<Kind> {
        kind_of(&self.provider, self.id)
    }
    pub fn name(&self) -> String {
        format!("{} {}", self.provider, self.id)
    }
    /// How many events the line stands for.
    pub fn weight(&self) -> u32 {
        self.n.max(1)
    }
    /// The time of the last event the line stands for.
    pub fn last_epoch(&self) -> i64 {
        self.epoch.max(self.end_epoch)
    }
    /// The first data value that is a drive letter ("R:" or "R:\$Mft").
    pub fn letter(&self) -> Option<String> {
        self.data.iter().find_map(|d| letter_of(d))
    }
    /// The disk number of a `\Device\HarddiskN\DRm` path.
    pub fn disk(&self) -> Option<i64> {
        self.data.iter().find_map(|d| number_after(d, "\\device\\harddisk"))
    }
    /// The number of a `\Device\HarddiskVolumeN` path (a volume as one start of Windows numbers it).
    pub fn volume(&self) -> Option<i64> {
        self.data.iter().find_map(|d| number_after(d, "\\device\\harddiskvolume"))
    }
    /// The number of a `\Device\RaidPortN` path.
    pub fn port(&self) -> Option<i64> {
        self.data.iter().find_map(|d| number_after(d, "\\device\\raidport"))
    }
    /// The device instance id of a Kernel-PnP event.
    pub fn instance(&self) -> Option<&str> {
        if self.provider == "Microsoft-Windows-Kernel-PnP" { self.data.first().map(String::as_str) } else { None }
    }
    /// The make and model an Ntfs 140 event carries about the device (the values after the volume's GUID: vendor, product, a revision, a serial).
    pub fn device_model(&self) -> Option<(String, String)> {
        if self.kind() != Some(Kind::FailedWrite) || self.id != 140 {
            return None;
        }
        let g = self.data.iter().position(|d| d.len() >= 36 && d.starts_with('{') && d.ends_with('}'))?;
        let vendor = self.data.get(g + 1)?.trim().to_string();
        let product = self.data.get(g + 2)?.trim().to_string();
        (!product.is_empty()).then_some((vendor, product))
    }
    /// The unread event a line stands for.
    pub fn unparsed(chan: &str, rid: i64, captured: i64, t: &str, why: &str) -> LedgerEvent {
        LedgerEvent {
            v: 1,
            chan: chan.to_string(),
            rid,
            epoch: captured,
            t: t.to_string(),
            provider: UNPARSED_PROVIDER.to_string(),
            id: UNPARSED_ID,
            data: vec![why.to_string()],
            captured,
            ..Default::default()
        }
    }
}

fn letter_of(s: &str) -> Option<String> {
    let b = s.as_bytes();
    (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b.len() == 2 || b[2] == b'\\')).then(|| s[..1].to_ascii_uppercase())
}

fn number_after(s: &str, prefix: &str) -> Option<i64> {
    let low = s.to_ascii_lowercase();
    let rest = low.strip_prefix(prefix)?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let after = &rest[digits.len()..];
    (!digits.is_empty() && (after.is_empty() || after.starts_with('\\'))).then(|| digits.parse().ok()).flatten()
}

pub fn is_dock_device(instance: &str, patterns: &[String]) -> bool {
    let u = instance.to_ascii_uppercase();
    patterns.iter().any(|p| !p.is_empty() && u.contains(&p.to_ascii_uppercase()))
}

/// The devices that are the dock: all of them, and those that carry the disks' data.
#[derive(Debug, Clone, PartialEq)]
pub struct DockSpec {
    pub devices: Vec<String>,
    pub data: Vec<String>,
}

impl DockSpec {
    pub fn defaults() -> DockSpec {
        DockSpec {
            devices: DEFAULT_DOCK_DEVICES.iter().map(|s| s.to_string()).collect(),
            data: DEFAULT_DOCK_DATA_DEVICES.iter().map(|s| s.to_string()).collect(),
        }
    }
    pub fn is_dock(&self, instance: &str) -> bool {
        is_dock_device(instance, &self.devices)
    }
    pub fn is_data(&self, instance: &str) -> bool {
        is_dock_device(instance, &self.data)
    }
}

// ---------------------------------------------------------------------------------------------------------------------------------------------------------------------- reading an event

/// What an event's XML says, before the suite adds when it was read and who it concerns.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedEvent {
    pub rid: i64,
    pub epoch: i64,
    pub provider: String,
    pub id: u32,
    pub data: Vec<String>,
}

const SQ: char = '\u{27}';
const DQ: char = '\u{22}';

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// The value of attribute `name` inside the first tag that starts with `tag` ("<Provider", "Name").
fn attr(xml: &str, tag: &str, name: &str) -> Option<String> {
    let at = xml.find(tag)?;
    let end = at + xml[at..].find('>')?;
    let inside = &xml[at..end];
    for quote in [SQ, DQ] {
        let key = format!("{name}={quote}");
        if let Some(k) = inside.find(&key) {
            let from = k + key.len();
            let len = inside[from..].find(quote)?;
            return Some(unescape(&inside[from..from + len]));
        }
    }
    None
}

fn element_text(xml: &str, tag: &str) -> Option<String> {
    let at = xml.find(tag)?;
    let open = at + xml[at..].find('>')?;
    let close = open + xml[open..].find('<')?;
    Some(xml[open + 1..close].trim().to_string())
}

/// The record id of an event's XML, when the rest of it cannot be read (an unreadable event is still kept by its id).
pub fn record_id_of(xml: &str) -> Option<i64> {
    element_text(xml, "<EventRecordID")?.parse().ok()
}

/// The values of the event's `<Data>` elements: unnamed or named, in order; a name ending in "Length" and empty values are left out, long values are cut at 120 characters, at most 10 are kept.
fn data_values(xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(at) = rest.find("<Data") {
        let after = &rest[at + 5..];
        if !(after.starts_with('>') || after.starts_with(' ') || after.starts_with('/')) {
            rest = after;
            continue;
        }
        let Some(open) = after.find('>') else { break };
        let tag = &after[..open];
        if tag.ends_with('/') {
            rest = &after[open + 1..];
            continue;
        }
        let name = attr(&format!("<Data{tag}>"), "<Data", "Name").unwrap_or_default();
        let body = &after[open + 1..];
        let Some(close) = body.find("</Data>") else { break };
        let value = unescape(body[..close].trim());
        rest = &body[close + 7..];
        if name.ends_with("Length") || value.is_empty() {
            continue;
        }
        out.push(value.chars().take(120).collect::<String>());
        if out.len() >= 10 {
            break;
        }
    }
    out
}

/// `2026-11-12T23:24:06.7657612Z` as real seconds.
pub fn utc_epoch(stamp: &str) -> Option<i64> {
    parse_local(stamp.get(..19)?)
}

pub fn parse_event_xml(xml: &str) -> Option<ParsedEvent> {
    Some(ParsedEvent {
        provider: attr(xml, "<Provider", "Name")?,
        id: element_text(xml, "<EventID")?.parse().ok()?,
        rid: element_text(xml, "<EventRecordID")?.parse().ok()?,
        epoch: utc_epoch(&attr(xml, "<TimeCreated", "SystemTime")?)?,
        data: data_values(xml),
    })
}

/// Whether the ledger keeps this event. A Kernel-PnP event is kept only for a USB device (a disk, a hub, a front end), not for every software device Windows adds and removes.
pub fn keeps(provider: &str, id: u32, data: &[String]) -> bool {
    match kind_of(provider, id) {
        Some(Kind::Enumeration | Kind::UsbRemoved) => data.first().is_some_and(|d| d.to_ascii_uppercase().starts_with("USB") && d.chars().nth(3) == Some('\\')),
        Some(Kind::Unparsed) => false,
        Some(_) => true,
        None => false,
    }
}

// ---------------------------------------------------------------------------------------------------------------------------------------------------------------------- who an event is about

#[derive(Debug, Clone, PartialEq)]
pub struct DriveRef {
    pub id: String,
    pub name: String,
    pub serial: String,
    pub model: String,
    pub letters: Vec<String>,
    pub enclosure: Option<String>,
    pub expected: String,
}

/// The connected drives as they are now: by letter, by disk number, by enclosure.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Directory {
    pub refs: Vec<DriveRef>,
    by_letter: BTreeMap<String, usize>,
    by_disk: BTreeMap<i64, usize>,
}

/// A drive sits in the dock when Windows reports it with a bridge serial every dock bridge shares (the known one, or any serial two connected USB disks both report).
fn enclosure_of(letters: &[String], d: &Drive, bridge_of_letter: &BTreeMap<String, String>, bridge_count: &BTreeMap<String, usize>) -> Option<String> {
    let bridge = letters.iter().find_map(|l| bridge_of_letter.get(&l.to_ascii_uppercase())).cloned().unwrap_or_else(|| d.serial.clone());
    let shared = crate::model::SHARED_BRIDGE_SERIALS.contains(&bridge.as_str())
        || (!bridge.is_empty() && bridge_count.get(&bridge).copied().unwrap_or(0) > 1 && d.bus.eq_ignore_ascii_case("USB"));
    shared.then(|| ENCLOSURE_DOCK.to_string())
}

impl Directory {
    pub fn build(drives: &[Drive], live: &[LiveVolume]) -> Directory {
        let disk_of_letter: BTreeMap<String, i64> = live.iter().filter_map(|v| v.disk_number.map(|n| (v.letter.to_ascii_uppercase(), n))).collect();
        let bridge_of_letter: BTreeMap<String, String> =
            live.iter().filter_map(|v| v.serial.clone().filter(|s| !s.is_empty()).map(|s| (v.letter.to_ascii_uppercase(), s))).collect();
        // how many drives report each serial: a serial two disks share is a bridge, not a disk
        let mut bridge_count: BTreeMap<String, usize> = BTreeMap::new();
        for d in drives.iter().filter(|d| d.connected) {
            if let Some(s) = d.letters.iter().find_map(|l| bridge_of_letter.get(&l.to_ascii_uppercase())) {
                *bridge_count.entry(s.clone()).or_default() += 1;
            }
        }
        let mut dir = Directory::default();
        for d in drives.iter().filter(|d| d.connected) {
            let idx = dir.refs.len();
            dir.refs.push(DriveRef {
                id: d.identity.clone(),
                name: d.name.clone(),
                serial: d.serial.clone(),
                model: d.model.clone(),
                letters: d.letters.clone(),
                enclosure: enclosure_of(&d.letters, d, &bridge_of_letter, &bridge_count),
                expected: d.expected.clone(),
            });
            for l in &d.letters {
                let l = l.to_ascii_uppercase();
                if let Some(n) = disk_of_letter.get(&l) {
                    dir.by_disk.entry(*n).or_insert(idx);
                }
                dir.by_letter.entry(l).or_insert(idx);
            }
        }
        dir
    }
    pub fn by_id(&self, id: &str) -> Option<&DriveRef> {
        self.refs.iter().find(|r| r.id == id)
    }
    pub fn in_enclosure(&self, enclosure: &str) -> Vec<&DriveRef> {
        self.refs.iter().filter(|r| r.enclosure.as_deref() == Some(enclosure)).collect()
    }
    fn holder(&self, letter: &str) -> Option<&DriveRef> {
        self.by_letter.get(letter).map(|i| &self.refs[*i])
    }
}

fn norm(s: &str) -> String {
    s.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase()
}

/// Whether a drive of this model is the device an event names (the make and model Windows put in the event).
fn model_matches(drive_model: &str, vendor: &str, product: &str) -> bool {
    let (m, p, full) = (norm(drive_model), norm(product), norm(&format!("{vendor}{product}")));
    p.len() >= 4 && !m.is_empty() && (m.contains(&p) || full.contains(&m))
}

/// What the suite knows about the order of things, built from every event in hand: the moments after which disk numbers can mean something else, the operating-system starts (which
/// renumber `\Device\HarddiskVolumeN` too) and the letters Ntfs 140 events gave to a numbered volume.
#[derive(Debug, Clone, Default)]
pub struct Ctx {
    marks: Vec<i64>,
    boots: Vec<i64>,
    volumes: Vec<VolEntry>,
}

#[derive(Debug, Clone)]
struct VolEntry {
    epoch: i64,
    session: usize,
    volume: i64,
    letter: String,
    model: Option<(String, String)>,
}

impl Ctx {
    pub fn new(events: &[LedgerEvent]) -> Ctx {
        Ctx::build(events.iter())
    }
    pub fn build<'a>(events: impl Iterator<Item = &'a LedgerEvent>) -> Ctx {
        let all: Vec<&LedgerEvent> = events.collect();
        let mut marks: Vec<i64> = all.iter().filter(|e| matches!(e.kind(), Some(Kind::Boot | Kind::Reenumerated))).map(|e| e.epoch).collect();
        marks.sort_unstable();
        let mut boots: Vec<i64> = all.iter().filter(|e| e.kind() == Some(Kind::Boot)).map(|e| e.epoch).collect();
        boots.sort_unstable();
        let mut ctx = Ctx { marks, boots, volumes: Vec::new() };
        for e in all.iter().filter(|e| e.kind() == Some(Kind::FailedWrite)) {
            if let (Some(letter), Some(volume)) = (e.letter(), e.volume()) {
                ctx.volumes.push(VolEntry { epoch: e.epoch, session: ctx.session(e.epoch), volume, letter, model: e.device_model() });
            }
        }
        ctx
    }
    /// Which start of Windows an instant belongs to (volume numbers mean one thing per start).
    fn session(&self, t: i64) -> usize {
        self.boots.partition_point(|b| *b <= t)
    }
    /// The letter (and the model, when the joining event names one) that other events of the same start gave to the volume this event names.
    fn join_volume(&self, e: &LedgerEvent) -> Option<(String, Option<(String, String)>)> {
        let volume = e.volume()?;
        let session = self.session(e.epoch);
        let near: Vec<&VolEntry> =
            self.volumes.iter().filter(|v| v.volume == volume && v.session == session && (v.epoch - e.epoch).abs() <= VOLUME_JOIN_SECS).collect();
        let first = near.iter().min_by_key(|v| (v.epoch - e.epoch).abs())?;
        // two letters for one number within minutes: it cannot be told which
        near.iter().all(|v| v.letter == first.letter).then(|| (first.letter.clone(), near.iter().find_map(|v| v.model.clone())))
    }
    /// The moments after which disk numbers can mean something else.
    pub fn renumber_points(&self) -> &[i64] {
        &self.marks
    }
    /// Test hook: a context with these renumbering moments.
    pub fn with_marks(marks: &[i64]) -> Ctx {
        Ctx { marks: marks.to_vec(), ..Default::default() }
    }
}

/// Moments after which disk numbers (and, less often, letters) can mean something else: every operating-system start and every re-enumeration of the dock's disks.
pub fn renumber_points(events: &[LedgerEvent]) -> Vec<i64> {
    Ctx::new(events).marks
}

/// A volume that an event named and no drive could be named for, and why.
#[derive(Debug, Clone, PartialEq)]
pub struct Unresolved {
    pub volume: String,
    pub why: String,
}

/// Who an event is about: the drives it could be tied to, or the reason a volume it names could not be.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Attribution {
    pub who: Vec<Who>,
    pub unresolved: Option<Unresolved>,
}

fn is_tied_kind(k: Option<Kind>) -> bool {
    matches!(k, Some(Kind::Paging | Kind::Retry | Kind::IoError | Kind::Removed | Kind::FailedWrite | Kind::FsCorrupt))
}

fn is_volume_kind(k: Option<Kind>) -> bool {
    matches!(k, Some(Kind::FailedWrite | Kind::FsCorrupt))
}

/// The drive an event names, resolved against the drives as they are at `read_at`.
/// A disk number is looked up only when nothing renumbered the disks between the event and `read_at` (otherwise the number meant another disk then, and no drive is named).
/// A volume letter is checked against what the event itself says about the device (the make and model of an Ntfs 140), or, for an event that names only `\Device\HarddiskVolumeN`, the letter other
/// events of the same start gave that number; a letter that contradicts the drive holding it now is voided and is never carried over. `confirmed` needs a read within `CONFIRM_LAG_SECS` and no renumbering since.
pub fn attribute(e: &LedgerEvent, dir: &Directory, ctx: &Ctx, read_at: i64) -> Attribution {
    let kind = e.kind();
    if !is_tied_kind(kind) {
        return Attribution::default();
    }
    let since = ctx.marks.iter().any(|m| *m > e.epoch && *m <= read_at);
    let confirmed = !since && read_at - e.epoch <= CONFIRM_LAG_SECS;
    let who =
        |r: &DriveRef, by: String, confirmed: bool| Attribution { who: vec![Who { id: r.id.clone(), name: r.name.clone(), by, confirmed }], unresolved: None };
    if !is_volume_kind(kind) {
        if let Some(n) = e.disk()
            && !since
            && let Some(i) = dir.by_disk.get(&n)
        {
            return who(&dir.refs[*i], format!("disk {n}"), confirmed);
        }
        return Attribution::default();
    }
    // a failed write or a damaged file system names a volume: by letter, or by a volume number that other events of the same start gave a letter
    let (letter, model, joined) = match e.letter() {
        Some(l) => (l, e.device_model(), false),
        None => match ctx.join_volume(e) {
            Some((l, m)) => (l, m, true),
            None => {
                let v = e.volume().map(|n| format!("\\Device\\HarddiskVolume{n}")).unwrap_or_else(|| "an unnamed volume".to_string());
                return Attribution {
                    who: Vec::new(),
                    unresolved: Some(Unresolved { volume: v, why: "no letter is known for this volume number in this start of Windows".to_string() }),
                };
            }
        },
    };
    let how =
        if joined { format!("volume {letter}: (joined through \\Device\\HarddiskVolume{})", e.volume().unwrap_or(0)) } else { format!("volume {letter}:") };
    let holder = dir.holder(&letter);
    match model {
        None => match holder {
            Some(r) => who(r, how, confirmed),
            None => Attribution {
                who: Vec::new(),
                unresolved: Some(Unresolved {
                    volume: format!("{letter}:"),
                    why: format!("no connected drive holds {letter}: now and the event names nothing else about the device"),
                }),
            },
        },
        Some((vendor, product)) => {
            let named = format!("{vendor} {product}").trim().to_string();
            if let Some(r) = holder.filter(|r| model_matches(&r.model, &vendor, &product)) {
                return who(r, format!("{how} and the model the event names ({named})"), confirmed);
            }
            // the letter contradicts the event's own device: the letter belonged to another drive then
            let candidates: Vec<&DriveRef> = dir.refs.iter().filter(|r| model_matches(&r.model, &vendor, &product)).collect();
            if candidates.len() == 1 {
                let c = candidates[0];
                return who(c, format!("the model the event names ({named}); {letter}: is held by another drive now"), false);
            }
            let now = holder.map(|h| format!("{} ({})", h.name, h.model)).unwrap_or_else(|| "no connected drive".to_string());
            Attribution {
                who: Vec::new(),
                unresolved: Some(Unresolved {
                    volume: format!("{letter}: ({named})"),
                    why: format!("the event names {named} and {letter}: is held by {now} now; {} connected drive(s) have that model", candidates.len()),
                }),
            }
        }
    }
}

/// The tie an event has at read time.
/// - A disk number cannot be derived later: the tie stored when the event was read stands for it.
/// - An event that names the device's make and model (an Ntfs 140) is derived again from the raw event: the model does not move with letters, so a tie stored when the letter meant another drive
///   does not stand. Where the stored tie and the derived one name the same drive, the stored `confirmed` stands.
/// - An event that names only a letter (or a volume number joined to one) has nothing but the letter: today's letters are not evidence about then. A confirmed stored tie (read within minutes, no
///   renumbering since) stands; an unconfirmed one stands only while the letter still names the same drive, and when it names another the volume is unresolved rather than blamed on either.
fn tie(e: &LedgerEvent, dir: &Directory, ctx: &Ctx, now: i64) -> Attribution {
    if e.captured > 0 && !is_volume_kind(e.kind()) {
        return Attribution { who: e.who.clone(), unresolved: None };
    }
    let names_model = e.device_model().is_some() || ctx.join_volume(e).is_some_and(|(_, m)| m.is_some());
    if e.captured > 0
        && !names_model
        && let Some(stored) = e.who.first()
        && stored.confirmed
    {
        return Attribution { who: e.who.clone(), unresolved: None };
    }
    let mut a = attribute(e, dir, ctx, now);
    if e.captured > 0 && !names_model {
        let stored = e.who.first();
        let derived = a.who.first();
        if stored.map(|s| s.id.as_str()) != derived.map(|d| d.id.as_str()) && (stored.is_some() || derived.is_some()) {
            let volume = e
                .letter()
                .map(|l| format!("{l}:"))
                .or_else(|| e.volume().map(|n| format!("\\Device\\HarddiskVolume{n}")))
                .unwrap_or_else(|| "an unnamed volume".to_string());
            let then = stored.map(|s| s.name.clone()).unwrap_or_else(|| "no connected drive".to_string());
            let now_holder = derived.map(|d| d.name.clone()).unwrap_or_else(|| "no connected drive".to_string());
            return Attribution {
                who: Vec::new(),
                unresolved: Some(Unresolved {
                    volume,
                    why: format!(
                        "it named {then} when the event was read (unconfirmed) and names {now_holder} now; the event names nothing else about the device"
                    ),
                }),
            };
        }
    }
    if e.captured > 0
        && let (Some(stored), Some(derived)) = (e.who.first(), a.who.first_mut())
        && stored.id == derived.id
    {
        derived.confirmed = stored.confirmed;
    }
    a
}

/// Resolve the events that were just read: sets `captured` and `who`. `known` is every event the markers should be taken from (the ledger and these).
pub fn attribute_new(fresh: &mut [LedgerEvent], known: &[LedgerEvent], dir: &Directory, read_at: i64) {
    let ctx = Ctx::build(known.iter().chain(fresh.iter()));
    for e in fresh.iter_mut() {
        e.captured = read_at;
        e.who = attribute(e, dir, &ctx, read_at).who;
    }
}

// ---------------------------------------------------------------------------------------------------------------------------------------------------------------------- incidents

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Scope {
    /// The dock's USB hub or front end was removed and the disks behind it logged it (two or more of them came back or were removed, or an I/O or file system error), or the hub every bay hangs behind went.
    WholeEnclosure,
    SingleDrive,
    /// Two or more drives hit together (in one dock, or not).
    SeveralDrives,
    /// Storage trouble with no drive that could be resolved.
    Unattributed,
    /// The PC lost power or crashed.
    HostPower,
    /// A device on the dock's side (a hub or the front end) was removed and came back with no disk event logged: the disks are not shown to have dropped. Listed, never counted as a drop.
    DockSide,
    /// Two or more disks came back together with no removal, error or restart logged: the dock was switched on or reseated. Listed, never counted as a drop.
    DockReturn,
    /// Dock-side events within minutes of a start, a resume, a sleep or a shutdown, which take the dock's devices away and bring them back. Listed, never counted as a drop.
    PowerTransition,
}

impl Scope {
    /// Whether an incident of this kind is a drop: counted, and reported as one.
    pub fn is_drop(self) -> bool {
        matches!(self, Scope::WholeEnclosure | Scope::SingleDrive | Scope::SeveralDrives | Scope::Unattributed)
    }
    pub fn name(self) -> &'static str {
        match self {
            Scope::WholeEnclosure => "whole-enclosure",
            Scope::SingleDrive => "single-drive",
            Scope::SeveralDrives => "several-drives",
            Scope::Unattributed => "unattributed",
            Scope::HostPower => "host-power",
            Scope::DockSide => "dock-side",
            Scope::DockReturn => "dock-return",
            Scope::PowerTransition => "power-transition",
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Affected {
    pub id: String,
    pub name: String,
    pub serial: String,
    /// What the tie rests on.
    pub by: String,
    pub confirmed: bool,
    /// True when the drive is listed because it sits in the removed dock now, not because an event named it.
    #[serde(default)]
    pub inferred: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Incident {
    #[serde(rename = "startEpoch")]
    pub start_epoch: i64,
    #[serde(rename = "endEpoch")]
    pub end_epoch: i64,
    pub start: String,
    pub end: String,
    pub scope: Scope,
    /// "provider id" to how many.
    pub counts: BTreeMap<String, u32>,
    pub events: usize,
    /// Device instance ids of the dock's hubs or front end that were removed.
    #[serde(rename = "enclosureRemoved")]
    pub enclosure_removed: Vec<String>,
    pub drives: Vec<Affected>,
    /// Disk numbers named by an event that could not be resolved to a drive.
    #[serde(rename = "unresolvedDisks")]
    pub unresolved_disks: Vec<i64>,
    /// Volumes named by a failed write that could not be tied to a drive.
    #[serde(rename = "unresolvedVolumes")]
    pub unresolved_volumes: Vec<String>,
    /// Reset and retry events (UASPStor 129, disk 153).
    pub resets: u32,
    /// Failed-write events (Ntfs 50, 140, 55).
    #[serde(rename = "failedWrites")]
    pub failed_writes: u32,
    /// Set when the incident sits next to a start, resume, sleep or shutdown of the PC.
    pub around: Option<String>,
    /// Why the scope is what it is, in words.
    pub basis: String,
}

fn is_trouble(k: Kind) -> bool {
    !matches!(k, Kind::Boot | Kind::PowerLoss | Kind::Sleep | Kind::Resume | Kind::Shutdown | Kind::Unparsed)
}

fn local_t(t: &str) -> String {
    t.get(..16).unwrap_or(t).replace('T', " ")
}

fn sorted(events: &[LedgerEvent]) -> Vec<&LedgerEvent> {
    let mut v: Vec<&LedgerEvent> = events.iter().filter(|e| e.kind().is_some()).collect();
    v.sort_by_key(|e| (e.epoch, e.chan.clone(), e.rid));
    v
}

fn weight_of(group: &[&LedgerEvent], k: Kind) -> u32 {
    group.iter().filter(|e| e.kind() == Some(k)).fold(0u32, |n, e| n.saturating_add(e.weight()))
}

/// A start, resume, sleep or shutdown of the PC.
struct Mark {
    epoch: i64,
    kind: Kind,
    at: String,
}

/// Group the events into incidents.
pub fn incidents(events: &[LedgerEvent], dir: &Directory, dock: &DockSpec, now: i64) -> Vec<Incident> {
    let ctx = Ctx::new(events);
    incidents_with(events, &ctx, dir, dock, now)
}

pub fn incidents_with(events: &[LedgerEvent], ctx: &Ctx, dir: &Directory, dock: &DockSpec, now: i64) -> Vec<Incident> {
    let all = sorted(events);
    let power: Vec<Mark> = all
        .iter()
        .filter(|e| matches!(e.kind(), Some(Kind::Boot | Kind::Resume | Kind::Sleep | Kind::Shutdown)))
        .map(|e| Mark { epoch: e.epoch, kind: e.kind().unwrap_or(Kind::Boot), at: e.t.get(11..16).unwrap_or("").to_string() })
        .collect();
    let started = |t: i64| {
        power.iter().filter(|m| matches!(m.kind, Kind::Boot | Kind::Resume) && t >= m.epoch && t - m.epoch <= BOOT_WINDOW_SECS).max_by_key(|m| m.epoch)
    };
    let mut out: Vec<Incident> = Vec::new();

    // storage incidents: trouble events, close in time
    // (a mouse receiver or a keyboard being unplugged is not a drop: only the dock's own devices count)
    let trouble: Vec<&LedgerEvent> = all
        .iter()
        .copied()
        .filter(|e| e.kind().is_some_and(is_trouble))
        .filter(|e| e.kind() != Some(Kind::UsbRemoved) || e.instance().is_some_and(|i| dock.is_dock(i)))
        .collect();
    let mut group: Vec<&LedgerEvent> = Vec::new();
    let mut groups: Vec<Vec<&LedgerEvent>> = Vec::new();
    let mut last_seen = 0_i64;
    for e in trouble {
        if !group.is_empty() && e.epoch - last_seen > GAP_SECS {
            groups.push(std::mem::take(&mut group));
        }
        last_seen = if group.is_empty() { e.last_epoch() } else { last_seen.max(e.last_epoch()) };
        group.push(e);
    }
    if !group.is_empty() {
        groups.push(group);
    }
    for g in groups {
        // a group made only of re-enumerations that follow a start is the start, not a drop
        let real: Vec<&LedgerEvent> = g.iter().copied().filter(|e| !(e.kind() == Some(Kind::Reenumerated) && started(e.epoch).is_some())).collect();
        if real.is_empty() {
            continue;
        }
        // one disk showing up again, with nothing else logged, is a disk being plugged in, not a drop
        let lone_return = real.iter().all(|e| e.kind() == Some(Kind::Reenumerated)) && real.iter().filter_map(|e| e.disk()).collect::<BTreeSet<_>>().len() < 2;
        if lone_return {
            continue;
        }
        out.push(build_incident(&real, ctx, dir, dock, &power, now));
    }

    // the PC itself losing power
    for e in all.iter().filter(|e| e.kind() == Some(Kind::PowerLoss)) {
        out.push(Incident {
            start_epoch: e.epoch,
            end_epoch: e.epoch,
            start: e.t.clone(),
            end: e.t.clone(),
            scope: Scope::HostPower,
            counts: BTreeMap::from([(e.name(), 1)]),
            events: 1,
            enclosure_removed: Vec::new(),
            drives: Vec::new(),
            unresolved_disks: Vec::new(),
            unresolved_volumes: Vec::new(),
            resets: 0,
            failed_writes: 0,
            around: None,
            basis: "Kernel-Power 41: the system restarted without a clean shutdown (logged at the next start)".to_string(),
        });
    }
    out.sort_by_key(|i| (i.start_epoch, i.end_epoch));
    out
}

fn build_incident(real: &[&LedgerEvent], ctx: &Ctx, dir: &Directory, dock: &DockSpec, power: &[Mark], now: i64) -> Incident {
    let first = real[0];
    let last_epoch = real.iter().map(|e| e.last_epoch()).max().unwrap_or(first.epoch);
    let last = real.iter().max_by_key(|e| e.last_epoch()).copied().unwrap_or(first);
    let mut counts: BTreeMap<String, u32> = BTreeMap::new();
    for e in real {
        let c = counts.entry(e.name()).or_default();
        *c = c.saturating_add(e.weight());
    }
    let removal_events: Vec<&LedgerEvent> = real.iter().copied().filter(|e| e.kind() == Some(Kind::UsbRemoved)).collect();
    let mut removed: Vec<String> = removal_events.iter().filter_map(|e| e.instance()).filter(|i| dock.is_dock(i)).map(str::to_string).collect();
    removed.sort();
    removed.dedup();
    let data_removed = removal_events.iter().filter_map(|e| e.instance()).any(|i| dock.is_data(i));
    // drives: what was resolved when the event was read (disk numbers), or derived now from the raw event (letters and volumes)
    let mut drives: Vec<Affected> = Vec::new();
    let mut unresolved: BTreeSet<i64> = BTreeSet::new();
    let mut unresolved_volumes: BTreeSet<String> = BTreeSet::new();
    for e in real.iter().filter(|e| e.kind().is_some_and(|k| k != Kind::UsbRemoved)) {
        let a = tie(e, dir, ctx, now);
        if a.who.is_empty()
            && e.letter().is_none()
            && let Some(n) = e.disk()
        {
            unresolved.insert(n);
        }
        if let Some(u) = a.unresolved {
            unresolved_volumes.insert(u.volume);
        }
        for w in a.who {
            match drives.iter_mut().find(|a| a.id == w.id) {
                Some(a) => {
                    a.confirmed &= w.confirmed;
                    if !a.by.contains(&w.by) {
                        a.by = format!("{}, {}", a.by, w.by);
                    }
                }
                None => {
                    let serial = dir.by_id(&w.id).map(|r| r.serial.clone()).unwrap_or_default();
                    drives.push(Affected { id: w.id, name: w.name, serial, by: w.by, confirmed: w.confirmed, inferred: false });
                }
            }
        }
    }
    drives.sort_by(|a, b| a.name.cmp(&b.name));
    let distinct = |k: Kind| -> usize { real.iter().filter(|e| e.kind() == Some(k)).map(|e| e.disk().unwrap_or(-e.rid)).collect::<BTreeSet<_>>().len() };
    let (returns, removed_disks) = (distinct(Kind::Reenumerated), distinct(Kind::Removed));
    let has = |k: Kind| real.iter().any(|e| e.kind() == Some(k));
    let errors = has(Kind::IoError) || has(Kind::Paging) || has(Kind::FailedWrite) || has(Kind::FsCorrupt);
    let drive_trouble = errors || has(Kind::Reset) || has(Kind::Retry) || has(Kind::Removed);
    let disk_evidence = returns >= 2 || removed_disks >= 2 || errors;
    let evidence_words = {
        let mut w: Vec<String> = Vec::new();
        if returns >= 2 {
            w.push(format!("{returns} disks came back (disk 158)"));
        }
        if removed_disks >= 2 {
            w.push(format!("{removed_disks} disks were removed (disk 157)"));
        }
        if errors {
            w.push("I/O or file system errors were logged".to_string());
        }
        w.join(", ")
    };
    let same_enclosure = |ds: &[Affected]| {
        let enc: BTreeSet<Option<String>> = ds.iter().map(|a| dir.by_id(&a.id).and_then(|r| r.enclosure.clone())).collect();
        enc.len() == 1 && enc.iter().next().is_some_and(Option::is_some)
    };
    let (mut scope, mut basis) = if !removed.is_empty() {
        if disk_evidence {
            (
                Scope::WholeEnclosure,
                format!("the dock's USB hub or front end was removed (Kernel-PnP 1010: {}) and its disks logged it: {evidence_words}", removed.join(", ")),
            )
        } else if data_removed {
            (
                Scope::WholeEnclosure,
                format!(
                    "the dock's USB3 hub, the link every disk in it uses, was removed (Kernel-PnP 1010: {}); no disk event was logged with it",
                    removed.join(", ")
                ),
            )
        } else {
            (
                Scope::DockSide,
                format!(
                    "a device on the dock's side was removed and came back (Kernel-PnP 1010: {}); no disk event was logged with it, so the disks are not shown to have dropped",
                    removed.join(", ")
                ),
            )
        }
    } else if returns >= 2 && !drive_trouble {
        (
            Scope::DockReturn,
            format!("{returns} disks came back together (disk 158) with no restart, removal or error logged: the dock was switched on or reseated"),
        )
    } else if drives.len() >= 2 && same_enclosure(&drives) {
        (Scope::SeveralDrives, format!("{} drives in the same dock were hit together; no removal of a dock device was logged", drives.len()))
    } else if removed_disks >= 2 {
        (Scope::SeveralDrives, format!("{removed_disks} disks were removed together (disk 157); no removal of a dock device was logged"))
    } else if drives.len() == 1 {
        (Scope::SingleDrive, format!("only {} is named by the events", drives[0].name))
    } else if drives.len() >= 2 {
        (Scope::SeveralDrives, format!("{} drives were hit, not in one dock", drives.len()))
    } else {
        (Scope::Unattributed, "no event names a drive that could be resolved".to_string())
    };
    // next to a start, a resume, a sleep or a shutdown
    let first_t = first.epoch;
    let after = power
        .iter()
        .filter(|m| matches!(m.kind, Kind::Boot | Kind::Resume) && first_t >= m.epoch && first_t - m.epoch <= NEAR_POWER_SECS)
        .max_by_key(|m| m.epoch);
    let before = power
        .iter()
        .filter(|m| matches!(m.kind, Kind::Sleep | Kind::Shutdown) && m.epoch >= last_epoch && m.epoch - last_epoch <= NEAR_POWER_SECS)
        .min_by_key(|m| m.epoch);
    let around = after
        .map(|m| format!("{} s after {} at {}", first_t - m.epoch, if m.kind == Kind::Boot { "a start" } else { "a resume" }, m.at))
        .or_else(|| before.map(|m| format!("{} s before {} at {}", m.epoch - last_epoch, if m.kind == Kind::Sleep { "a sleep" } else { "a shutdown" }, m.at)));
    if let Some(a) = &around
        && matches!(scope, Scope::WholeEnclosure | Scope::DockSide | Scope::DockReturn)
    {
        basis = format!(
            "{a}: a start, resume, sleep or shutdown of the PC takes the dock's devices away and brings them back, so this is not counted as a drop ({basis})"
        );
        scope = Scope::PowerTransition;
    }
    // the drives behind a removed dock: every connected drive in it, as it is listed now (named, not tied by an event)
    if scope == Scope::WholeEnclosure {
        for r in dir.in_enclosure(ENCLOSURE_DOCK) {
            if !drives.iter().any(|a| a.id == r.id) {
                drives.push(Affected {
                    id: r.id.clone(),
                    name: r.name.clone(),
                    serial: r.serial.clone(),
                    by: "membership of the removed dock as it is listed now".to_string(),
                    confirmed: false,
                    inferred: true,
                });
            }
        }
        drives.sort_by(|a, b| a.name.cmp(&b.name));
    }
    Incident {
        start_epoch: first.epoch,
        end_epoch: last.last_epoch(),
        start: first.t.clone(),
        end: last.t.clone(),
        scope,
        counts,
        events: real.iter().map(|e| e.weight() as usize).sum(),
        enclosure_removed: removed,
        drives,
        unresolved_disks: unresolved.into_iter().collect(),
        unresolved_volumes: unresolved_volumes.into_iter().collect(),
        resets: weight_of(real, Kind::Reset) + weight_of(real, Kind::Retry),
        failed_writes: weight_of(real, Kind::FailedWrite) + weight_of(real, Kind::FsCorrupt),
        around,
        basis,
    }
}

// ---------------------------------------------------------------------------------------------------------------------------------------------------------------------- what the ledger is

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ChannelNote {
    pub name: String,
    /// "read" or "unavailable".
    pub state: String,
    pub detail: String,
    /// The oldest and the newest record id the whole log held when it was read (0: not known). The newest is what was read through: the next read asks for what is newer.
    #[serde(rename = "oldestRid")]
    pub oldest_rid: i64,
    #[serde(rename = "newestRid")]
    pub newest_rid: i64,
    /// When the log's present life began, as far as the ledger knows: the capture that found it cleared (0: no reset seen). Events kept before it carry record ids of the old life, which say
    /// nothing about where to read the new one from.
    #[serde(rename = "lifeFromEpoch", skip_serializing_if = "is_zero_i")]
    pub life_from_epoch: i64,
}

impl ChannelNote {
    pub fn new(name: &str, state: &str, detail: &str) -> ChannelNote {
        ChannelNote { name: name.to_string(), state: state.to_string(), detail: detail.to_string(), ..Default::default() }
    }
}

/// A hole in what the ledger holds: a stretch of a log that rolled off, was cleared or could not be read before the suite saw it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct GapNote {
    pub chan: String,
    #[serde(rename = "atEpoch")]
    pub at_epoch: i64,
    pub at: String,
    /// "reset" (the log was cleared and started over), "gap" (events rolled off the log before they were read) or "skipped" (events the suite could not read at all).
    pub kind: String,
    pub detail: String,
}

/// What `drops-state.json` records about the ledger.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct LedgerState {
    pub v: i64,
    #[serde(rename = "firstCaptureEpoch")]
    pub first_capture_epoch: i64,
    #[serde(rename = "lastCaptureEpoch")]
    pub last_capture_epoch: i64,
    #[serde(rename = "lastCaptureAt")]
    pub last_capture_at: String,
    /// Where the history begins: the start of the Windows log when the first capture was made.
    #[serde(rename = "coveredFromEpoch")]
    pub covered_from_epoch: Option<i64>,
    #[serde(rename = "coveredFromAt")]
    pub covered_from_at: String,
    /// The start of the Windows log at the last capture.
    #[serde(rename = "logOldestEpoch")]
    pub log_oldest_epoch: Option<i64>,
    pub channels: Vec<ChannelNote>,
    /// The version of the queries the ledger was last read with (`QUERY_VERSION`); an older one is read again from the start once.
    #[serde(rename = "queryVersion")]
    pub query_version: i64,
    /// Holes found at capture, oldest first (the newest 30 are kept).
    pub gaps: Vec<GapNote>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LedgerStatus {
    /// No ledger file and no state: no capture has ever been made.
    Missing,
    /// A file is there and could not be understood or read.
    Unreadable(String),
    Present(LedgerState),
}

/// How far a log was read, per log: the newest record id of an event kept in the ledger, and the newest record id of the log that was read through.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Cursor {
    pub kept_max: i64,
    pub read_through: i64,
}

impl Cursor {
    /// The record id after which the next read asks for events.
    pub fn have(&self) -> i64 {
        self.kept_max.max(self.read_through)
    }
}

/// The cursors of every log: from the events in the ledger and from what the state says was read through. Events kept before a log's present life began (`life_from_epoch`) are left out: a cleared
/// log hands its record ids out again, so the old life's ids would put the cursor ahead of the new log and every later read would find it "cleared" again.
pub fn cursors(events: &[LedgerEvent], state: Option<&LedgerState>) -> BTreeMap<String, Cursor> {
    let life: BTreeMap<&str, i64> = state.map(|s| s.channels.iter().map(|c| (c.name.as_str(), c.life_from_epoch)).collect()).unwrap_or_default();
    let mut m: BTreeMap<String, Cursor> = BTreeMap::new();
    for e in events.iter().filter(|e| e.captured >= life.get(e.chan.as_str()).copied().unwrap_or(0)) {
        let c = m.entry(e.chan.clone()).or_default();
        c.kept_max = c.kept_max.max(e.rid.max(e.end_rid));
    }
    if let Some(s) = state {
        for c in s.channels.iter().filter(|c| c.newest_rid > 0) {
            m.entry(c.name.clone()).or_default().read_through = c.newest_rid;
        }
    }
    m
}

/// The record ids a whole log holds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
    pub oldest: i64,
    pub newest: i64,
}

/// What to read from one log, and what its state says about the stretch between the last read and now.
#[derive(Debug, Clone, PartialEq)]
pub struct ReadPlan {
    /// Read only records newer than this; None: read from the start of the log.
    pub after: Option<i64>,
    /// A hole, or a log that started over, found before reading.
    pub note: Option<GapNote>,
}

/// Decide how to read one log. A log whose newest record is below what was already read was cleared and started over: it is read again from the start (events are kept once by log, record id and time, so
/// reused ids are not mistaken for old ones) and the reset is reported. A log whose oldest record is beyond the one after the last record read through lost events before they were read: a gap,
/// reported whatever the age of the ledger. A ledger written under older queries is read from the start once, silently.
pub fn plan_read(chan: &str, cursor: Option<&Cursor>, bounds: Option<Bounds>, query_current: bool, now: i64, stamp: &str) -> ReadPlan {
    let note = |kind: &str, detail: String| Some(GapNote { chan: chan.to_string(), at_epoch: now, at: stamp.to_string(), kind: kind.to_string(), detail });
    let have = cursor.map(Cursor::have).unwrap_or(0);
    if !query_current {
        return ReadPlan { after: None, note: None };
    }
    match bounds {
        None if have > 0 => ReadPlan {
            after: None,
            note: note(
                "reset",
                format!(
                    "{chan} holds no events now but record {have} had been read: the log was cleared, and what it held since the last read is not in the ledger"
                ),
            ),
        },
        None => ReadPlan { after: None, note: None },
        Some(b) if have > 0 && b.newest < have => ReadPlan {
            after: None,
            note: note(
                "reset",
                format!(
                    "{chan}'s newest record is {} and record {have} had been read: the log was cleared and started over; it is read again from its start, and what it held since the last read is not in the ledger",
                    b.newest
                ),
            ),
        },
        Some(b) => {
            let through = cursor.map(|c| c.read_through).unwrap_or(0);
            let gap = (through > 0 && b.oldest > through + 1)
                .then(|| {
                    note(
                        "gap",
                        format!(
                            "{chan} now begins at record {} and was read through record {through}: {} record(s) rolled off the log before they were read",
                            b.oldest,
                            b.oldest - through - 1
                        ),
                    )
                })
                .flatten();
            ReadPlan { after: (have > 0).then_some(have), note: gap }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------------------------------------------------------- keeping the ledger small

/// A stretch a compacted line stands for: its log, record ids, time, and the event it repeats.
#[derive(Debug, Clone)]
struct Run {
    chan: String,
    rids: (i64, i64),
    epochs: (i64, i64),
    provider: String,
    id: u32,
    data: Vec<String>,
}

/// Every key the ledger already holds, and the stretches that compacted lines stand for: an event inside a stretch is already kept.
#[derive(Debug, Clone, Default)]
pub struct LedgerIndex {
    keys: BTreeSet<String>,
    runs: Vec<Run>,
}

impl LedgerIndex {
    pub fn new(events: &[LedgerEvent]) -> LedgerIndex {
        let mut ix = LedgerIndex::default();
        for e in events {
            ix.keys.insert(e.key());
            if e.n > 0 {
                ix.runs.push(Run {
                    chan: e.chan.clone(),
                    rids: (e.rid, e.end_rid.max(e.rid)),
                    epochs: (e.epoch, e.last_epoch()),
                    provider: e.provider.clone(),
                    id: e.id,
                    data: e.data.clone(),
                });
            }
        }
        ix
    }
    /// An event is kept when its key is, or when it falls inside a compacted stretch: same log and event, a record id in the stretch AND a time in it. A log that was cleared hands the same record
    /// ids out again; the time is what tells a new event with an old record id from one the stretch already counts.
    pub fn contains(&self, e: &LedgerEvent) -> bool {
        self.keys.contains(&e.key())
            || self.runs.iter().any(|r| {
                r.chan == e.chan
                    && (r.rids.0..=r.rids.1).contains(&e.rid)
                    && (r.epochs.0..=r.epochs.1).contains(&e.epoch)
                    && r.provider == e.provider
                    && r.id == e.id
                    && r.data == e.data
            })
    }
    pub fn add(&mut self, e: &LedgerEvent) {
        self.keys.insert(e.key());
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CompactStats {
    pub runs: usize,
    pub collapsed: usize,
    pub before: usize,
    pub after: usize,
}

/// Collapse every run of `COMPACT_MIN_RUN` or more identical events in a row (same log, provider, id and data, each within `GAP_SECS` of the last) into the first event, one counted line for the
/// ones between, and the last event. The counts are kept (a compacted line stands for `n` events from its `epoch` to its `end_epoch`); the first and last raw events are kept as they were.
pub fn compact(events: Vec<LedgerEvent>) -> (Vec<LedgerEvent>, CompactStats) {
    let before = events.len();
    let mut events = events;
    events.sort_by(|a, b| (&a.chan, a.rid).cmp(&(&b.chan, b.rid)));
    let same = |a: &LedgerEvent, b: &LedgerEvent| {
        a.chan == b.chan && a.provider == b.provider && a.id == b.id && a.data == b.data && b.epoch - a.last_epoch() <= GAP_SECS && b.epoch >= a.epoch
    };
    let mut out: Vec<LedgerEvent> = Vec::with_capacity(events.len());
    let mut stats = CompactStats { before, ..Default::default() };
    let mut i = 0;
    while i < events.len() {
        let mut j = i + 1;
        while j < events.len() && same(&events[j - 1], &events[j]) {
            j += 1;
        }
        if j - i >= COMPACT_MIN_RUN {
            let middle = &events[i + 1..j - 1];
            let mut line = middle[0].clone();
            line.n = middle.iter().fold(0u32, |n, e| n.saturating_add(e.weight()));
            line.end_rid = middle.iter().map(|e| e.rid.max(e.end_rid)).max().unwrap_or(line.rid);
            line.end_epoch = middle.iter().map(LedgerEvent::last_epoch).max().unwrap_or(line.epoch);
            out.push(events[i].clone());
            out.push(line);
            out.push(events[j - 1].clone());
            stats.runs += 1;
            stats.collapsed += middle.len();
        } else {
            out.extend(events[i..j].iter().cloned());
        }
        i = j;
    }
    stats.after = out.len();
    (out, stats)
}

/// The Windows logs as they were read just now, in memory.
#[derive(Debug, Clone, PartialEq)]
pub enum LiveStatus {
    /// The Windows logs could not be read.
    NotRead(String),
    /// The caller chose not to read them (`--no-live`): not a failure, but the history is only as fresh as the ledger.
    Skipped(String),
    Read {
        log_oldest_epoch: Option<i64>,
        log_oldest_at: String,
        channels: Vec<ChannelNote>,
    },
}

/// What a Copy Guardian copy on one volume says about being checked.
#[derive(Debug, Clone, PartialEq)]
pub struct VerifiedCopy {
    pub letter: String,
    /// When a full rehash of the copy began (epoch): every file read and hashed afresh, with no error and none skipped. A plain scan reuses the hashes of files whose size and time did not change
    /// (it stamps a new scan time without reading a byte), so it is not recorded here. None: never fully rehashed.
    pub rehash_started_epoch: Option<i64>,
    /// When that rehash ended.
    pub rehashed_epoch: Option<i64>,
    /// Whether the set's tier asks for more than one copy (a single-copy tier is not hashed at all).
    pub hashed: bool,
    pub good: bool,
}

pub fn verified_copies(sets: &[GuardSet]) -> Vec<VerifiedCopy> {
    sets.iter()
        .flat_map(|s| s.copies.iter().map(move |c| (s, c)))
        .filter(|(_, c)| !c.drive.letter.is_empty())
        .map(|(s, c)| VerifiedCopy {
            letter: c.drive.letter.to_ascii_uppercase(),
            rehash_started_epoch: c.rehash_started_at.filter(|t| *t > 0.0).map(|t| t as i64),
            rehashed_epoch: c.rehashed_at.filter(|t| *t > 0.0).map(|t| t as i64),
            hashed: s.wanted.is_some_and(|w| w >= 2),
            good: c.good,
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------------------------------------------------------------------------------- the report

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DropFinding {
    pub level: String,
    pub code: Code,
    pub subject: String,
    pub drive: String,
    #[serde(rename = "driveId")]
    pub drive_id: String,
    pub text: String,
    pub value: Option<f64>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DropsView {
    /// "kept" (a ledger, recently updated), "stale" (a ledger not updated for longer than the schedule allows), "not-kept" (no capture was ever made), "unreadable".
    pub state: String,
    /// One line: what the history is and how far back it reaches.
    pub detail: String,
    #[serde(rename = "ledgerEvents")]
    pub ledger_events: usize,
    #[serde(rename = "coveredFrom")]
    pub covered_from: Option<String>,
    #[serde(rename = "lastCapture")]
    pub last_capture: Option<String>,
    #[serde(rename = "lastCaptureAgeHours")]
    pub last_capture_age_hours: Option<f64>,
    #[serde(rename = "logOldest")]
    pub log_oldest: Option<String>,
    pub channels: Vec<ChannelNote>,
    /// Drops in the last 24 hours (lesser kinds are not drops and are not counted).
    #[serde(rename = "incidents24h")]
    pub incidents_24h: usize,
    /// Drops in the last 14 days.
    #[serde(rename = "incidents14d")]
    pub incidents_14d: usize,
    #[serde(rename = "wholeEnclosure14d")]
    pub whole_14d: usize,
    /// Dock side events, dock returns and incidents next to a start, sleep or shutdown in the last 14 days: listed, not counted as drops.
    #[serde(rename = "lesser14d")]
    pub lesser_14d: usize,
    /// Every storage incident of the last 14 days by kind (a kind with none is absent), whatever the list below shows.
    #[serde(rename = "byScope14d")]
    pub by_scope_14d: BTreeMap<String, usize>,
    /// Incidents of the days asked for (14 unless a view asks for more), newest first.
    pub incidents: Vec<Incident>,
    pub findings: Vec<DropFinding>,
    /// Failed-write findings the person has acknowledged (set by the caller; they are not in `findings`).
    pub acknowledged: Vec<String>,
}

impl DropsView {
    /// A view of a ledger nobody has read (a view built without the drop ledger, for a caller that does not have one).
    pub fn not_read(why: &str) -> DropsView {
        DropsView {
            state: "unreadable".to_string(),
            detail: format!("drop history not read: {why}"),
            ledger_events: 0,
            covered_from: None,
            last_capture: None,
            last_capture_age_hours: None,
            log_oldest: None,
            channels: Vec::new(),
            incidents_24h: 0,
            incidents_14d: 0,
            whole_14d: 0,
            lesser_14d: 0,
            by_scope_14d: BTreeMap::new(),
            incidents: Vec::new(),
            findings: Vec::new(),
            acknowledged: Vec::new(),
        }
    }
}

pub struct Inputs<'a> {
    /// The ledger and the events read just now and not yet kept (their `captured` is 0), without duplicates.
    pub events: &'a [LedgerEvent],
    pub ledger: LedgerStatus,
    pub live: LiveStatus,
    /// Real seconds.
    pub now: i64,
    pub directory: &'a Directory,
    pub drives: &'a [Drive],
    pub copies: &'a [VerifiedCopy],
    pub dock: &'a DockSpec,
    /// How many days of incidents the view lists (the rules always look at `REPEAT_DAYS`), and at most how many.
    pub list_days: f64,
    pub list_max: usize,
    /// Lines of the ledger file that could not be read: what they recorded is not in `events`, so the history is partial and "no drops" cannot be said for it.
    pub bad_lines: usize,
}

fn finding(code: Code, subject: &str, drive: Option<&Affected>, text: String, value: Option<f64>) -> DropFinding {
    DropFinding {
        level: "warn".to_string(),
        code,
        subject: subject.to_string(),
        drive: drive.map(|d| d.name.clone()).unwrap_or_default(),
        drive_id: drive.map(|d| d.id.clone()).unwrap_or_default(),
        text,
        value,
    }
}

fn scope_words(i: &Incident) -> String {
    let names = |ds: &[Affected]| ds.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ");
    let near = i.around.as_ref().map(|a| format!("; {a}")).unwrap_or_default();
    match i.scope {
        Scope::WholeEnclosure => format!("whole dock: {}{near}", i.basis),
        Scope::SingleDrive => format!(
            "one drive, {} (by {}, {}){}",
            names(&i.drives),
            i.drives.first().map(|a| a.by.as_str()).unwrap_or(""),
            if i.drives.iter().all(|a| a.confirmed) { "confirmed" } else { "unconfirmed: read after the event, so the number or letter may have changed" },
            if i.around.is_some() && i.resets > 0 { format!("; {} reset or retry events in one burst{near}", i.resets) } else { near }
        ),
        Scope::SeveralDrives => format!("several drives: {}; {}{near}", names(&i.drives), i.basis),
        Scope::Unattributed => format!("no drive could be resolved from the events{near}"),
        Scope::HostPower => "the PC lost power".to_string(),
        Scope::DockSide => format!("dock side device, not a drop: {}", i.basis),
        Scope::DockReturn => format!("dock came back, not a drop: {}", i.basis),
        Scope::PowerTransition => format!("next to a start, sleep or shutdown, not a drop: {}", i.basis),
    }
}

/// "2026-11-12 15:25 to 15:28", or one time when the incident was a single moment.
pub fn span_text(i: &Incident) -> String {
    let (a, b) = (local_t(&i.start), local_t(&i.end));
    if a == b {
        a
    } else if a.get(..10) == b.get(..10) {
        format!("{a} to {}", b.get(11..).unwrap_or(""))
    } else {
        format!("{a} to {b}")
    }
}

fn counts_text(i: &Incident) -> String {
    i.counts.iter().map(|(k, n)| format!("{k} x{n}")).collect::<Vec<_>>().join(", ")
}

pub fn analyze(input: &Inputs) -> DropsView {
    let now = input.now;
    let ctx = Ctx::build(input.events.iter());
    let all = incidents_with(input.events, &ctx, input.directory, input.dock, now);
    let storage: Vec<&Incident> = all.iter().filter(|i| i.scope != Scope::HostPower).collect();
    let in_days = |i: &&Incident, days: f64| (now - i.end_epoch) as f64 <= days * 86_400.0;
    let drops: Vec<&Incident> = storage.iter().copied().filter(|i| i.scope.is_drop()).collect();
    let recent: Vec<&Incident> = drops.iter().copied().filter(|i| in_days(i, RECENT_HOURS / 24.0)).collect();
    let in_window: Vec<&Incident> = drops.iter().copied().filter(|i| in_days(i, REPEAT_DAYS)).collect();
    let whole: Vec<&Incident> = in_window.iter().copied().filter(|i| i.scope == Scope::WholeEnclosure).collect();
    let lesser: Vec<&Incident> = storage.iter().copied().filter(|i| !i.scope.is_drop() && in_days(i, REPEAT_DAYS)).collect();
    let losses: Vec<&Incident> = all.iter().filter(|i| i.scope == Scope::HostPower && in_days(i, REPEAT_DAYS)).collect();
    let mut by_scope: BTreeMap<String, usize> = BTreeMap::new();
    for i in storage.iter().filter(|i| in_days(i, REPEAT_DAYS)) {
        *by_scope.entry(i.scope.name().to_string()).or_default() += 1;
    }
    let mut findings: Vec<DropFinding> = Vec::new();

    // what the history is
    let (state, detail, covered_from, last_capture, age, log_oldest, channels) = match (&input.ledger, &input.live) {
        (LedgerStatus::Missing, live) => (
            "not-kept",
            "no drop ledger yet: `jbod watch` has not captured any; Windows' own log is circular and shows what it still holds".to_string(),
            None,
            None,
            None,
            match live {
                LiveStatus::Read { log_oldest_at, .. } if !log_oldest_at.is_empty() => Some(local_t(log_oldest_at)),
                _ => None,
            },
            live_channels(live),
        ),
        (LedgerStatus::Unreadable(why), live) => {
            ("unreadable", format!("the drop ledger could not be read: {why}"), None, None, None, None, live_channels(live))
        }
        (LedgerStatus::Present(s), live) => {
            let age = round1((now - s.last_capture_epoch) as f64 / 3600.0);
            let channels = match live {
                LiveStatus::Read { channels, .. } => channels.clone(),
                LiveStatus::NotRead(_) | LiveStatus::Skipped(_) => s.channels.clone(),
            };
            let state = if age > STALE_CAPTURE_HOURS { "stale" } else { "kept" };
            (
                state,
                format!(
                    "ledger kept since {} (the start of the System log when it began; the Kernel-PnP logs, which tell a whole-dock drop from a one-drive one, hold less and may begin later), last updated {} ago",
                    if s.covered_from_at.is_empty() { "an unknown time".to_string() } else { local_t(&s.covered_from_at) },
                    crate::messages::age(age)
                ),
                Some(s.covered_from_at.clone()).filter(|t| !t.is_empty()),
                Some(s.last_capture_at.clone()),
                Some(age),
                None,
                channels,
            )
        }
    };
    let unavailable = |why: String, subject: &str| finding(Code::DropHistoryUnavailable, subject, None, why, None);
    match &input.ledger {
        LedgerStatus::Missing => findings.push(unavailable(
            "Drop history: unavailable. No ledger exists (no capture was ever made), so drops older than what Windows' circular log still holds are not kept and \"no drops\" cannot be said for them.".to_string(),
            "no-ledger",
        )),
        LedgerStatus::Unreadable(why) => findings.push(unavailable(format!("Drop history: unavailable. The ledger could not be read ({why})."), "unreadable")),
        LedgerStatus::Present(s) => {
            let age = (now - s.last_capture_epoch) as f64 / 3600.0;
            if age > STALE_CAPTURE_HOURS
                && let LiveStatus::NotRead(why) | LiveStatus::Skipped(why) = &input.live
            {
                findings.push(unavailable(
                    format!(
                        "Drop history: unavailable since {}. The ledger was last updated {} ago (limit {STALE_CAPTURE_HOURS:.0} h) and the Windows log was not read now ({why}).",
                        local_t(&s.last_capture_at),
                        crate::messages::age(round1(age))
                    ),
                    "stale",
                ));
            }
            // a log that now begins after the last update lost events that are in neither: said whatever the age of the ledger
            if let LiveStatus::Read { log_oldest_epoch: Some(oldest), .. } = &input.live
                && *oldest > s.last_capture_epoch + 60
            {
                findings.push(unavailable(
                    format!(
                        "Drop history: gap. The ledger was last updated {} ago and the Windows log now begins after that, so events in between are in neither.",
                        crate::messages::age(round1(age.max(0.0)))
                    ),
                    "gap",
                ));
            }
            // lines of the ledger that could not be read: what they recorded is missing from this view, however clean the rest looks
            if input.bad_lines > 0 {
                findings.push(unavailable(
                    format!(
                        "Drop history: partial. {} line(s) of drops.jsonl could not be read, so what they recorded is not in this view and \"no drops\" cannot be said for the time they cover. `jbod drops --repair` moves them to drops.bad.jsonl, where they can be looked at.",
                        input.bad_lines
                    ),
                    "partial",
                ));
            }
            // holes found when the logs were read: a log that was cleared, events that rolled off before they were read, events that could not be read
            for g in s.gaps.iter().filter(|g| (now - g.at_epoch) as f64 <= REPEAT_DAYS * 86_400.0) {
                findings.push(unavailable(format!("Drop history: {} in {} found {}. {}", g.kind, g.chan, local_t(&g.at), g.detail), &format!("{}:{}:{}", g.kind, g.chan, g.at_epoch)));
            }
        }
    }
    let broken: Vec<&ChannelNote> = channels.iter().filter(|c| c.state == "unavailable").collect();
    for c in &broken {
        findings.push(unavailable(
            format!("Drop history: {} could not be read here ({}); what it records is not in the ledger.", c.name, c.detail),
            &format!("channel:{}", c.name),
        ));
    }
    // events the suite could not read are kept as lines with only their record id
    let mut unread: BTreeMap<&str, Vec<i64>> = BTreeMap::new();
    for e in input.events.iter().filter(|e| e.kind() == Some(Kind::Unparsed) && (now - e.epoch) as f64 <= REPEAT_DAYS * 86_400.0) {
        unread.entry(e.chan.as_str()).or_default().push(e.rid);
    }
    for (chan, rids) in unread {
        let shown: Vec<String> = rids.iter().take(5).map(|r| r.to_string()).collect();
        findings.push(unavailable(
            format!(
                "Drop history: {} event(s) of {chan} could not be read (record id {}{}); only their record ids are kept in the ledger, what they said is not.",
                rids.len(),
                shown.join(", "),
                if rids.len() > 5 { ", ..." } else { "" }
            ),
            &format!("unparsed:{chan}"),
        ));
    }
    // the ledger answers for the past; what happened since its last update is unknown until the log can be read
    if let LiveStatus::NotRead(why) = &input.live
        && matches!(input.ledger, LedgerStatus::Present(_))
        && !findings.iter().any(|f| f.subject == "stale")
    {
        findings.push(unavailable(
            format!("Drop history: the Windows log could not be read now ({why}); drops since the ledger's last update are not known."),
            "log-not-read",
        ));
    }

    // (a) any drop in the last 24 hours
    if let Some(latest) = recent.last() {
        let n = recent.len();
        findings.push(finding(
            Code::DropRecent,
            "",
            None,
            format!("Storage drops in the last 24 h: {n}. Latest {}: {}. Events: {}.", span_text(latest), scope_words(latest), counts_text(latest)),
            Some(n as f64),
        ));
    }
    // (b) the dock as a whole, again and again
    if whole.len() >= REPEAT_MIN {
        let (first, last) = (whole[0], whole[whole.len() - 1]);
        let power = match losses.last() {
            Some(l) => format!(
                " {} unexpected power loss(es) (Kernel-Power 41) were logged in the same {REPEAT_DAYS:.0} days, latest {}: the PC's own power or its USB controller is a co-suspect.",
                losses.len(),
                local_t(&l.start)
            ),
            None => String::new(),
        };
        let others = if lesser.is_empty() { String::new() } else { format!(" {} other dock side event(s) are listed and not counted.", lesser.len()) };
        findings.push(finding(
            Code::DockDropsRepeated,
            ENCLOSURE_DOCK,
            None,
            format!(
                "The dock dropped as a whole {} times in the last {REPEAT_DAYS:.0} days (first {}, latest {}), taking its drives down together. The pattern points at the dock, its cable, its USB port or its power, not at one drive.{power}{others}",
                whole.len(),
                local_t(&first.start),
                local_t(&last.start)
            ),
            Some(whole.len() as f64),
        ));
    }
    // (c) one drive, alone, in separate incidents, again and again (one burst is one burst)
    let mut per_drive: BTreeMap<String, (Affected, u32, usize, String)> = BTreeMap::new();
    for i in in_window.iter().filter(|i| i.scope == Scope::SingleDrive) {
        let a = &i.drives[0];
        let e = per_drive.entry(a.id.clone()).or_insert_with(|| (a.clone(), 0, 0, String::new()));
        e.1 = e.1.saturating_add(i.resets);
        e.2 += 1;
        e.0.confirmed &= a.confirmed;
        e.3 = i.start.clone();
    }
    for (a, resets, n, latest) in per_drive.values() {
        if *n >= REPEAT_MIN {
            findings.push(finding(
                Code::DriveResetsRepeated,
                "resets",
                Some(a),
                format!(
                    "{} reset or retry events in {} separate incidents in the last {REPEAT_DAYS:.0} days with no other dock drive affected, latest {} (named by {}, {}). The drive's bay or its link to the dock are the suspects.",
                    resets,
                    n,
                    local_t(latest),
                    a.by,
                    if a.confirmed { "confirmed" } else { "unconfirmed" }
                ),
                Some(f64::from(*resets)),
            ));
        }
    }
    // (d) failed writes, until a later full rehash or an acknowledgement
    findings.extend(failed_writes(input, &ctx));
    // (e) a drive that should be off, on, in a dock that keeps dropping: only incidents an event tied to that drive count
    for r in input.directory.refs.iter().filter(|r| r.expected == "offline") {
        let hit: Vec<&&Incident> = in_window.iter().filter(|i| i.drives.iter().any(|a| a.id == r.id && !a.inferred)).collect();
        if !hit.is_empty() {
            let latest = hit[hit.len() - 1];
            findings.push(DropFinding {
                level: "warn".to_string(),
                code: Code::OfflineDriveOnWhileDropping,
                subject: String::new(),
                drive: r.name.clone(),
                drive_id: r.id.clone(),
                text: format!(
                    "Expected offline and connected now; {} storage drop(s) in the last {REPEAT_DAYS:.0} days were tied to it by an event, latest {} ({}).",
                    hit.len(),
                    local_t(&latest.start),
                    scope_words(latest)
                ),
                value: Some(hit.len() as f64),
            });
        }
    }
    // power-on hours against the clock
    findings.extend(power_hours(input.drives, input.directory));

    let mut shown: Vec<Incident> = storage.iter().filter(|i| in_days(i, input.list_days)).map(|i| (*i).clone()).collect();
    shown.sort_by_key(|i| std::cmp::Reverse(i.start_epoch));
    shown.truncate(input.list_max);
    DropsView {
        state: state.to_string(),
        detail,
        ledger_events: input.events.iter().filter(|e| e.captured > 0).count(),
        covered_from,
        last_capture,
        last_capture_age_hours: age,
        log_oldest,
        channels,
        incidents_24h: recent.len(),
        incidents_14d: in_window.len(),
        whole_14d: whole.len(),
        lesser_14d: lesser.len(),
        by_scope_14d: by_scope,
        incidents: shown,
        findings,
        acknowledged: Vec::new(),
    }
}

fn live_channels(live: &LiveStatus) -> Vec<ChannelNote> {
    match live {
        LiveStatus::Read { channels, .. } => channels.clone(),
        LiveStatus::NotRead(_) | LiveStatus::Skipped(_) => Vec::new(),
    }
}

/// Failed writes per drive (or per volume that no drive could be named for): the latest one, how many, and whether Copy Guardian fully rehashed every copy on the drive, starting after it.
/// A plain Copy Guardian scan does not count: it reuses the stored hash of every file whose size and time did not change, so it can stamp a new time without reading a byte.
fn failed_writes(input: &Inputs, ctx: &Ctx) -> Vec<DropFinding> {
    struct Row {
        name: String,
        id: String,
        letters: Vec<String>,
        latest: i64,
        latest_t: String,
        n: u32,
        paging: u32,
        by: String,
        confirmed: bool,
        kinds: BTreeSet<String>,
        why: String,
    }
    let mut rows: BTreeMap<String, Row> = BTreeMap::new();
    for e in input.events.iter().filter(|e| matches!(e.kind(), Some(Kind::FailedWrite | Kind::FsCorrupt | Kind::Paging))) {
        let a = tie(e, input.directory, ctx, input.now);
        let paging = e.kind() == Some(Kind::Paging);
        let (key, name, id, by, confirmed, why) = match (a.who.first(), a.unresolved) {
            (Some(w), _) => (w.id.clone(), w.name.clone(), w.id.clone(), w.by.clone(), w.confirmed, String::new()),
            // a paging error on a disk that cannot be resolved says nothing about any volume
            (None, _) if paging => continue,
            (None, Some(u)) => {
                (format!("unresolved:{}:{}", u.volume, ctx.session(e.epoch)), u.volume.clone(), String::new(), "no drive".to_string(), false, u.why)
            }
            (None, None) => (
                "unresolved:?".to_string(),
                "an unnamed volume".to_string(),
                String::new(),
                "no drive".to_string(),
                false,
                "the event names no volume".to_string(),
            ),
        };
        let r = rows.entry(key).or_insert_with(|| Row {
            name,
            id: id.clone(),
            letters: input.directory.by_id(&id).map(|d| d.letters.clone()).unwrap_or_default(),
            latest: 0,
            latest_t: String::new(),
            n: 0,
            paging: 0,
            by,
            confirmed: true,
            kinds: BTreeSet::new(),
            why,
        });
        r.confirmed &= confirmed;
        if paging {
            r.paging = r.paging.saturating_add(e.weight());
            continue;
        }
        r.n = r.n.saturating_add(e.weight());
        r.kinds.insert(e.name());
        if e.last_epoch() >= r.latest {
            (r.latest, r.latest_t) = (e.last_epoch(), e.t.clone());
        }
    }
    let mut out = Vec::new();
    for r in rows.into_values().filter(|r| r.n > 0) {
        let on_drive: Vec<&VerifiedCopy> = input.copies.iter().filter(|c| r.letters.contains(&c.letter)).collect();
        let rehashed_after = |c: &VerifiedCopy| c.hashed && c.good && c.rehash_started_epoch.is_some_and(|s| s > r.latest);
        // only a drive Copy Guardian holds hashed copies on can be cleared, and only when every one of them was fully rehashed after the event began being read
        let cleared = !r.id.is_empty() && !on_drive.is_empty() && on_drive.iter().all(|c| rehashed_after(c));
        if cleared {
            continue;
        }
        let guard = if r.id.is_empty() {
            "No drive could be named, so only an acknowledgement clears this".to_string()
        } else if on_drive.is_empty() {
            "Copy Guardian holds no copy on this drive, so only an acknowledgement clears this".to_string()
        } else if on_drive.iter().all(|c| !c.hashed) {
            "the copies on this drive are of a tier that is not hashed, so only an acknowledgement clears this".to_string()
        } else {
            let done = on_drive.iter().filter(|c| rehashed_after(c)).count();
            format!(
                "Only a full rehash of every copy on it that began after this (Copy Guardian `scan --rehash`) or an acknowledgement clears this; {done} of {} copies have one (a plain scan does not count)",
                on_drive.len()
            )
        };
        let paging = if r.paging > 0 { format!(" Also {} paging error(s) (disk 51: an error on a read or a write).", r.paging) } else { String::new() };
        out.push(DropFinding {
            level: "warn".to_string(),
            code: Code::FailedWrites,
            subject: if r.id.is_empty() { format!("failed-writes:{}", r.name) } else { "failed-writes".to_string() },
            drive: if r.id.is_empty() { String::new() } else { r.name.clone() },
            drive_id: r.id.clone(),
            text: format!(
                "Failed writes were logged{} ({} event(s): {}; named by {}, {}), latest {}. Files written around then may be incomplete; copies on this volume need re-verifying.{paging} {guard}. Files on this volume outside Copy Guardian's sets are not covered by any verification.",
                if r.id.is_empty() { format!(" on a volume that could not be tied to a drive ({}: {})", r.name, r.why) } else { String::new() },
                r.n,
                r.kinds.iter().cloned().collect::<Vec<_>>().join(", "),
                r.by,
                if r.confirmed { "confirmed" } else { "unconfirmed" },
                local_t(&r.latest_t)
            ),
            value: Some(f64::from(r.n)),
        });
    }
    out
}

/// Power-on hours between each drive's two latest SMART readings, compared only inside one enclosure. Drives in one dock share its power and its schedule: one of them gaining fewer hours than
/// another says its bay or its link was off while the rest were on. A dock against a drive in another enclosure proves nothing about the dock's link (the dock's power follows the PC, which is shut down
/// nightly, and the other enclosure has its own), so that is at most one informational line.
fn power_hours(drives: &[Drive], dir: &Directory) -> Vec<DropFinding> {
    struct Span {
        name: String,
        gain: i64,
        span_h: f64,
        dock: bool,
    }
    let mut spans: Vec<Span> = Vec::new();
    for d in drives.iter().filter(|d| d.connected && d.expected != "offline") {
        let (Some(now_h), Some(was_h)) = (d.smart.counters.get("hours").copied(), crate::summary::parse_summary(&d.previous.summary).get("hours").copied())
        else {
            continue;
        };
        let (Some(a), Some(b)) = (parse_local(&d.previous.date), parse_local(&d.smart.date)) else { continue };
        let span_h = (b - a) as f64 / 3600.0;
        if span_h < LAG_SPAN_HOURS || now_h < was_h {
            continue;
        }
        let dock = dir.by_id(&d.identity).is_some_and(|r| r.enclosure.is_some());
        spans.push(Span { name: d.name.clone(), gain: now_h - was_h, span_h, dock });
    }
    let mut out = Vec::new();
    // drives in one dock that gained different hours from each other
    let in_dock: Vec<&Span> = spans.iter().filter(|s| s.dock).collect();
    if in_dock.len() >= 2 {
        let (lo, hi) = (in_dock.iter().map(|s| s.gain).min().unwrap_or(0), in_dock.iter().map(|s| s.gain).max().unwrap_or(0));
        if (hi - lo) as f64 >= LAG_HOURS_MIN {
            out.push(DropFinding {
                level: "warn".to_string(),
                code: Code::PowerHoursLag,
                subject: "hours-diverge".to_string(),
                drive: String::new(),
                drive_id: String::new(),
                text: format!(
                    "Power-on hours: drives in the same dock gained different hours over their last readings: {}.",
                    in_dock.iter().map(|s| format!("{} {} h", s.name, s.gain)).collect::<Vec<_>>().join(", ")
                ),
                value: Some((hi - lo) as f64),
            });
        }
    }
    // the dock as a whole against a drive on its own power: one line, information only
    let best_dock = in_dock.iter().max_by_key(|s| s.gain);
    let other = spans.iter().filter(|s| !s.dock).max_by_key(|s| s.gain);
    if let (Some(d), Some(o)) = (best_dock, other) {
        let behind = o.gain - d.gain;
        if behind as f64 >= LAG_HOURS_MIN && behind as f64 >= 0.01 * d.span_h {
            out.push(DropFinding {
                level: "info".to_string(),
                code: Code::PowerHoursLag,
                subject: "hours-enclosure".to_string(),
                drive: String::new(),
                drive_id: String::new(),
                text: format!(
                    "Power-on hours: the dock's drives gained at most {} h and {} (not in the dock) gained {} h over the same readings, {} h more. The dock is off whenever the PC is shut down; the two do not share power, so this is not read as a fault.",
                    d.gain, o.name, o.gain, behind
                ),
                value: Some(behind as f64),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORDS_BANNED: [&str; 11] = ["should", "please", "consider", "make sure", "you ", "might", "back up", "replace", "run ", "eject", "switch it"];

    #[test]
    fn an_event_is_read_out_of_its_xml() {
        let xml = "<Event xmlns='x'><System><Provider Name='Microsoft-Windows-Ntfs' Guid='{3ff3}'/><EventID>140</EventID><TimeCreated SystemTime='2026-11-11T03:57:46.5144961Z'/><EventRecordID>101965</EventRecordID></System><EventData><Data Name='VolumeIdLength'>2</Data><Data Name='VolumeId'>J:</Data><Data Name='DeviceName'>\\Device\\HarddiskVolume22</Data><Data Name='AdapterSerialNumber'></Data><Binary>0400</Binary></EventData></Event>";
        let e = parse_event_xml(xml).unwrap();
        assert_eq!((e.provider.as_str(), e.id, e.rid), ("Microsoft-Windows-Ntfs", 140, 101_965));
        assert_eq!(e.epoch, parse_local("2026-11-11T03:57:46").unwrap());
        assert_eq!(e.data, ["J:", "\\Device\\HarddiskVolume22"], "lengths and empty values are left out, and Binary is not data");
    }

    #[test]
    fn unnamed_data_escapes_and_a_value_that_is_a_path_are_kept() {
        let xml = "<Event><System><Provider Name='Ntfs'/><EventID Qualifiers='32772'>50</EventID><TimeCreated SystemTime='2026-11-11T03:57:46.6Z'/><EventRecordID>7</EventRecordID></System><EventData><Data></Data><Data>J:\\$Mft &amp; more</Data></EventData></Event>";
        let e = parse_event_xml(xml).unwrap();
        assert_eq!(e.data, ["J:\\$Mft & more"]);
        assert!(parse_event_xml("<Event/>").is_none(), "no provider, no event");
        assert!(parse_event_xml("<Event><System><Provider Name='x'/><EventID>1</EventID></System></Event>").is_none());
    }

    #[test]
    fn what_names_a_drive_is_a_letter_a_disk_number_or_a_port() {
        let mk = |data: &[&str]| LedgerEvent { data: data.iter().map(|s| s.to_string()).collect(), ..Default::default() };
        assert_eq!(mk(&["J:\\$Mft"]).letter().as_deref(), Some("J"));
        assert_eq!(mk(&["j:"]).letter().as_deref(), Some("J"));
        assert_eq!(mk(&["\\Device\\HarddiskVolume22"]).letter(), None);
        assert_eq!(mk(&["\\Device\\Harddisk6\\DR10"]).disk(), Some(6));
        assert_eq!(mk(&["\\Device\\HarddiskVolume22"]).disk(), None, "a volume device is not a disk");
        assert_eq!(mk(&["\\Device\\RaidPort3"]).port(), Some(3));
    }

    #[test]
    fn the_table_and_the_classification_agree() {
        for (provider, ids) in SYSTEM_EVENTS {
            for id in ids {
                assert!(kind_of(provider, *id).is_some(), "{provider} {id} is queried but has no meaning");
            }
        }
        assert_eq!(kind_of("disk", 158), Some(Kind::Reenumerated));
        assert_eq!(kind_of("disk", 999), None);
        assert!(keeps("Microsoft-Windows-Kernel-PnP", 1010, &["USB\\VID_05E3&PID_0625\\9".to_string()]));
        assert!(!keeps("Microsoft-Windows-Kernel-PnP", 1010, &["SWD\\MMDEVAPI\\x".to_string()]), "a software device coming and going is not a drop");
        assert!(!keeps("Microsoft-Windows-Kernel-PnP", 1010, &[]), "no device named, nothing kept");
    }

    #[test]
    fn the_dock_is_the_devices_the_list_names() {
        let p: Vec<String> = ["VID_05E3&PID_0625\\9&01000001", "VID_05E3&PID_0610\\9&1000002", "VID_1DA0"].iter().map(|s| s.to_string()).collect();
        assert!(is_dock_device("USB\\VID_05E3&PID_0625\\9&01000001&0&1", &p));
        assert!(
            !is_dock_device("USB\\VID_05E3&PID_0625\\5&01000003&0&2", &p),
            "a Genesys hub of another product is not the dock's: the instance path decides, not the id"
        );
        assert!(!is_dock_device("USB\\VID_05E3&PID_0610\\6&01000004&0&1", &p));
        assert!(is_dock_device("usb\\vid_1da0&pid_2188\\8&01000005&0&10", &p), "case does not matter");
        assert!(!is_dock_device("USB\\VID_046D&PID_0AB7\\LT_2106", &p), "a mouse receiver is not the dock");
        assert!(!is_dock_device("USB\\VID_05E3&PID_0625", &[String::new()]), "an empty pattern matches nothing");
    }

    #[test]
    fn no_message_coaches() {
        let sample = [
            scope_words(&Incident {
                start_epoch: 0,
                end_epoch: 0,
                start: "2026-11-10T19:57:42".into(),
                end: "2026-11-10T19:57:46".into(),
                scope: Scope::SingleDrive,
                counts: BTreeMap::new(),
                events: 1,
                enclosure_removed: vec![],
                drives: vec![Affected { id: "i".into(), name: "R".into(), serial: "s".into(), by: "disk 3".into(), confirmed: false, inferred: false }],
                unresolved_disks: vec![],
                unresolved_volumes: vec![],
                around: None,
                resets: 1,
                failed_writes: 0,
                basis: "b".into(),
            }),
            "The pattern points at the dock, its cable, its USB port or its power, not at one drive.".to_string(),
        ];
        for s in sample {
            for w in WORDS_BANNED {
                assert!(!s.to_lowercase().contains(w), "{s:?} contains {w:?}");
            }
        }
    }
}
