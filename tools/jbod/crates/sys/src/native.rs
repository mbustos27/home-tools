//! The Windows sources, read natively and unelevated (docs/PHASE0.md proved every call here works without admin): lettered volumes and their disk, the disk's model, bus and health,
//! BitLocker's raw state, and the System event log. A part that cannot be read is reported as a warning and the field stays empty (`None`): it is never turned into "healthy", "off" or "none".
//!
//! COM has two apartment models that must not share a thread: the shell property store (BitLocker) wants a single-threaded apartment and WMI a multi-threaded one, so each runs on its own
//! thread, with a time limit, and a thread that does not answer is abandoned.
use std::collections::{BTreeMap, HashMap};
use std::ffi::c_void;
use std::sync::mpsc;
use std::time::Duration;

use jbod_core::clock::round1;
use jbod_core::drops::{self, ChannelNote, GapNote, LedgerEvent};
use jbod_core::types::{Events, LiveVolume};
use windows::Win32::Foundation::{CloseHandle, HANDLE, PROPERTYKEY, SYSTEMTIME};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
    OPEN_EXISTING,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SetErrorMode};
use windows::Win32::System::EventLog::{EVT_HANDLE, EvtClose, EvtNext, EvtQuery, EvtQueryChannelPath, EvtQueryReverseDirection, EvtRender, EvtRenderEventXml};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::{DISK_EXTENT, VOLUME_DISK_EXTENTS};
use windows::Win32::System::Time::SystemTimeToTzSpecificLocalTime;
use windows::Win32::UI::Shell::PropertiesSystem::{GPS_DEFAULT, IPropertyStore, SHGetPropertyStoreFromParsingName};
use windows::core::{GUID, PCWSTR};

/// CTL_CODE(IOCTL_VOLUME_BASE = 0x56, 0, METHOD_BUFFERED, FILE_ANY_ACCESS); the crate does not export it.
const IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS: u32 = 0x0056_0000;
const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_FIXED: u32 = 3;
const GIB: f64 = 1_073_741_824.0;
/// How long one part (the shell, WMI, the event log) may take before it is given up on.
const PART_LIMIT: Duration = Duration::from_secs(30);

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// The name Windows gives a bus type number (MSFT_Disk.BusType), as `Get-Disk` prints it.
pub fn bus_name(code: u32) -> String {
    match code {
        0 => "Unknown",
        1 => "SCSI",
        2 => "ATAPI",
        3 => "ATA",
        4 => "1394",
        5 => "SSA",
        6 => "Fibre Channel",
        7 => "USB",
        8 => "RAID",
        9 => "iSCSI",
        10 => "SAS",
        11 => "SATA",
        12 => "SD",
        13 => "MMC",
        15 => "File Backed Virtual",
        16 => "Storage Spaces",
        17 => "NVMe",
        18 => "Microsoft Reserved",
        other => return format!("bus {other}"),
    }
    .to_string()
}

/// The word `Get-Disk` prints for MSFT_Disk.HealthStatus. A number it does not know stays a number, never "Healthy".
pub fn health_name(code: u32) -> String {
    match code {
        0 => "Healthy".to_string(),
        1 => "Warning".to_string(),
        2 => "Unhealthy".to_string(),
        5 => "Unknown".to_string(),
        other => format!("status {other}"),
    }
}

/// Bytes as the inventory counts them: gibibytes to one decimal place.
pub fn gib(bytes: u64) -> f64 {
    round1(bytes as f64 / GIB)
}

fn letters() -> Vec<char> {
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8).filter(|i| mask & (1 << i) != 0).map(|i| (b'A' + i) as char).collect()
}

fn open_access0(path: &str) -> Result<HANDLE, String> {
    let w = wide(path);
    unsafe { CreateFileW(PCWSTR(w.as_ptr()), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, None) }
        .map_err(|e| e.to_string())
}

