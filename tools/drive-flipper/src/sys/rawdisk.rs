//! Raw access to `\\.\PhysicalDriveN`. Two ways in: `open_read` asks Windows for read access only, so the surface read cannot write even through a bug;
//! `open_write` is used by the wipe alone, after every rule in `safety` passed and the serial was typed back. Both bypass the cache (`NO_BUFFERING`), so
//! buffers are sector-aligned and every offset and length is a whole number of sectors.
use std::alloc::{Layout, alloc_zeroed, dealloc};
use std::fs::{File, OpenOptions};
use std::io;
use std::ops::{Deref, DerefMut};
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::ptr::NonNull;

use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_NO_BUFFERING, FILE_FLAG_WRITE_THROUGH, FILE_SHARE_READ, FILE_SHARE_WRITE};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::{
    DISK_GEOMETRY_EX, FSCTL_DISMOUNT_VOLUME, FSCTL_LOCK_VOLUME, GET_LENGTH_INFORMATION, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, IOCTL_DISK_GET_LENGTH_INFO,
};

pub const ALIGN: usize = 4096;

/// A zeroed buffer aligned to 4096 bytes (enough for 512 and 4K sectors).
pub struct AlignedBuf {
    ptr: NonNull<u8>,
    len: usize,
    layout: Layout,
}

// the buffer is plain owned memory
unsafe impl Send for AlignedBuf {}

impl AlignedBuf {
    pub fn new(len: usize) -> Self {
        let layout = Layout::from_size_align(len.max(ALIGN), ALIGN).expect("a valid layout");
        // SAFETY: the layout has a non-zero size
        let raw = unsafe { alloc_zeroed(layout) };
        let ptr = NonNull::new(raw).unwrap_or_else(|| std::alloc::handle_alloc_error(layout));
        AlignedBuf { ptr, len, layout }
    }
}

impl Deref for AlignedBuf {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        // SAFETY: ptr points to at least len initialized (zeroed) bytes owned by self
        unsafe { std::slice::from_raw_parts(self.ptr.as_ptr(), self.len) }
    }
}

impl DerefMut for AlignedBuf {
    fn deref_mut(&mut self) -> &mut [u8] {
        // SAFETY: as above, and &mut self gives unique access
        unsafe { std::slice::from_raw_parts_mut(self.ptr.as_ptr(), self.len) }
    }
}

impl Drop for AlignedBuf {
    fn drop(&mut self) {
        // SAFETY: allocated with this layout in new()
        unsafe { dealloc(self.ptr.as_ptr(), self.layout) }
    }
}

pub struct Disk {
    file: File,
    pub number: u32,
    pub len: u64,
    pub sector: u64,
}

fn ioctl_out<T>(file: &File, code: u32) -> io::Result<T> {
    let mut out = std::mem::MaybeUninit::<T>::zeroed();
    let mut got = 0u32;
    // SAFETY: the handle is open; the output buffer is exactly size_of::<T>() bytes
    let ok = unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            code,
            std::ptr::null(),
            0,
            out.as_mut_ptr().cast(),
            std::mem::size_of::<T>() as u32,
            &mut got,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call succeeded and filled the struct (zeroed beforehand, so any short write leaves zeros)
    Ok(unsafe { out.assume_init() })
}

