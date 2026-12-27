//! The loops that move bytes: the surface read, the overwrite, and the read-back. They work on any `Dev`, so the tests run them against a fake disk with bad
//! spots, dropped writes and an unplug halfway; the program runs them against `sys::rawdisk`.
use std::io;
use std::time::Instant;

use crate::readpass::{self, End, MAX_BAD, PassStatus, Range, ReadResult, Tally};
use crate::sys::drive_gone;
use crate::wipe::{fill, first_mismatch, push_range};

pub trait Dev {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()>;
    fn write_at(&self, offset: u64, buf: &[u8]) -> io::Result<()>;
    fn flush(&self) -> io::Result<()>;
}

#[cfg(windows)]
impl Dev for crate::sys::rawdisk::Disk {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        crate::sys::rawdisk::Disk::read_at(self, offset, buf)
    }
    fn write_at(&self, offset: u64, buf: &[u8]) -> io::Result<()> {
        crate::sys::rawdisk::Disk::write_at(self, offset, buf)
    }
    fn flush(&self) -> io::Result<()> {
        crate::sys::rawdisk::Disk::flush(self)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Sizes {
    pub chunk: u64,
    pub sub: u64,
    pub sector: u64,
}

impl Sizes {
    pub fn real(sector: u64) -> Self {
        Sizes { chunk: readpass::CHUNK, sub: readpass::SUB_CHUNK, sector }
    }
}

fn gone_hint(e: &io::Error) -> bool {
    drive_gone(e.raw_os_error()) || e.kind() == io::ErrorKind::UnexpectedEof
}

/// An error that looks like an unplug is believed only if the drive also cannot give back sector 0; if it can, the error was a bad spot (some bridges
/// report an unreadable sector as "not ready" or "hardware error"). `buf` is scratch here.
fn gone(dev: &dyn Dev, e: &io::Error, buf: &mut [u8], sector: u64) -> bool {
    gone_hint(e) && dev.read_at(0, &mut buf[..sector as usize]).is_err()
}

/// Read `limit` bytes (or the whole disk) from the start. `buf` must hold one chunk. `progress(done, planned)` is called after every chunk.
/// What to read: the drive's serial (for the record), its size, an optional limit, and the piece sizes.
pub struct ReadJob<'a> {
    pub serial: &'a str,
    pub total: u64,
    pub limit: Option<u64>,
    pub z: Sizes,
}

pub fn read_pass(dev: &dyn Dev, job: ReadJob, buf: &mut [u8], progress: &mut dyn FnMut(u64, u64), now_utc: &dyn Fn() -> String) -> ReadResult {
    let ReadJob { serial, total, limit, z } = job;
    let started = now_utc();
    let wall = Instant::now();
    let planned_total = limit.map_or(total, |l| l.min(total));
    let plan = readpass::plan(planned_total, z.sector, z.chunk);
    let planned: u64 = plan.iter().map(|r| r.len).sum();
    let mut t = Tally::default();
    let mut stop: Option<String> = None;
    let mut done = 0;
    'outer: for r in plan {
        let piece = &mut buf[..r.len as usize];
        let t0 = Instant::now();
        match dev.read_at(r.offset, piece) {
            Ok(()) => t.ok(r.len, t0.elapsed().as_millis() as u64, r.len == z.chunk),
            Err(e) if gone(dev, &e, buf, z.sector) => {
                stop = Some(format!("the drive stopped answering at byte {}: {e}", r.offset));
                break;
            }
            Err(_) => {
                for s in readpass::split(r, z.sub) {
                    let t1 = Instant::now();
                    match dev.read_at(s.offset, &mut buf[..s.len as usize]) {
                        Ok(()) => t.recovered(s.len, t1.elapsed().as_millis() as u64),
                        Err(e) if gone(dev, &e, buf, z.sector) => {
                            stop = Some(format!("the drive stopped answering at byte {}: {e}", s.offset));
                            break 'outer;
                        }
                        Err(_) => {
                            t.bad(s);
                            if t.too_many_errors() {
                                stop = Some(format!("more than {MAX_BAD} unreadable spots: the drive is failing"));
                                break 'outer;
                            }
                        }
                    }
                }
            }
        }
        done += r.len;
        progress(done, planned);
    }
    let status = if stop.is_some() {
        PassStatus::Stopped
    } else if planned < total / z.sector * z.sector {
        PassStatus::Partial
    } else {
        PassStatus::Complete
    };
    // the disk's size rounded down to whole sectors is what "every byte" means
    t.finish(End {
        serial: serial.to_string(),
        status,
        stop_reason: stop,
        total: total / z.sector * z.sector,
        planned,
        wall_secs: wall.elapsed().as_secs(),
        started,
        finished: now_utc(),
    })
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct PassOutcome {
    pub bytes_ok: u64,
    pub bad: Vec<Range>,
    pub stop: Option<String>,
}