/// The disk number(s) a volume lives on.
fn disk_numbers(letter: char) -> Result<Vec<u32>, String> {
    let h = open_access0(&format!("\\\\.\\{letter}:"))?;
    let mut buf = [0u8; 1024];
    let mut returned = 0u32;
    let r = unsafe {
        DeviceIoControl(h, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, None, 0, Some(buf.as_mut_ptr() as *mut c_void), buf.len() as u32, Some(&mut returned), None)
    };
    let _ = unsafe { CloseHandle(h) };
    r.map_err(|e| format!("DeviceIoControl: {e}"))?;
    // never cast a byte buffer to a struct reference: it is not aligned. Copy out with read_unaligned.
    let base = buf.as_ptr();
    let n = unsafe { std::ptr::read_unaligned(base as *const u32) } as usize;
    let first = unsafe { base.add(std::mem::offset_of!(VOLUME_DISK_EXTENTS, Extents)) } as *const DISK_EXTENT;
    Ok((0..n.min(8)).map(|i| unsafe { first.add(i).read_unaligned() }.DiskNumber).collect())
}

/// What Win32 says about each lettered fixed or removable volume (label, file system, size, free space, disk number). Network drives and optical drives are not drives of this suite.
fn win32_volumes() -> Vec<(LiveVolume, Option<String>)> {
    unsafe { SetErrorMode(SEM_FAILCRITICALERRORS) };
    let mut out = Vec::new();
    for l in letters() {
        let root = wide(&format!("{l}:\\"));
        let ty = unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) };
        if ty != DRIVE_FIXED && ty != DRIVE_REMOVABLE {
            continue;
        }
        let (mut label, mut fs) = ([0u16; 261], [0u16; 261]);
        let info = unsafe { GetVolumeInformationW(PCWSTR(root.as_ptr()), Some(&mut label), None, None, None, Some(&mut fs)) };
        let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
        let space = unsafe { GetDiskFreeSpaceExW(PCWSTR(root.as_ptr()), Some(&mut avail), Some(&mut total), Some(&mut free)) };
        let mut problem = None;
        if let Err(e) = &info {
            problem = Some(format!("{l}: label and file system: {e}"));
        }
        if let Err(e) = &space {
            problem = Some(format!("{l}: size and free space: {e}"));
        }
        let (disk_number, extent_problem) = match disk_numbers(l) {
            Ok(n) => (n.first().map(|d| i64::from(*d)), None),
            Err(e) => (None, Some(format!("{l}: disk number: {e}"))),
        };
        out.push((
            LiveVolume {
                letter: l.to_string(),
                label: info.is_ok().then(|| from_wide(&label)),
                file_system: info.is_ok().then(|| from_wide(&fs)),
                size_gb: space.is_ok().then(|| gib(total)),
                free_gb: space.is_ok().then(|| gib(free)),
                disk_number,
                ..Default::default()
            },
            problem.or(extent_problem),
        ));
    }
    out
}

fn variant_u32(v: Option<&wmi::Variant>) -> Option<u32> {
    use wmi::Variant::*;
    match v? {
        UI1(n) => Some(u32::from(*n)),
        UI2(n) => Some(u32::from(*n)),
        UI4(n) => Some(*n),
        UI8(n) => u32::try_from(*n).ok(),
        I1(n) => u32::try_from(*n).ok(),
        I2(n) => u32::try_from(*n).ok(),
        I4(n) => u32::try_from(*n).ok(),
        I8(n) => u32::try_from(*n).ok(),
        _ => None,
    }
}

fn variant_string(v: Option<&wmi::Variant>) -> Option<String> {
    match v? {
        wmi::Variant::String(s) => Some(s.trim().to_string()).filter(|s| !s.is_empty()),
        _ => None,
    }
}

/// What a disk is called, how it is attached and what Windows thinks of its health, by disk number (WMI, `ROOT\Microsoft\Windows\Storage`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DiskFacts {
    pub model: Option<String>,
    pub bus: Option<String>,
    pub health: Option<String>,
    pub serial: Option<String>,
}

fn wmi_disks() -> Result<BTreeMap<i64, DiskFacts>, String> {
    let con = wmi::WMIConnection::with_namespace_path("ROOT\\Microsoft\\Windows\\Storage").map_err(|e| e.to_string())?;
    let rows: Vec<HashMap<String, wmi::Variant>> =
        con.raw_query("SELECT Number, FriendlyName, BusType, HealthStatus, SerialNumber FROM MSFT_Disk").map_err(|e| e.to_string())?;
    let mut out = BTreeMap::new();
    for r in rows {
        let Some(n) = variant_u32(r.get("Number")) else { continue };
        out.insert(
            i64::from(n),
            DiskFacts {
                model: variant_string(r.get("FriendlyName")),
                bus: variant_u32(r.get("BusType")).map(bus_name),
                health: variant_u32(r.get("HealthStatus")).map(health_name),
                serial: variant_string(r.get("SerialNumber")).map(|s| s.trim_end_matches('.').to_string()).filter(|s| !s.is_empty()),
            },
        );
    }
    Ok(out)
}