fn ioctl_none(file: &File, code: u32) -> io::Result<()> {
    let mut got = 0u32;
    // SAFETY: no buffers
    let ok = unsafe { DeviceIoControl(file.as_raw_handle(), code, std::ptr::null(), 0, std::ptr::null_mut(), 0, &mut got, std::ptr::null_mut()) };
    if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

fn path(number: u32) -> String {
    format!(r"\\.\PhysicalDrive{number}")
}

fn open(number: u32, access: u32, flags: u32) -> io::Result<Disk> {
    let file = OpenOptions::new()
        .read(true)
        .write(access & GENERIC_WRITE != 0)
        .access_mode(access)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(flags)
        .open(path(number))?;
    let len: GET_LENGTH_INFORMATION = ioctl_out(&file, IOCTL_DISK_GET_LENGTH_INFO)?;
    let geo: DISK_GEOMETRY_EX = ioctl_out(&file, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX)?;
    let sector = u64::from(geo.Geometry.BytesPerSector);
    if sector == 0 || !(ALIGN as u64).is_multiple_of(sector) {
        return Err(io::Error::other(format!("unexpected sector size {sector}")));
    }
    Ok(Disk { file, number, len: len.Length as u64, sector })
}

/// Read access only. Windows refuses any write through this handle.
pub fn open_read(number: u32) -> io::Result<Disk> {
    open(number, GENERIC_READ, FILE_FLAG_NO_BUFFERING)
}

/// Read and write, uncached and write-through. Only the wipe calls this, after `safety::refusals` came back empty and the serial was typed back.
pub fn open_write(number: u32) -> io::Result<Disk> {
    open(number, GENERIC_READ | GENERIC_WRITE, FILE_FLAG_NO_BUFFERING | FILE_FLAG_WRITE_THROUGH)
}

impl Disk {
    pub fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        let mut done = 0;
        while done < buf.len() {
            let n = self.file.seek_read(&mut buf[done..], offset + done as u64)?;
            if n == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the disk ended early"));
            }
            done += n;
        }
        Ok(())
    }
    pub fn write_at(&self, offset: u64, buf: &[u8]) -> io::Result<()> {
        let mut done = 0;
        while done < buf.len() {
            let n = self.file.seek_write(&buf[done..], offset + done as u64)?;
            if n == 0 {
                return Err(io::Error::new(io::ErrorKind::WriteZero, "the disk took no bytes"));
            }
            done += n;
        }
        Ok(())
    }
    pub fn flush(&self) -> io::Result<()> {
        self.file.sync_all()
    }
}

/// Volumes locked and dismounted for the wipe; they stay locked until this is dropped.
pub struct VolumeLocks {
    _held: Vec<File>,
}

/// Lock and dismount every volume on the disk (by its `\\?\Volume{...}\` path). Any volume that cannot be locked (a program has files open on it) stops the wipe.
pub fn lock_volumes(access_paths: &[String]) -> io::Result<VolumeLocks> {
    let mut held = Vec::new();
    for p in access_paths.iter().filter(|p| p.starts_with(r"\\?\Volume{")) {
        let target = p.trim_end_matches('\\');
        let f = OpenOptions::new()
            .read(true)
            .write(true)
            .access_mode(GENERIC_READ | GENERIC_WRITE)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(target)
            .map_err(|e| io::Error::new(e.kind(), format!("could not open volume {target}: {e}")))?;
        ioctl_none(&f, FSCTL_LOCK_VOLUME).map_err(|e| io::Error::new(e.kind(), format!("could not lock volume {target} (close any program using it): {e}")))?;
        ioctl_none(&f, FSCTL_DISMOUNT_VOLUME).map_err(|e| io::Error::new(e.kind(), format!("could not dismount volume {target}: {e}")))?;
        held.push(f);
    }
    Ok(VolumeLocks { _held: held })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffers_are_aligned_zeroed_and_sized() {
        let mut b = AlignedBuf::new(8 * 1024 * 1024);
        assert_eq!(b.as_ptr() as usize % ALIGN, 0);
        assert_eq!(b.len(), 8 * 1024 * 1024);
        assert!(b.iter().all(|x| *x == 0));
        b[5] = 7;
        assert_eq!(b[5], 7);
        let small = AlignedBuf::new(512);
        assert_eq!((small.len(), small.as_ptr() as usize % ALIGN), (512, 0));
    }

    #[test]
    fn a_disk_that_does_not_exist_is_an_error() {
        assert!(open_read(250).is_err());
    }
}