fn bad_pieces(bad: &[Range], sub: u64) -> usize {
    bad.iter().map(|r| r.len.div_ceil(sub) as usize).sum()
}

/// Write the pattern over the whole disk, then flush. A piece that fails is retried in sub-pieces so one bad spot does not stop the wipe.
pub fn overwrite(dev: &dyn Dev, total: u64, seed: u64, z: Sizes, buf: &mut [u8], progress: &mut dyn FnMut(u64, u64)) -> PassOutcome {
    let plan = readpass::plan(total, z.sector, z.chunk);
    let planned: u64 = plan.iter().map(|r| r.len).sum();
    let mut out = PassOutcome::default();
    let mut done = 0;
    'outer: for r in plan {
        let piece = &mut buf[..r.len as usize];
        fill(seed, r.offset, piece);
        match dev.write_at(r.offset, piece) {
            Ok(()) => out.bytes_ok += r.len,
            Err(e) if gone(dev, &e, buf, z.sector) => {
                out.stop = Some(format!("the drive stopped answering at byte {}: {e}", r.offset));
                break;
            }
            Err(_) => {
                for s in readpass::split(r, z.sub) {
                    let part = &mut buf[..s.len as usize];
                    fill(seed, s.offset, part);
                    match dev.write_at(s.offset, part) {
                        Ok(()) => out.bytes_ok += s.len,
                        Err(e) if gone(dev, &e, buf, z.sector) => {
                            out.stop = Some(format!("the drive stopped answering at byte {}: {e}", s.offset));
                            break 'outer;
                        }
                        Err(_) => {
                            push_range(&mut out.bad, s);
                            if bad_pieces(&out.bad, z.sub) >= MAX_BAD {
                                out.stop = Some(format!("more than {MAX_BAD} spots could not be written: the drive is failing"));
                                break 'outer;
                            }
                        }
                    }
                }
            }
        }
        done += r.len;
        progress(done, planned);
    }
    if out.stop.is_none()
        && let Err(e) = dev.flush()
    {
        out.stop = Some(format!("the drive did not confirm the writes (flush failed): {e}"));
    }
    out
}

/// Read every byte back and compare it with the pattern. Unreadable or different pieces are listed (at sub-piece size).
pub fn verify(dev: &dyn Dev, total: u64, seed: u64, z: Sizes, buf: &mut [u8], progress: &mut dyn FnMut(u64, u64)) -> PassOutcome {
    let plan = readpass::plan(total, z.sector, z.chunk);
    let planned: u64 = plan.iter().map(|r| r.len).sum();
    let mut out = PassOutcome::default();
    let mut done = 0;
    'outer: for r in plan {
        let whole_ok = match dev.read_at(r.offset, &mut buf[..r.len as usize]) {
            Ok(()) => first_mismatch(seed, r.offset, &buf[..r.len as usize]).is_none(),
            Err(e) if gone(dev, &e, buf, z.sector) => {
                out.stop = Some(format!("the drive stopped answering at byte {}: {e}", r.offset));
                break;
            }
            Err(_) => false,
        };
        if whole_ok {
            out.bytes_ok += r.len;
        } else {
            for s in readpass::split(r, z.sub) {
                let part = &mut buf[..s.len as usize];
                match dev.read_at(s.offset, part) {
                    Ok(()) if first_mismatch(seed, s.offset, part).is_none() => out.bytes_ok += s.len,
                    Err(e) if gone(dev, &e, buf, z.sector) => {
                        out.stop = Some(format!("the drive stopped answering at byte {}: {e}", s.offset));
                        break 'outer;
                    }
                    _ => {
                        push_range(&mut out.bad, s);
                        if bad_pieces(&out.bad, z.sub) >= MAX_BAD {
                            out.stop = Some(format!("more than {MAX_BAD} spots read back wrong: the drive is failing"));
                            break 'outer;
                        }
                    }
                }
            }
        }
        done += r.len;
        progress(done, planned);
    }
    out
}

#[cfg(test)]
pub mod fake {
    use super::*;
    use std::cell::{Cell, RefCell};

    /// An in-memory disk that can refuse reads or writes in given ranges, silently drop writes, or vanish after a number of bytes.
    pub struct FakeDisk {
        pub data: RefCell<Vec<u8>>,
        pub bad_read: Vec<Range>,
        pub bad_write: Vec<Range>,
        pub drop_writes: Vec<Range>,
        pub gone_after: Option<u64>,
        /// The error a bad spot returns (23 = CRC; some bridges say 21 "not ready" or 483 "hardware error").
        pub bad_code: i32,
        pub touched: Cell<u64>,
        pub writes: Cell<u64>,
    }