/// BitLocker's `System.Volume.BitLockerProtection` for each letter, as the raw integer the shell reports (1 on, 2 off). The model reads anything else as unknown, never as off.
fn bitlocker_raw(letters: &[String]) -> Result<BTreeMap<String, Option<i64>>, String> {
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok().map_err(|e| format!("CoInitializeEx: {e}"))?;
    let key = PROPERTYKEY { fmtid: GUID::from_u128(0x2D15A9A1_A556_4189_91AD_027458F11A07), pid: 1717 };
    let mut out = BTreeMap::new();
    for l in letters {
        let path = wide(&format!("{l}:\\"));
        let store: Result<IPropertyStore, _> = unsafe { SHGetPropertyStoreFromParsingName(PCWSTR(path.as_ptr()), None, GPS_DEFAULT) };
        let raw = store.ok().and_then(|s| unsafe { s.GetValue(&key) }.ok()).and_then(|v| v.to_string().trim().parse::<i64>().ok());
        out.insert(l.clone(), raw);
    }
    Ok(out)
}

/// Run `f` on its own thread and give it `PART_LIMIT`: a part that hangs (WMI on a sick bus) must not hang the suite.
fn bounded<T: Send + 'static>(what: &str, f: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(PART_LIMIT).map_err(|_| format!("{what} did not answer within {} s", PART_LIMIT.as_secs()))
}

/// Every lettered fixed or removable volume with its disk's facts. The warnings say which part could not be read; the field it would have filled is left empty.
pub fn live_volumes() -> (Vec<LiveVolume>, Vec<String>) {
    let mut warnings = Vec::new();
    let found = match bounded("the volume query", win32_volumes) {
        Ok(v) => v,
        Err(e) => return (Vec::new(), vec![e]),
    };
    let letters: Vec<String> = found.iter().map(|(v, _)| v.letter.clone()).collect();
    let disks = match bounded("WMI", wmi_disks).and_then(|r| r) {
        Ok(d) => Some(d),
        Err(e) => {
            warnings.push(format!("model, bus and health of the disks could not be read: {e}"));
            None
        }
    };
    let bitlocker = match bounded("the shell", move || bitlocker_raw(&letters)).and_then(|r| r) {
        Ok(b) => Some(b),
        Err(e) => {
            warnings.push(format!("BitLocker state could not be read: {e}"));
            None
        }
    };
    let mut volumes = Vec::new();
    for (mut v, problem) in found {
        if let Some(p) = problem {
            warnings.push(p);
        }
        if let (Some(d), Some(n)) = (&disks, v.disk_number)
            && let Some(f) = d.get(&n)
        {
            (v.model, v.bus, v.health, v.serial) = (f.model.clone(), f.bus.clone(), f.health.clone(), f.serial.clone());
        }
        if let Some(b) = &bitlocker {
            v.bitlocker = b.get(&v.letter).copied().flatten();
        }
        volumes.push(v);
    }
    (volumes, warnings)
}

// ---------------------------------------------------------------------------------------------------------------------------------------------------------------------- the event log

/// The provider and event ids the suite watches. `disk 158` and `Microsoft-Windows-Ntfs 98` are read and shown but are not alerts (docs/MIGRATION.md D8, D23).
pub const WATCHED: [(&str, &[u32]); 6] = [
    ("disk", &[7, 11, 51, 153, 154, 157, 158]),
    ("UASPStor", &[129]),
    ("storahci", &[129]),
    ("stornvme", &[129]),
    ("Ntfs", &[55]),
    ("Microsoft-Windows-Ntfs", &[55, 98, 140]),
];

/// The XPath that selects one provider's events in the last `hours`.
pub fn event_xpath(provider: &str, ids: &[u32], hours: u32) -> String {
    let idx = ids.iter().map(|i| format!("EventID={i}")).collect::<Vec<_>>().join(" or ");
    format!("*[System[Provider[@Name='{provider}'] and ({idx}) and TimeCreated[timediff(@SystemTime) <= {}]]]", u64::from(hours) * 3_600_000)
}

