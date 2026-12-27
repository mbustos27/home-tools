//! What the user typed (a drive letter or a folder), the drive's size and free space, and each drive's guardrail.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    /// "C:" for a drive, the folder path for a folder.
    pub label: String,
    pub root: PathBuf,
    pub letter: Option<char>,
}

/// Reads "C:", "c", "C:\" or a folder path. Errors are the sentence the user sees.
pub fn parse(arg: &str) -> Result<Target, String> {
    let t = arg.trim().trim_end_matches(['\\', '/']);
    let chars: Vec<char> = t.chars().collect();
    let letter = match chars.as_slice() {
        [c] if c.is_ascii_alphabetic() => Some(c.to_ascii_uppercase()),
        [c, ':'] if c.is_ascii_alphabetic() => Some(c.to_ascii_uppercase()),
        _ => None,
    };
    if let Some(l) = letter {
        let root = PathBuf::from(format!("{l}:\\"));
        if !root.exists() {
            return Err(format!("{l}: is not connected (no drive with that letter)."));
        }
        return Ok(Target {
            label: format!("{l}:"),
            root,
            letter: Some(l),
        });
    }
    let p = PathBuf::from(arg.trim());
    if !p.is_dir() {
        return Err(format!("{} does not exist or is not a folder.", arg.trim()));
    }
    Ok(Target {
        label: p.display().to_string(),
        root: p,
        letter: None,
    })
}

/// (total bytes, free bytes) for the volume holding `root`.
#[cfg(windows)]
pub fn space(root: &Path) -> Option<(u64, u64)> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(dir: *const u16, avail: *mut u64, total: *mut u64, free: *mut u64) -> i32;
    }
    let w: Vec<u16> = root.as_os_str().encode_wide().chain(Some(0)).collect();
    let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
    // SAFETY: w is NUL-terminated and the three out-pointers are valid u64s.
    let ok = unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut avail, &mut total, &mut free) };
    (ok != 0).then_some((total, free))
}

#[cfg(not(windows))]
pub fn space(_root: &Path) -> Option<(u64, u64)> {
    None
}

/// Letters of the fixed (internal or always-attached) drives, in order.
#[cfg(windows)]
pub fn fixed_drives() -> Vec<char> {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetLogicalDrives() -> u32;
        fn GetDriveTypeW(root: *const u16) -> u32;
    }
    const DRIVE_FIXED: u32 = 3;
    // SAFETY: no arguments.
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| (b'A' + i) as char)
        .filter(|l| {
            let w: Vec<u16> = format!("{l}:\\").encode_utf16().chain(Some(0)).collect();
            // SAFETY: w is NUL-terminated.
            unsafe { GetDriveTypeW(w.as_ptr()) == DRIVE_FIXED }
        })
        .collect()
}

#[cfg(not(windows))]
pub fn fixed_drives() -> Vec<char> {
    Vec::new()
}

/// Whether the drive is solid-state: Some(true) when Windows reports no seek penalty, None when it
/// cannot tell. Opens the volume with no read or write access: a metadata query only.
#[cfg(windows)]
pub fn is_ssd(letter: char) -> Option<bool> {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    extern "system" {
        fn CreateFileW(name: *const u16, access: u32, share: u32, sa: *mut c_void, disp: u32, flags: u32, tmpl: *mut c_void) -> isize;
        fn DeviceIoControl(
            h: isize,
            code: u32,
            inb: *const c_void,
            insz: u32,
            outb: *mut c_void,
            outsz: u32,
            ret: *mut u32,
            ov: *mut c_void,
        ) -> i32;
        fn CloseHandle(h: isize) -> i32;
    }
    #[repr(C)]
    struct Query {
        property_id: u32,
        query_type: u32,
        extra: [u8; 4],
    }
    #[repr(C)]
    #[derive(Default)]
    struct SeekPenalty {
        version: u32,
        size: u32,
        incurs: u8,
    }
    const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
    const SEEK_PENALTY_PROPERTY: u32 = 7;
    let name: Vec<u16> = format!(r"\\.\{letter}:").encode_utf16().chain(Some(0)).collect();
    // SAFETY: name is NUL-terminated; access 0 asks for no read or write rights.
    let h = unsafe { CreateFileW(name.as_ptr(), 0, 3, std::ptr::null_mut(), 3, 0, std::ptr::null_mut()) };
    if h == -1 {
        return None;
    }
    let q = Query {
        property_id: SEEK_PENALTY_PROPERTY,
        query_type: 0,
        extra: [0; 4],
    };
    let mut out = SeekPenalty::default();
    let mut got = 0u32;
    // SAFETY: q and out are valid for their stated sizes; h is a live handle closed below.
    let ok = unsafe {
        DeviceIoControl(
            h,
            IOCTL_STORAGE_QUERY_PROPERTY,
            (&q as *const Query).cast(),
            std::mem::size_of::<Query>() as u32,
            (&mut out as *mut SeekPenalty).cast(),
            std::mem::size_of::<SeekPenalty>() as u32,
            &mut got,
            std::ptr::null_mut(),
        )
    };
    // SAFETY: h came from CreateFileW above.
    unsafe { CloseHandle(h) };
    (ok != 0 && got >= 9).then_some(out.incurs == 0)
}

#[cfg(not(windows))]
pub fn is_ssd(_letter: char) -> Option<bool> {
    None
}

/// Storage Sense as Windows has it set for this account (read-only registry query).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StorageSense {
    pub on: bool,
    pub cleans_temp: bool,
    /// Days after which Downloads files go; 0 = never.
    pub downloads_days: u32,
    /// How often it runs in days; 0 = only when free space is low.
    pub every_days: u32,
}

pub fn storage_sense() -> Option<StorageSense> {
    let out = std::process::Command::new("reg")
        .args([
            "query",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\StorageSense\Parameters\StoragePolicy",
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(parse_storage_sense(&String::from_utf8_lossy(&out.stdout)))
}

fn parse_storage_sense(text: &str) -> StorageSense {
    let val = |name: &str| -> u32 {
        text.lines()
            .map(str::split_whitespace)
            .filter_map(|mut w| {
                let n = w.next()?;
                let _ty = w.next()?;
                let v = w.next()?;
                (n == name).then(|| u32::from_str_radix(v.trim_start_matches("0x"), 16).unwrap_or(0))
            })
            .next()
            .unwrap_or(0)
    };
    StorageSense {
        on: val("01") == 1,
        cleans_temp: val("04") == 1,
        downloads_days: val("512"),
        every_days: val("2048"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_letters_in_every_spelling() {
        for a in ["c", "C", "c:", "C:", "C:\\", "C:/"] {
            let t = parse(a).unwrap();
            assert_eq!(t.label, "C:");
            assert_eq!(t.root, PathBuf::from("C:\\"));
        }
    }

    #[test]
    fn missing_folder_says_so() {
        let e = parse(r"C:\no\such\folder\here-xyz").unwrap_err();
        assert!(e.contains("does not exist"), "{e}");
    }

    #[test]
    fn storage_sense_registry_text() {
        let t = "\r\nHKEY_CURRENT_USER\\...\\StoragePolicy\r\n    01    REG_DWORD    0x1\r\n    04    REG_DWORD    0x1\r\n    512    REG_DWORD    0x0\r\n    2048    REG_DWORD    0x7\r\n";
        assert_eq!(
            parse_storage_sense(t),
            StorageSense {
                on: true,
                cleans_temp: true,
                downloads_days: 0,
                every_days: 7
            }
        );
        assert_eq!(parse_storage_sense(""), StorageSense::default());
    }
}
