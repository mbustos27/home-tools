//! Phase 0 throwaway. Read-only: asks Windows the questions the research could not answer from documents, as an UNELEVATED process, and prints what came back.
//! It never writes to a drive and never ejects anything.
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;

use windows::Win32::Foundation::{CloseHandle, HANDLE, PROPERTYKEY};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
    OPEN_EXISTING,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SetErrorMode};
use windows::Win32::System::EventLog::{EVT_HANDLE, EvtClose, EvtNext, EvtQuery, EvtQueryChannelPath, EvtQueryReverseDirection};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::{
    DEVICE_SEEK_PENALTY_DESCRIPTOR, DEVICE_TRIM_DESCRIPTOR, DISK_EXTENT, IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, STORAGE_DEVICE_DESCRIPTOR,
    STORAGE_PROPERTY_ID, STORAGE_PROPERTY_QUERY, StorageDeviceProperty, StorageDeviceSeekPenaltyProperty, StorageDeviceTrimProperty, VOLUME_DISK_EXTENTS,
};
use windows::Win32::UI::Shell::PropertiesSystem::{GPS_DEFAULT, IPropertyStore, SHGetPropertyStoreFromParsingName};
use windows::core::{GUID, PCWSTR};

/// CTL_CODE(IOCTL_VOLUME_BASE = 0x56, 0, METHOD_BUFFERED, FILE_ANY_ACCESS); the crate does not export it.
const IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS: u32 = 0x0056_0000;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

fn letters() -> Vec<char> {
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8).filter(|i| mask & (1 << i) != 0).map(|i| (b'A' + i) as char).collect()
}

fn section(title: &str) {
    println!("\n=== {title}");
}

fn volumes() {
    section("1. Win32 volume facts (GetDriveTypeW, GetVolumeInformationW, GetDiskFreeSpaceExW)");
    unsafe { SetErrorMode(SEM_FAILCRITICALERRORS) };
    for l in letters() {
        let root = wide(&format!("{l}:\\"));
        let ty = unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) };
        let (mut label, mut fs, mut serial) = ([0u16; 261], [0u16; 261], 0u32);
        let info = unsafe { GetVolumeInformationW(PCWSTR(root.as_ptr()), Some(&mut label), Some(&mut serial), None, None, Some(&mut fs)) };
        let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
        let space = unsafe { GetDiskFreeSpaceExW(PCWSTR(root.as_ptr()), Some(&mut avail), Some(&mut total), Some(&mut free)) };
        println!(
            "{l}: type={ty} (3=fixed 2=removable 5=cdrom) | info={} label={:?} fs={:?} volserial={serial:08X} | space={} total={:.1} GB free={:.1} GB",
            if info.is_ok() { "ok" } else { "ERR" },
            from_wide(&label),
            from_wide(&fs),
            if space.is_ok() { "ok" } else { "ERR" },
            total as f64 / 1e9,
            free as f64 / 1e9
        );
    }
}

fn open_access0(path: &str) -> Result<HANDLE, String> {
    let w = wide(path);
    unsafe { CreateFileW(PCWSTR(w.as_ptr()), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, None) }
        .map_err(|e| e.to_string())
}

fn disk_numbers(letter: char) -> Result<Vec<u32>, String> {
    let h = open_access0(&format!("\\\\.\\{letter}:"))?;
    let mut buf = [0u8; 1024];
    let mut returned = 0u32;
    let r = unsafe {
        DeviceIoControl(h, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, None, 0, Some(buf.as_mut_ptr() as *mut c_void), buf.len() as u32, Some(&mut returned), None)
    };
    let _ = unsafe { CloseHandle(h) };
    r.map_err(|e| format!("DeviceIoControl: {e}"))?;
    // never cast a byte buffer to a struct reference: it is not aligned (debug builds panic, release builds are undefined behaviour). Copy out with read_unaligned.
    let base = buf.as_ptr();
    let n = unsafe { std::ptr::read_unaligned(base as *const u32) } as usize;
    let first = unsafe { base.add(std::mem::offset_of!(VOLUME_DISK_EXTENTS, Extents)) } as *const DISK_EXTENT;
    Ok((0..n.min(8)).map(|i| unsafe { first.add(i).read_unaligned() }.DiskNumber).collect())
}