/// `SystemTime='2026-10-27T05:12:03.1234567Z'` out of an event's XML, as a UTC SYSTEMTIME.
pub fn parse_event_time(xml: &str) -> Option<SYSTEMTIME> {
    let at = xml.find("SystemTime='").or_else(|| xml.find("SystemTime=\""))? + "SystemTime='".len();
    let s = &xml[at..];
    let num = |from: usize, to: usize| s.get(from..to)?.parse::<u16>().ok();
    if s.as_bytes().get(10) != Some(&b'T') {
        return None;
    }
    Some(SYSTEMTIME {
        wYear: num(0, 4)?,
        wMonth: num(5, 7)?,
        wDayOfWeek: 0,
        wDay: num(8, 10)?,
        wHour: num(11, 13)?,
        wMinute: num(14, 16)?,
        wSecond: num(17, 19)?,
        wMilliseconds: 0,
    })
}

fn local_text(utc: &SYSTEMTIME) -> Option<String> {
    let mut local = SYSTEMTIME::default();
    unsafe { SystemTimeToTzSpecificLocalTime(None, utc, &mut local) }.ok()?;
    Some(format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}", local.wYear, local.wMonth, local.wDay, local.wHour, local.wMinute, local.wSecond))
}

fn render_xml(event: EVT_HANDLE) -> Option<String> {
    let mut buf = vec![0u16; 4096];
    loop {
        let (mut used, mut props) = (0u32, 0u32);
        let r = unsafe { EvtRender(None, event, EvtRenderEventXml.0, (buf.len() * 2) as u32, Some(buf.as_mut_ptr() as *mut c_void), &mut used, &mut props) };
        match r {
            Ok(()) => return Some(from_wide(&buf)),
            // 0x8007007A = ERROR_INSUFFICIENT_BUFFER: `used` is the size needed in bytes
            Err(e) if e.code().0 as u32 == 0x8007_007A && (used as usize) > buf.len() * 2 => buf.resize((used as usize).div_ceil(2) + 1, 0),
            Err(_) => return None,
        }
    }
}

/// Every event of one provider and id set in the last `hours`: how many, and the local time of the newest of each id.
fn query_events(provider: &str, ids: &[u32], hours: u32) -> Result<Vec<(u32, Option<String>)>, String> {
    let (chan, q) = (wide("System"), wide(&event_xpath(provider, ids, hours)));
    let handle = unsafe { EvtQuery(None, PCWSTR(chan.as_ptr()), PCWSTR(q.as_ptr()), EvtQueryChannelPath.0 | EvtQueryReverseDirection.0) }
        .map_err(|e| format!("EvtQuery: {e}"))?;
    let mut found = Vec::new();
    loop {
        let mut events = [0isize; 32];
        let mut returned = 0u32;
        let r = unsafe { EvtNext(handle, &mut events, 1000, 0, &mut returned) };
        for e in events.iter().take(returned as usize) {
            let ev = EVT_HANDLE(*e);
            if let Some(xml) = render_xml(ev) {
                let id = xml
                    .find("<EventID")
                    .and_then(|a| xml[a..].find('>').map(|b| &xml[a + b + 1..]))
                    .and_then(|t| t.split('<').next())
                    .and_then(|t| t.trim().parse::<u32>().ok());
                if let Some(id) = id {
                    found.push((id, parse_event_time(&xml).and_then(|t| local_text(&t))));
                }
            }
            let _ = unsafe { EvtClose(ev) };
        }
        if let Err(e) = r {
            let _ = unsafe { EvtClose(handle) };
            // 0x80070103 = ERROR_NO_MORE_ITEMS: the normal end of the list
            return if e.code().0 as u32 == 0x8007_0103 { Ok(found) } else { Err(format!("EvtNext: {e}")) };
        }
    }
}

/// Counts of the watched events in the last `hours`, with the local time of the newest of each. An error from any provider fails the whole read: a partial answer would read as "no trouble".
pub fn events(hours: u32) -> Result<Events, String> {
    let mut e = Events { since_hours: hours, ..Default::default() };
    for (provider, ids) in WATCHED {
        for (id, time) in query_events(provider, ids, hours)? {
            let key = format!("{provider} {id}");
            *e.counts.entry(key.clone()).or_default() += 1;
            e.total += 1;
            if let Some(t) = time {
                let last = e.last.entry(key).or_default();
                if t > *last {
                    *last = t;
                }
            }
        }
    }
    Ok(e)
}