    impl FakeDisk {
        pub fn new(len: usize) -> Self {
            FakeDisk {
                data: RefCell::new(vec![0xAB; len]),
                bad_read: vec![],
                bad_write: vec![],
                drop_writes: vec![],
                gone_after: None,
                bad_code: 23,
                touched: Cell::new(0),
                writes: Cell::new(0),
            }
        }
        fn hits(list: &[Range], off: u64, len: u64) -> bool {
            list.iter().any(|r| off < r.offset + r.len && r.offset < off + len)
        }
        fn step(&self, len: u64) -> io::Result<()> {
            self.touched.set(self.touched.get() + len);
            match self.gone_after {
                Some(g) if self.touched.get() > g => Err(io::Error::from_raw_os_error(1167)),
                _ => Ok(()),
            }
        }
    }

    impl Dev for FakeDisk {
        fn read_at(&self, off: u64, buf: &mut [u8]) -> io::Result<()> {
            self.step(buf.len() as u64)?;
            if Self::hits(&self.bad_read, off, buf.len() as u64) {
                return Err(io::Error::from_raw_os_error(self.bad_code));
            }
            let d = self.data.borrow();
            buf.copy_from_slice(&d[off as usize..off as usize + buf.len()]);
            Ok(())
        }
        fn write_at(&self, off: u64, buf: &[u8]) -> io::Result<()> {
            self.step(buf.len() as u64)?;
            self.writes.set(self.writes.get() + 1);
            if Self::hits(&self.bad_write, off, buf.len() as u64) {
                return Err(io::Error::from_raw_os_error(1117));
            }
            if Self::hits(&self.drop_writes, off, buf.len() as u64) {
                return Ok(()); // claims success, keeps the old bytes
            }
            self.data.borrow_mut()[off as usize..off as usize + buf.len()].copy_from_slice(buf);
            Ok(())
        }
        fn flush(&self) -> io::Result<()> {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::FakeDisk;
    use super::*;

    const Z: Sizes = Sizes { chunk: 64 * 1024, sub: 4096, sector: 512 };
    const LEN: usize = 1024 * 1024 + 512 * 3; // not a whole number of chunks

    fn now() -> String {
        "2026-11-06T00:00:00Z".into()
    }

    #[test]
    fn a_clean_disk_reads_every_byte_and_never_writes() {
        let d = FakeDisk::new(LEN);
        let mut buf = vec![0u8; Z.chunk as usize];
        let mut calls = 0;
        let r = read_pass(&d, ReadJob { serial: "S", total: LEN as u64, limit: None, z: Z }, &mut buf, &mut |_, _| calls += 1, &now);
        assert!(r.clean_and_complete(), "{r:?}");
        assert_eq!(r.bytes_read, LEN as u64);
        assert_eq!(d.writes.get(), 0, "the read pass never writes");
        assert_eq!(calls, 17);
    }

    #[test]
    fn bad_spots_are_narrowed_to_sub_pieces_and_the_rest_is_still_read() {
        let mut d = FakeDisk::new(LEN);
        d.bad_read = vec![Range { offset: 200_000, len: 10 }, Range { offset: 204_800, len: 1 }];
        let mut buf = vec![0u8; Z.chunk as usize];
        let r = read_pass(&d, ReadJob { serial: "S", total: LEN as u64, limit: None, z: Z }, &mut buf, &mut |_, _| {}, &now);
        assert_eq!(r.status, PassStatus::Complete);
        assert_eq!(r.bad, vec![Range { offset: 196_608, len: 4096 }, Range { offset: 204_800, len: 4096 }], "each bad spot narrowed to its own 4 KiB piece");
        assert_eq!(r.bytes_read + r.unreadable_bytes(), LEN as u64);
        assert!(!r.clean_and_complete());
    }

    #[test]
    fn a_bad_spot_reported_like_an_unplug_is_still_a_bad_spot() {
        for code in [21, 31, 483] {
            let mut d = FakeDisk::new(LEN);
            d.bad_read = vec![Range { offset: 300_000, len: 1 }];
            d.bad_code = code;
            let mut buf = vec![0u8; Z.chunk as usize];
            let r = read_pass(&d, ReadJob { serial: "S", total: LEN as u64, limit: None, z: Z }, &mut buf, &mut |_, _| {}, &now);
            assert_eq!(r.status, PassStatus::Complete, "code {code}: the drive still answers, so this is not an unplug");
            assert_eq!(r.bad.len(), 1, "code {code}");
            overwrite(&d, LEN as u64, 1, Z, &mut buf, &mut |_, _| {});
            let v = verify(&d, LEN as u64, 1, Z, &mut buf, &mut |_, _| {});
            assert!(v.stop.is_none() && v.bad.len() == 1, "code {code}: {v:?}");
        }
    }

    #[test]
    fn an_unplugged_drive_stops_the_pass_with_a_reason() {
        let mut d = FakeDisk::new(LEN);
        d.gone_after = Some(300_000);
        let mut buf = vec![0u8; Z.chunk as usize];
        let r = read_pass(&d, ReadJob { serial: "S", total: LEN as u64, limit: None, z: Z }, &mut buf, &mut |_, _| {}, &now);
        assert_eq!(r.status, PassStatus::Stopped);
        assert!(r.stop_reason.unwrap().contains("stopped answering"));
        assert!(r.bad.is_empty(), "an unplug is not a bad sector");
    }

    #[test]
    fn a_failing_drive_stops_after_too_many_bad_spots() {
        let mut d = FakeDisk::new(LEN);
        d.bad_read = vec![Range { offset: 0, len: LEN as u64 }];
        let mut buf = vec![0u8; Z.chunk as usize];
        let r = read_pass(&d, ReadJob { serial: "S", total: LEN as u64, limit: None, z: Z }, &mut buf, &mut |_, _| {}, &now);
        assert_eq!(r.status, PassStatus::Stopped);
        assert!(r.stop_reason.unwrap().contains("failing"));
    }

    #[test]
    fn a_limited_pass_is_partial() {
        let d = FakeDisk::new(LEN);
        let mut buf = vec![0u8; Z.chunk as usize];
        let r = read_pass(&d, ReadJob { serial: "S", total: LEN as u64, limit: Some(100_000), z: Z }, &mut buf, &mut |_, _| {}, &now);
        assert_eq!((r.status, r.bytes_read), (PassStatus::Partial, 99_840), "rounded down to whole sectors");
    }

    #[test]
    fn a_wipe_overwrites_every_byte_and_reads_it_all_back() {
        let d = FakeDisk::new(LEN);
        let mut buf = vec![0u8; Z.chunk as usize];
        let w = overwrite(&d, LEN as u64, 77, Z, &mut buf, &mut |_, _| {});
        assert_eq!((w.bytes_ok, w.bad.len(), w.stop.clone()), (LEN as u64, 0, None));
        assert_eq!(first_mismatch(77, 0, &d.data.borrow()), None);
        let v = verify(&d, LEN as u64, 77, Z, &mut buf, &mut |_, _| {});
        assert_eq!(v, PassOutcome { bytes_ok: LEN as u64, bad: vec![], stop: None });
    }

    #[test]
    fn a_drive_that_drops_writes_is_caught_by_the_read_back() {
        let mut d = FakeDisk::new(LEN);
        d.drop_writes = vec![Range { offset: 500_000, len: 1 }];
        let mut buf = vec![0u8; Z.chunk as usize];
        let w = overwrite(&d, LEN as u64, 5, Z, &mut buf, &mut |_, _| {});
        assert!(w.bad.is_empty(), "the drive claimed every write worked");
        let v = verify(&d, LEN as u64, 5, Z, &mut buf, &mut |_, _| {});
        assert!(!v.bad.is_empty(), "the read-back must find the dropped write");
        assert!(v.bad.iter().any(|r| r.offset <= 500_000 && 500_000 < r.offset + r.len));
        assert!(v.bytes_ok < LEN as u64);
    }

    #[test]
    fn write_errors_are_recorded_and_the_wipe_goes_on() {
        let mut d = FakeDisk::new(LEN);
        d.bad_write = vec![Range { offset: 70_000, len: 1 }];
        let mut buf = vec![0u8; Z.chunk as usize];
        let w = overwrite(&d, LEN as u64, 5, Z, &mut buf, &mut |_, _| {});
        assert_eq!(w.bad, vec![Range { offset: 69_632, len: 4096 }]);
        assert_eq!(w.bytes_ok, LEN as u64 - 4096);
        assert!(w.stop.is_none());
    }

    #[test]
    fn an_unplug_during_the_wipe_stops_it() {
        let mut d = FakeDisk::new(LEN);
        d.gone_after = Some(200_000);
        let mut buf = vec![0u8; Z.chunk as usize];
        let w = overwrite(&d, LEN as u64, 5, Z, &mut buf, &mut |_, _| {});
        assert!(w.stop.is_some() && w.bytes_ok < LEN as u64);
    }
}