fn query_property(h: HANDLE, id: STORAGE_PROPERTY_ID) -> Result<Vec<u8>, String> {
    let q = STORAGE_PROPERTY_QUERY { PropertyId: id, QueryType: PropertyStandardQuery, AdditionalParameters: [0] };
    let mut buf = vec![0u8; 4096];
    let mut returned = 0u32;
    unsafe {
        DeviceIoControl(
            h,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some(&q as *const _ as *const c_void),
            size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            Some(buf.as_mut_ptr() as *mut c_void),
            buf.len() as u32,
            Some(&mut returned),
            None,
        )
    }
    .map_err(|e| e.to_string())?;
    buf.truncate(returned as usize);
    Ok(buf)
}

fn cstr_at(buf: &[u8], off: u32) -> String {
    if off == 0 || off as usize >= buf.len() {
        return String::new();
    }
    let s = &buf[off as usize..];
    let end = s.iter().position(|&b| b == 0).unwrap_or(s.len());
    String::from_utf8_lossy(&s[..end]).trim().to_string()
}

fn ioctls() {
    section("2. IOCTLs on access-0 handles (no admin?): volume -> disk number, then disk properties");
    let mut seen = Vec::new();
    for l in letters() {
        match disk_numbers(l) {
            Ok(nums) => {
                println!("{l}: -> disk(s) {nums:?}");
                for n in nums {
                    if !seen.contains(&n) {
                        seen.push(n);
                    }
                }
            }
            Err(e) => println!("{l}: volume handle / extents FAILED: {e}"),
        }
    }
    for n in seen {
        let path = format!("\\\\.\\PhysicalDrive{n}");
        let h = match open_access0(&path) {
            Ok(h) => h,
            Err(e) => {
                println!("PhysicalDrive{n}: open with access 0 FAILED: {e}");
                continue;
            }
        };
        let desc = match query_property(h, StorageDeviceProperty) {
            Ok(b) if b.len() >= size_of::<STORAGE_DEVICE_DESCRIPTOR>() => {
                let d: STORAGE_DEVICE_DESCRIPTOR = unsafe { std::ptr::read_unaligned(b.as_ptr() as *const STORAGE_DEVICE_DESCRIPTOR) };
                format!(
                    "vendor={:?} product={:?} rev={:?} serial={:?} bus={} removable={}",
                    cstr_at(&b, d.VendorIdOffset),
                    cstr_at(&b, d.ProductIdOffset),
                    cstr_at(&b, d.ProductRevisionOffset),
                    cstr_at(&b, d.SerialNumberOffset),
                    d.BusType.0,
                    d.RemovableMedia
                )
            }
            Ok(b) => format!("short answer ({} bytes)", b.len()),
            Err(e) => format!("FAILED: {e}"),
        };
        println!("PhysicalDrive{n}: device descriptor: {desc}   (bus: 7=USB 11=SATA 17=NVMe)");
        let trim = match query_property(h, StorageDeviceTrimProperty) {
            Ok(b) if b.len() >= size_of::<DEVICE_TRIM_DESCRIPTOR>() => {
                format!("TrimEnabled={}", unsafe { std::ptr::read_unaligned(b.as_ptr() as *const DEVICE_TRIM_DESCRIPTOR) }.TrimEnabled)
            }
            Ok(_) => "short answer".into(),
            Err(e) => format!("FAILED: {e}"),
        };
        let seek = match query_property(h, StorageDeviceSeekPenaltyProperty) {
            Ok(b) if b.len() >= size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>() => {
                format!("IncursSeekPenalty={}", unsafe { std::ptr::read_unaligned(b.as_ptr() as *const DEVICE_SEEK_PENALTY_DESCRIPTOR) }.IncursSeekPenalty)
            }
            Ok(_) => "short answer".into(),
            Err(e) => format!("FAILED: {e}"),
        };
        println!("PhysicalDrive{n}: {trim} | {seek}");
        let _ = unsafe { CloseHandle(h) };
    }
}

fn wmi_storage() {
    section("3. WMI root\\Microsoft\\Windows\\Storage (MSFT_Disk, MSFT_Partition) via the wmi crate");
    let con = match wmi::WMIConnection::with_namespace_path("ROOT\\Microsoft\\Windows\\Storage") {
        Ok(c) => c,
        Err(e) => {
            println!("connection FAILED: {e}");
            return;
        }
    };
    let show = |class: &str, query: &str| {
        let rows: Result<Vec<HashMap<String, wmi::Variant>>, _> = con.raw_query(query);
        match rows {
            Ok(rows) => {
                println!("{class}: {} row(s)", rows.len());
                for r in rows {
                    let mut keys: Vec<_> = r.keys().cloned().collect();
                    keys.sort();
                    let line: Vec<String> = keys.iter().filter(|k| !k.starts_with("__")).map(|k| format!("{k}={:?}", r[k])).collect();
                    println!("  {}", line.join(" | "));
                }
            }
            Err(e) => println!("{class}: query FAILED: {e}"),
        }
    };
    show(
        "MSFT_Disk",
        "SELECT Number, FriendlyName, SerialNumber, Size, BusType, PartitionStyle, Guid, Signature, Location, HealthStatus, IsOffline FROM MSFT_Disk",
    );
    show("MSFT_Partition", "SELECT DriveLetter, DiskNumber, PartitionNumber, Size FROM MSFT_Partition");
}