/// The same read with a time limit.
pub fn events_bounded(hours: u32) -> Result<Events, String> {
    bounded("the event log", move || events(hours)).and_then(|r| r)
}

// ---------------------------------------------------------------------------------------------------------------------------------------------------------------------- the drop ledger's capture

/// The first capture reads everything the logs still hold; give it longer than the other parts.
const CAPTURE_LIMIT: Duration = Duration::from_secs(180);

/// What one read of the logs found, in record id order per log, not yet tied to any drive.
#[derive(Debug, Clone, Default)]
pub struct Capture {
    /// The events kept, and a line with only a record id for each event that could be found but not read.
    pub events: Vec<LedgerEvent>,
    pub log_oldest_epoch: Option<i64>,
    pub log_oldest_at: String,
    /// One note per log: whether it was read, and the oldest and newest record id it held (what was read through).
    pub channels: Vec<ChannelNote>,
    /// Holes found: a log that was cleared, events that rolled off before they were read, events that could not be read at all.
    pub notes: Vec<GapNote>,
}

/// The System log's query for the events the ledger keeps, newer than record `after` when given.
pub fn system_xpath(after: Option<i64>) -> String {
    let parts: Vec<String> = drops::SYSTEM_EVENTS
        .iter()
        .map(|(provider, ids)| {
            let idx = ids.iter().map(|i| format!("EventID={i}")).collect::<Vec<_>>().join(" or ");
            format!("(Provider[@Name='{provider}'] and ({idx}))")
        })
        .collect();
    let mut cond = format!("({})", parts.join(" or "));
    if let Some(r) = after {
        cond.push_str(&format!(" and EventRecordID>{r}"));
    }
    format!("*[System[{cond}]]")
}

/// A Kernel-PnP log's query. Windows' XPath has no `starts-with`, so the USB filter is applied after reading (`drops::keeps`).
pub fn pnp_xpath(ids: &[u32], after: Option<i64>) -> String {
    let idx = ids.iter().map(|i| format!("EventID={i}")).collect::<Vec<_>>().join(" or ");
    match after {
        Some(r) => format!("*[System[({idx}) and EventRecordID>{r}]]"),
        None => format!("*[System[({idx})]]"),
    }
}

/// What reading one log's selected events gave.
struct ChannelRead {
    events: Vec<LedgerEvent>,
    /// Events that could not be rendered at all: no record id to keep them by.
    unknown: usize,
    /// The newest record id of an event read before the first of those, when there was one: reading resumes there so they are tried again.
    before_unknown: Option<i64>,
}

/// Every event a query selects, in record id order, as the ledger keeps them. A failed query is an error, never an empty list. An event that was found and could not be read is not dropped silently:
/// when its record id can be had it is kept as an unparsed line, and when it cannot it is counted.
fn read_channel(chan: &str, query: &str, now: i64, stamp: &str) -> Result<ChannelRead, String> {
    let (c, q) = (wide(chan), wide(query));
    let handle = unsafe { EvtQuery(None, PCWSTR(c.as_ptr()), PCWSTR(q.as_ptr()), EvtQueryChannelPath.0) }.map_err(|e| format!("EvtQuery: {e}"))?;
    let mut out = ChannelRead { events: Vec::new(), unknown: 0, before_unknown: None };
    let mut newest_good: Option<i64> = None;
    loop {
        let mut events = [0isize; 32];
        let mut returned = 0u32;
        let r = unsafe { EvtNext(handle, &mut events, 1000, 0, &mut returned) };
        for e in events.iter().take(returned as usize) {
            let ev = EVT_HANDLE(*e);
            match render_xml(ev) {
                None => {
                    if out.unknown == 0 {
                        out.before_unknown = newest_good;
                    }
                    out.unknown += 1;
                }
                Some(xml) => match drops::parse_event_xml(&xml) {
                    Some(p) => {
                        newest_good = Some(newest_good.map_or(p.rid, |n| n.max(p.rid)));
                        if drops::keeps(&p.provider, p.id, &p.data) {
                            let t = parse_event_time(&xml).and_then(|t| local_text(&t)).unwrap_or_default();
                            out.events.push(LedgerEvent {
                                v: 1,
                                chan: chan.to_string(),
                                rid: p.rid,
                                epoch: p.epoch,
                                t,
                                provider: p.provider,
                                id: p.id,
                                data: p.data,
                                ..Default::default()
                            });
                        }
                    }
                    None => match drops::record_id_of(&xml) {
                        Some(rid) => {
                            newest_good = Some(newest_good.map_or(rid, |n| n.max(rid)));
                            out.events.push(LedgerEvent::unparsed(chan, rid, now, stamp, "the event's XML could not be read"));
                        }
                        None => {
                            if out.unknown == 0 {
                                out.before_unknown = newest_good;
                            }
                            out.unknown += 1;
                        }
                    },
                },
            }
            let _ = unsafe { EvtClose(ev) };
        }
        if let Err(e) = r {
            let _ = unsafe { EvtClose(handle) };
            // 0x80070103 = ERROR_NO_MORE_ITEMS: the normal end of the list
            return if e.code().0 as u32 == 0x8007_0103 { Ok(out) } else { Err(format!("EvtNext: {e}")) };
        }
    }
}

