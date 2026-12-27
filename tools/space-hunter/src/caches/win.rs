//! The Windows calls a move needs: junctions, what kind of drive a letter is, and telling
//! running programs that the user's environment changed.

use std::io;
use std::path::{Path, PathBuf};

const REPARSE_POINT: u32 = 0x400;

/// Whether `p` itself is a junction or symbolic link (not followed).
pub fn is_link(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| attributes(&m) & REPARSE_POINT != 0 || m.file_type().is_symlink())
}

#[cfg(windows)]
fn attributes(m: &std::fs::Metadata) -> u32 {
    use std::os::windows::fs::MetadataExt;
    m.file_attributes()
}

#[cfg(not(windows))]
fn attributes(_m: &std::fs::Metadata) -> u32 {
    0
}

/// Where the junction or link at `p` points, without Windows' `\\?\` prefix. None if `p` is not one.
pub fn link_target(p: &Path) -> Option<PathBuf> {
    if !is_link(p) {
        return None;
    }
    std::fs::read_link(p).ok().map(|t| crate::caches::plain(&t))
}

/// Makes `link` (which must not exist) a directory junction to `target` (an absolute local path).
/// Junctions need no administrator rights and work across local drives.
#[cfg(windows)]
pub fn make_junction(link: &Path, target: &Path) -> io::Result<()> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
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
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const OPEN_EXISTING: u32 = 3;
    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
    const MOUNT_POINT_TAG: u32 = 0xA000_0003;

    let t = crate::caches::plain(target).to_string_lossy().into_owned();
    if crate::caches::letter(Path::new(&t)).is_none() {
        return Err(io::Error::other("a junction needs a target on a lettered local drive"));
    }
    let subst: Vec<u16> = format!(r"\??\{t}").encode_utf16().collect();
    let print: Vec<u16> = t.encode_utf16().collect();
    let path_bytes = (subst.len() + print.len() + 2) * 2;
    let data_len = u16::try_from(8 + path_bytes).map_err(|_| io::Error::other("target path too long for a junction"))?;
    let mut buf: Vec<u8> = Vec::with_capacity(8 + data_len as usize);
    buf.extend(MOUNT_POINT_TAG.to_le_bytes());
    buf.extend(data_len.to_le_bytes());
    buf.extend(0u16.to_le_bytes());
    buf.extend(0u16.to_le_bytes()); // substitute name offset
    buf.extend(((subst.len() * 2) as u16).to_le_bytes());
    buf.extend((((subst.len() + 1) * 2) as u16).to_le_bytes()); // print name offset
    buf.extend(((print.len() * 2) as u16).to_le_bytes());
    for w in subst.iter().chain(&[0]).chain(print.iter()).chain(&[0]) {
        buf.extend(w.to_le_bytes());
    }

    std::fs::create_dir(link)?;
    let name: Vec<u16> = link.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: name is NUL-terminated; the handle is closed below.
    let h = unsafe {
        CreateFileW(
            name.as_ptr(),
            GENERIC_WRITE,
            0,
            std::ptr::null_mut(),
            OPEN_EXISTING,
            OPEN_REPARSE_POINT | BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        )
    };
    if h == -1 {
        let e = io::Error::last_os_error();
        let _ = std::fs::remove_dir(link);
        return Err(e);
    }
    let mut got = 0u32;
    // SAFETY: buf is a complete REPARSE_DATA_BUFFER of the stated length; h is live.
    let ok = unsafe {
        DeviceIoControl(
            h,
            FSCTL_SET_REPARSE_POINT,
            buf.as_ptr().cast(),
            buf.len() as u32,
            std::ptr::null_mut(),
            0,
            &mut got,
            std::ptr::null_mut(),
        )
    };
    let e = io::Error::last_os_error();
    // SAFETY: h came from CreateFileW above.
    unsafe { CloseHandle(h) };
    if ok == 0 {
        let _ = std::fs::remove_dir(link);
        return Err(e);
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn make_junction(_link: &Path, _target: &Path) -> io::Result<()> {
    Err(io::Error::other("junctions exist only on Windows"))
}

/// Removes the junction at `p`: the link only, never the files it points to.
pub fn remove_junction(p: &Path) -> io::Result<()> {
    if !is_link(p) {
        return Err(io::Error::other("not a junction"));
    }
    std::fs::remove_dir(p)
}

/// Whether the drive is a local fixed drive (internal, or a dock Windows treats as fixed).
#[cfg(windows)]
pub fn is_fixed(letter: char) -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetDriveTypeW(root: *const u16) -> u32;
    }
    let w: Vec<u16> = format!("{letter}:\\").encode_utf16().chain(Some(0)).collect();
    // SAFETY: w is NUL-terminated.
    unsafe { GetDriveTypeW(w.as_ptr()) == 3 }
}

#[cfg(not(windows))]
pub fn is_fixed(_letter: char) -> bool {
    false
}

/// Whether the drive is connected over USB. Opens the volume with no read or write access:
/// a metadata query only. None when Windows does not say.
#[cfg(windows)]
pub fn is_usb(letter: char) -> Option<bool> {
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
    const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
    const BUS_USB: u32 = 7;
    let name: Vec<u16> = format!(r"\\.\{letter}:").encode_utf16().chain(Some(0)).collect();
    // SAFETY: name is NUL-terminated; access 0 asks for no read or write rights.
    let h = unsafe { CreateFileW(name.as_ptr(), 0, 3, std::ptr::null_mut(), 3, 0, std::ptr::null_mut()) };
    if h == -1 {
        return None;
    }
    let query = [0u32; 3]; // StorageDeviceProperty, PropertyStandardQuery
    let mut out = [0u8; 1024];
    let mut got = 0u32;
    // SAFETY: query and out are valid for their stated sizes; h is closed below.
    let ok = unsafe {
        DeviceIoControl(
            h,
            IOCTL_STORAGE_QUERY_PROPERTY,
            query.as_ptr().cast(),
            12,
            out.as_mut_ptr().cast(),
            out.len() as u32,
            &mut got,
            std::ptr::null_mut(),
        )
    };
    // SAFETY: h came from CreateFileW above.
    unsafe { CloseHandle(h) };
    // STORAGE_DEVICE_DESCRIPTOR.BusType sits at byte 28.
    (ok != 0 && got >= 32).then(|| u32::from_le_bytes([out[28], out[29], out[30], out[31]]) == BUS_USB)
}

#[cfg(not(windows))]
pub fn is_usb(_letter: char) -> Option<bool> {
    None
}

/// Tells running programs (Explorer first) that the user's environment variables changed,
/// so programs started from now on see the new values.
#[cfg(windows)]
pub fn announce_environment() {
    use std::ffi::c_void;
    #[link(name = "user32")]
    extern "system" {
        fn SendMessageTimeoutW(
            hwnd: isize,
            msg: u32,
            wparam: usize,
            lparam: *const c_void,
            flags: u32,
            timeout: u32,
            result: *mut usize,
        ) -> isize;
    }
    const HWND_BROADCAST: isize = 0xffff;
    const WM_SETTINGCHANGE: u32 = 0x001A;
    const SMTO_ABORTIFHUNG: u32 = 2;
    let w: Vec<u16> = "Environment".encode_utf16().chain(Some(0)).collect();
    let mut r = 0usize;
    // SAFETY: w is NUL-terminated and outlives the call; r is a valid out-pointer.
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            w.as_ptr().cast(),
            SMTO_ABORTIFHUNG,
            3000,
            &mut r,
        )
    };
}

#[cfg(not(windows))]
pub fn announce_environment() {}