fn bitlocker() {
    section("4. BitLocker shell property System.Volume.BitLockerProtection (raw value per letter)");
    if let Err(e) = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok() {
        println!("CoInitializeEx FAILED: {e}");
        return;
    }
    let key = PROPERTYKEY { fmtid: GUID::from_u128(0x2D15A9A1_A556_4189_91AD_027458F11A07), pid: 1717 };
    for l in letters() {
        let path = wide(&format!("{l}:\\"));
        let store: Result<IPropertyStore, _> = unsafe { SHGetPropertyStoreFromParsingName(PCWSTR(path.as_ptr()), None, GPS_DEFAULT) };
        match store {
            Ok(s) => match unsafe { s.GetValue(&key) } {
                Ok(v) => println!("{l}: raw = {v}  (debug: {v:?})"),
                Err(e) => println!("{l}: GetValue FAILED: {e}"),
            },
            Err(e) => println!("{l}: property store FAILED: {e}"),
        }
    }
}

fn count_events(provider: &str, ids: &[u32], hours: u32) -> Result<usize, String> {
    let idx = ids.iter().map(|i| format!("EventID={i}")).collect::<Vec<_>>().join(" or ");
    let xpath = format!("*[System[Provider[@Name='{provider}'] and ({idx}) and TimeCreated[timediff(@SystemTime) <= {}]]]", hours as u64 * 3_600_000);
    let (chan, q) = (wide("System"), wide(&xpath));
    let handle = unsafe { EvtQuery(None, PCWSTR(chan.as_ptr()), PCWSTR(q.as_ptr()), EvtQueryChannelPath.0 | EvtQueryReverseDirection.0) }
        .map_err(|e| format!("EvtQuery: {e}"))?;
    let mut count = 0usize;
    loop {
        let mut events = [0isize; 32];
        let mut returned = 0u32;
        let r = unsafe { EvtNext(handle, &mut events, 1000, 0, &mut returned) };
        for e in events.iter().take(returned as usize) {
            let _ = unsafe { EvtClose(EVT_HANDLE(*e)) };
        }
        count += returned as usize;
        if let Err(e) = r {
            let _ = unsafe { EvtClose(handle) };
            // 0x80070103 = ERROR_NO_MORE_ITEMS: the normal end of the list
            return if e.code().0 as u32 == 0x8007_0103 { Ok(count) } else { Err(format!("EvtNext: {e}")) };
        }
    }
}

fn events() {
    section("5. System event log via wevtapi (EvtQuery with XPath), last 168 h, unelevated");
    let sets: [(&str, &[u32]); 7] = [
        ("disk", &[7, 11, 51, 153, 154, 157, 158]),
        ("UASPStor", &[129]),
        ("storahci", &[129]),
        ("stornvme", &[129]),
        ("Ntfs", &[55]),
        ("Microsoft-Windows-Ntfs", &[98, 55]),
        ("Microsoft-Windows-Kernel-PnP", &[219]),
    ];
    for (provider, ids) in sets {
        match count_events(provider, ids, 168) {
            Ok(n) => println!("{provider} {ids:?}: {n} event(s)"),
            Err(e) => println!("{provider} {ids:?}: FAILED: {e}"),
        }
    }
}

fn cpu() {
    section("6. CPU features for sha2");
    println!(
        "sha: {}  sse4.1: {}  avx2: {}",
        std::arch::is_x86_feature_detected!("sha"),
        std::arch::is_x86_feature_detected!("sse4.1"),
        std::arch::is_x86_feature_detected!("avx2")
    );
}

fn main() {
    println!("probe: unelevated read-only checks (pid {})", std::process::id());
    volumes();
    ioctls();
    // COM apartment models differ between the shell and WMI: each gets its own thread
    std::thread::spawn(wmi_storage).join().ok();
    std::thread::spawn(bitlocker).join().ok();
    events();
    cpu();
}