/// The record id of the first (or, `newest`, the last) event of a whole log, whatever it is: how far the log reaches. None: the log holds no events.
fn edge_record(chan: &str, newest: bool) -> Result<Option<i64>, String> {
    let (c, q) = (wide(chan), wide("*"));
    let flags = EvtQueryChannelPath.0 | if newest { EvtQueryReverseDirection.0 } else { 0 };
    let handle = unsafe { EvtQuery(None, PCWSTR(c.as_ptr()), PCWSTR(q.as_ptr()), flags) }.map_err(|e| format!("EvtQuery: {e}"))?;
    let mut events = [0isize; 1];
    let mut returned = 0u32;
    let r = unsafe { EvtNext(handle, &mut events, 1000, 0, &mut returned) };
    let out = if returned == 1 {
        let ev = EVT_HANDLE(events[0]);
        let rid = render_xml(ev).and_then(|xml| drops::record_id_of(&xml));
        let _ = unsafe { EvtClose(ev) };
        rid.map(Some).ok_or_else(|| "the record id at the edge of the log could not be read".to_string())
    } else {
        match r {
            Err(e) if e.code().0 as u32 != 0x8007_0103 => Err(format!("EvtNext: {e}")),
            _ => Ok(None),
        }
    };
    let _ = unsafe { EvtClose(handle) };
    out
}

fn bounds_of(chan: &str) -> Result<Option<drops::Bounds>, String> {
    Ok(match (edge_record(chan, false)?, edge_record(chan, true)?) {
        (Some(oldest), Some(newest)) => Some(drops::Bounds { oldest, newest }),
        _ => None,
    })
}

/// The time of the oldest event in the System log: how far back anything at all can be seen.
fn log_oldest() -> Result<(i64, String), String> {
    let (c, q) = (wide("System"), wide("*"));
    let handle = unsafe { EvtQuery(None, PCWSTR(c.as_ptr()), PCWSTR(q.as_ptr()), EvtQueryChannelPath.0) }.map_err(|e| format!("EvtQuery: {e}"))?;
    let mut events = [0isize; 1];
    let mut returned = 0u32;
    let r = unsafe { EvtNext(handle, &mut events, 1000, 0, &mut returned) };
    let out = if returned == 1 {
        let ev = EVT_HANDLE(events[0]);
        let parsed = render_xml(ev)
            .and_then(|xml| Some((drops::utc_epoch(&xml[xml.find("SystemTime='")? + 12..])?, parse_event_time(&xml).and_then(|t| local_text(&t))?)));
        let _ = unsafe { EvtClose(ev) };
        parsed.ok_or_else(|| "the oldest event could not be read".to_string())
    } else {
        Err(match r {
            Err(e) => format!("EvtNext: {e}"),
            Ok(()) => "the System log has no events".to_string(),
        })
    };
    let _ = unsafe { EvtClose(handle) };
    out
}

/// One log: look at how far it reaches, decide where to read from (`drops::plan_read`: a cleared log is read again from its start, rolled-off events are a gap), read, and say what was read through.
fn capture_channel(
    chan: &str,
    ids: Option<&[u32]>,
    cursors: &BTreeMap<String, drops::Cursor>,
    query_current: bool,
    now: i64,
    stamp: &str,
    out: &mut Capture,
) -> Result<(), String> {
    let bounds = bounds_of(chan)?;
    let plan = drops::plan_read(chan, cursors.get(chan), bounds, query_current, now, stamp);
    let query = match ids {
        None => system_xpath(plan.after),
        Some(ids) => pnp_xpath(ids, plan.after),
    };
    let read = read_channel(chan, &query, now, stamp)?;
    out.notes.extend(plan.note);
    let mut detail = format!("{} {}event(s) kept", read.events.len(), if ids.is_some() { "USB " } else { "" });
    if bounds.is_none() {
        detail.push_str(", the log holds no events");
    }
    let mut note = ChannelNote::new(chan, "read", &detail);
    if let Some(b) = bounds {
        note.oldest_rid = b.oldest;
        // read through the newest record, unless an event that could not be read has no record id: then reading resumes just before it
        note.newest_rid = if read.unknown > 0 { read.before_unknown.or(plan.after).unwrap_or(0).min(b.newest) } else { b.newest };
    }
    if read.unknown > 0 {
        out.notes.push(GapNote {
            chan: chan.to_string(),
            at_epoch: now,
            at: stamp.to_string(),
            kind: "skipped".to_string(),
            detail: format!("{} event(s) could not be rendered at all and have no record id to keep; the next read starts before them", read.unknown),
        });
        note.detail.push_str(&format!(", {} could not be read", read.unknown));
    }
    out.channels.push(note);
    out.events.extend(read.events);
    Ok(())
}

fn capture(cursors: &BTreeMap<String, drops::Cursor>, query_current: bool, now: i64, stamp: &str) -> Result<Capture, String> {
    let mut out = Capture::default();
    // the System log is the one that must answer: without it nothing can be said about drops
    capture_channel(drops::CHAN_SYSTEM, None, cursors, query_current, now, stamp, &mut out)?;
    match log_oldest() {
        Ok((epoch, at)) => (out.log_oldest_epoch, out.log_oldest_at) = (Some(epoch), at),
        Err(e) => out.channels.push(ChannelNote::new("System log start", "unavailable", &e)),
    }
    // the logs that show a dock's hub or front end being removed: readable without admin on most PCs, but one where they are not says so
    for (chan, ids) in [(drops::CHAN_PNP_CONFIG, &drops::PNP_CONFIG_EVENTS[..]), (drops::CHAN_PNP_DEVICES, &drops::PNP_DEVICE_EVENTS[..])] {
        if let Err(e) = capture_channel(chan, Some(ids), cursors, query_current, now, stamp, &mut out) {
            out.channels.push(ChannelNote::new(chan, "unavailable", &e));
        }
    }
    out.events.sort_by(|a, b| (&a.chan, a.rid).cmp(&(&b.chan, b.rid)));
    Ok(out)
}

/// The capture with a time limit. Err when the System log could not be read at all.
pub fn capture_bounded(cursors: &BTreeMap<String, drops::Cursor>, query_current: bool, now: i64, stamp: &str) -> Result<Capture, String> {
    let cursors = cursors.clone();
    let stamp = stamp.to_string();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(capture(&cursors, query_current, now, &stamp));
    });
    rx.recv_timeout(CAPTURE_LIMIT).map_err(|_| format!("the event log did not answer within {} s", CAPTURE_LIMIT.as_secs()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bus_and_health_numbers_have_the_names_get_disk_prints() {
        assert_eq!((bus_name(7), bus_name(11), bus_name(17), bus_name(3)), ("USB".to_string(), "SATA".to_string(), "NVMe".to_string(), "ATA".to_string()));
        assert_eq!(bus_name(99), "bus 99", "a number it does not know stays a number");
        assert_eq!(
            (health_name(0), health_name(1), health_name(2), health_name(5)),
            ("Healthy".to_string(), "Warning".to_string(), "Unhealthy".to_string(), "Unknown".to_string())
        );
        assert_eq!(health_name(3), "status 3", "an unknown health is never read as Healthy");
    }

    #[test]
    fn sizes_are_gibibytes_to_one_decimal_like_the_inventory() {
        assert_eq!(gib(1_000_204_886_016), 931.5, "a 1 TB drive is 931.5 GB in the inventory");
        assert_eq!(gib(0), 0.0);
        assert_eq!(gib(1_073_741_824), 1.0);
    }

    #[test]
    fn the_event_query_names_the_provider_the_ids_and_the_window() {
        let x = event_xpath("disk", &[7, 153], 24);
        assert_eq!(x, "*[System[Provider[@Name='disk'] and (EventID=7 or EventID=153) and TimeCreated[timediff(@SystemTime) <= 86400000]]]");
    }

    #[test]
    fn an_event_time_is_read_out_of_its_xml() {
        let xml = "<Event><System><EventID>153</EventID><TimeCreated SystemTime='2026-10-27T05:12:03.1234567Z'/></System></Event>";
        let t = parse_event_time(xml).unwrap();
        assert_eq!((t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond), (2026, 10, 27, 5, 12, 3));
        assert!(parse_event_time("<Event/>").is_none());
        assert!(parse_event_time("<TimeCreated SystemTime='garbage'/>").is_none());
        assert!(parse_event_time("<TimeCreated SystemTime=\"2026-10-27T05:12:03.0Z\"/>").is_some(), "double quotes too");
    }

    #[test]
    fn the_watched_list_covers_every_event_the_model_alerts_on() {
        let names: Vec<String> = WATCHED.iter().flat_map(|(p, ids)| ids.iter().map(move |i| format!("{p} {i}"))).collect();
        for key in jbod_core::model::STORAGE_TROUBLE {
            assert!(names.contains(&key.to_string()), "{key} is an alert in the model but is never read");
        }
        assert!(
            names.contains(&"disk 158".to_string()) && names.contains(&"Microsoft-Windows-Ntfs 98".to_string()),
            "the two that are shown and not alerted are read"
        );
    }

    #[test]
    fn the_system_query_names_every_provider_and_id_the_ledger_keeps_and_the_cursor() {
        let q = system_xpath(None);
        assert!(
            q.starts_with(
                "*[System[((Provider[@Name='disk'] and (EventID=7 or EventID=11 or EventID=51 or EventID=153 or EventID=154 or EventID=157 or EventID=158))"
            ),
            "{q}"
        );
        for (provider, ids) in drops::SYSTEM_EVENTS {
            assert!(q.contains(&format!("Provider[@Name='{provider}']")), "{provider}");
            for id in ids {
                assert!(q.contains(&format!("EventID={id}")), "{provider} {id}");
            }
        }
        assert!(!q.contains("EventRecordID"));
        assert!(system_xpath(Some(101_999)).ends_with(" and EventRecordID>101999]]"), "{}", system_xpath(Some(101_999)));
        assert_eq!(pnp_xpath(&[1010], Some(8900)), "*[System[(EventID=1010) and EventRecordID>8900]]");
        assert_eq!(pnp_xpath(&[411], None), "*[System[(EventID=411)]]");
    }

    #[test]
    fn a_real_event_xml_is_read_into_what_the_ledger_keeps() {
        let xml = "<Event xmlns='http://schemas.microsoft.com/win/2004/08/events/event'><System><Provider Name='disk'/><EventID Qualifiers='32772'>153</EventID><TimeCreated SystemTime='2026-11-12T23:28:14.2197538Z'/><EventRecordID>102866</EventRecordID></System><EventData><Data>\\Device\\Harddisk3\\DR3</Data><Data>0x1413f0</Data><Data>3</Data><Binary>0F01</Binary></EventData></Event>";
        let p = drops::parse_event_xml(xml).unwrap();
        assert_eq!((p.provider.as_str(), p.id, p.rid), ("disk", 153, 102_866));
        assert_eq!(p.data[0], "\\Device\\Harddisk3\\DR3");
        assert!(drops::keeps(&p.provider, p.id, &p.data));
        let t = parse_event_time(xml).unwrap();
        assert_eq!((t.wHour, t.wMinute), (23, 28), "the epoch and the local text come from the same SystemTime");
    }

    /// Against this PC. Run with `cargo test -p jbod_sys -- --ignored`: it reads the real volumes, WMI, the shell and the event log (read-only, unelevated).
    #[test]
    #[ignore = "reads the real machine"]
    fn the_real_volumes_and_events_can_be_read() {
        let (volumes, warnings) = live_volumes();
        let c = volumes.iter().find(|v| v.letter == "C").expect("C: is always there");
        assert!(c.size_gb.unwrap() > 10.0 && c.free_gb.unwrap() > 0.0 && c.disk_number.is_some(), "{c:?}");
        assert!(c.model.is_some() && c.bus.is_some() && c.health.is_some(), "WMI answered: {c:?} {warnings:?}");
        let e = events_bounded(24).expect("the event log answers unelevated");
        assert_eq!(e.counts.values().sum::<u32>(), e.total);
    }
}
