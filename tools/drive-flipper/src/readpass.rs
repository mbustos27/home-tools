//! The full surface read: the plan (which byte ranges, in what order) and the running tally. Pure. The program does the reading in `sys::rawdisk`, which opens
//! the disk for reading only, so this pass cannot write even through a bug.
use serde::{Deserialize, Serialize};

/// Read in 8 MiB pieces; a piece that fails is read again in 64 KiB pieces so the bad spot is narrowed down without retrying for hours.
pub const CHUNK: u64 = 8 * 1024 * 1024;
pub const SUB_CHUNK: u64 = 64 * 1024;
/// An 8 MiB piece that takes longer than this is "slow": on a healthy drive it takes well under 0.2 s, even on a 5400 rpm laptop disk behind USB.
pub const SLOW_MS: u64 = 1500;
/// After this many unreadable 64 KiB pieces the pass stops: the drive has already failed, and more retries only wear it further.
pub const MAX_BAD: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Range {
    pub offset: u64,
    pub len: u64,
}

/// The pieces to read, start to end, the last one cut to fit. `total` is rounded down to the sector size first (a disk never has a partial sector).
pub fn plan(total: u64, sector: u64, chunk: u64) -> Vec<Range> {
    let sector = sector.max(1);
    let total = total / sector * sector;
    let chunk = (chunk / sector * sector).max(sector);
    let mut out = Vec::with_capacity((total / chunk + 1) as usize);
    let mut at = 0;
    while at < total {
        let len = chunk.min(total - at);
        out.push(Range { offset: at, len });
        at += len;
    }
    out
}

/// A failed piece, split into smaller pieces to retry one by one.
pub fn split(r: Range, sub: u64) -> Vec<Range> {
    plan(r.len, 1, sub).into_iter().map(|p| Range { offset: r.offset + p.offset, len: p.len }).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PassStatus {
    /// Every byte was read (some may have been unreadable: see `bad`).
    Complete,
    /// The user asked for only the first part of the disk.
    Partial,
    /// Stopped early: too many errors, or the drive went away.
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadResult {
    pub serial: String,
    pub status: PassStatus,
    pub stop_reason: Option<String>,
    pub bytes_total: u64,
    pub bytes_planned: u64,
    pub bytes_read: u64,
    /// Unreadable ranges (64 KiB pieces), in disk order.
    pub bad: Vec<Range>,
    pub slow_chunks: u64,
    pub avg_mb_s: u64,
    /// Slowest and fastest full-size piece, in MB/s.
    pub min_mb_s: u64,
    pub max_mb_s: u64,
    pub duration_secs: u64,
    pub started_utc: String,
    pub finished_utc: String,
}

/// How a pass ended, for `Tally::finish`.
pub struct End {
    pub serial: String,
    pub status: PassStatus,
    pub stop_reason: Option<String>,
    pub total: u64,
    pub planned: u64,
    pub wall_secs: u64,
    pub started: String,
    pub finished: String,
}

impl End {
    /// An ending with no stop reason and no times (tests fill in what they need).
    pub fn new(serial: &str, status: PassStatus, total: u64, planned: u64) -> Self {
        End { serial: serial.to_string(), status, stop_reason: None, total, planned, wall_secs: 0, started: String::new(), finished: String::new() }
    }
}

/// The running tally while the pass reads.
#[derive(Debug, Default)]
pub struct Tally {
    pub bytes_read: u64,
    pub bad: Vec<Range>,
    pub slow_chunks: u64,
    pub busy_ms: u64,
    bad_count: usize,
    min_mb_s: Option<u64>,
    max_mb_s: Option<u64>,
}

/// MB/s (decimal) as a whole number; 0 ms counts as 1 ms so a cached piece does not divide by zero.
pub fn mb_s(bytes: u64, ms: u64) -> u64 {
    bytes.saturating_mul(1000) / ms.max(1) / 1_000_000
}

impl Tally {
    pub fn ok(&mut self, len: u64, ms: u64, full_size: bool) {
        self.bytes_read += len;
        self.busy_ms += ms;
        if ms > SLOW_MS {
            self.slow_chunks += 1;
        }
        if full_size {
            let speed = mb_s(len, ms);
            self.min_mb_s = Some(self.min_mb_s.map_or(speed, |m| m.min(speed)));
            self.max_mb_s = Some(self.max_mb_s.map_or(speed, |m| m.max(speed)));
        }
    }
    /// A sub-piece that read fine after its piece failed: counts as read, not as speed.
    pub fn recovered(&mut self, len: u64, ms: u64) {
        self.bytes_read += len;
        self.busy_ms += ms;
    }
    pub fn bad(&mut self, r: Range) {
        self.bad_count += 1;
        // neighbouring bad pieces merge into one range so the list stays readable
        crate::wipe::push_range(&mut self.bad, r);
    }
    pub fn bad_pieces(&self) -> usize {
        self.bad_count
    }
    pub fn too_many_errors(&self) -> bool {
        self.bad_pieces() >= MAX_BAD
    }
    pub fn finish(self, end: End) -> ReadResult {
        let End { serial, status, stop_reason, total, planned, wall_secs, started, finished } = end;
        ReadResult {
            serial,
            status,
            stop_reason,
            bytes_total: total,
            bytes_planned: planned,
            avg_mb_s: mb_s(self.bytes_read, self.busy_ms),
            bytes_read: self.bytes_read,
            bad: self.bad,
            slow_chunks: self.slow_chunks,
            min_mb_s: self.min_mb_s.unwrap_or(0),
            max_mb_s: self.max_mb_s.unwrap_or(0),
            duration_secs: wall_secs,
            started_utc: started,
            finished_utc: finished,
        }
    }
}

impl ReadResult {
    pub fn unreadable_bytes(&self) -> u64 {
        self.bad.iter().map(|r| r.len).sum()
    }
    /// Clean means: every byte of the disk was read and none failed.
    pub fn clean_and_complete(&self) -> bool {
        self.status == PassStatus::Complete && self.bad.is_empty() && self.bytes_read == self.bytes_total
    }
}

/// A rough time for the preview: HDDs ~120 MB/s, SATA SSDs ~400 MB/s behind USB, NVMe ~1500 MB/s.
pub fn estimate_secs(bytes: u64, ssd: bool, nvme: bool) -> u64 {
    let speed = if nvme {
        1500
    } else if ssd {
        400
    } else {
        120
    };
    bytes / (speed * 1_000_000)
}

pub fn human_duration(secs: u64) -> String {
    let (h, m) = (secs / 3600, (secs % 3600) / 60);
    if h > 0 {
        format!("{h} h {m} min")
    } else if m > 0 {
        format!("{m} min")
    } else {
        format!("{secs} s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plan_covers_every_byte_once_and_cuts_the_last_piece() {
        let p = plan(20 * 1024 * 1024 + 4096, 512, CHUNK);
        assert_eq!(p.len(), 3);
        assert_eq!(p[2], Range { offset: 16 * 1024 * 1024, len: 4 * 1024 * 1024 + 4096 });
        assert_eq!(p.iter().map(|r| r.len).sum::<u64>(), 20 * 1024 * 1024 + 4096);
        for w in p.windows(2) {
            assert_eq!(w[0].offset + w[0].len, w[1].offset, "no gaps, no overlap");
        }
    }

    #[test]
    fn a_partial_trailing_sector_is_never_planned() {
        let p = plan(1000, 512, CHUNK);
        assert_eq!(p, vec![Range { offset: 0, len: 512 }]);
        assert!(plan(0, 512, CHUNK).is_empty());
        assert!(plan(100, 512, CHUNK).is_empty());
    }

    #[test]
    fn every_piece_is_sector_aligned_for_4k_disks() {
        for r in plan(3 * CHUNK + 8192, 4096, CHUNK) {
            assert_eq!((r.offset % 4096, r.len % 4096), (0, 0));
        }
    }

    #[test]
    fn a_failed_piece_splits_into_64k_parts_in_place() {
        let parts = split(Range { offset: CHUNK, len: CHUNK }, SUB_CHUNK);
        assert_eq!(parts.len(), 128);
        assert_eq!(parts[0].offset, CHUNK);
        assert_eq!(parts[127].offset + parts[127].len, 2 * CHUNK);
    }

    #[test]
    fn neighbouring_bad_parts_merge_and_are_counted() {
        let mut t = Tally::default();
        t.bad(Range { offset: 0, len: SUB_CHUNK });
        t.bad(Range { offset: SUB_CHUNK, len: SUB_CHUNK });
        t.bad(Range { offset: 10 * SUB_CHUNK, len: SUB_CHUNK });
        assert_eq!(t.bad.len(), 2);
        assert_eq!(t.bad_pieces(), 3);
        assert!(!t.too_many_errors());
        for i in 0..MAX_BAD as u64 {
            t.bad(Range { offset: (100 + 2 * i) * SUB_CHUNK, len: SUB_CHUNK });
        }
        assert!(t.too_many_errors());
    }

    #[test]
    fn speeds_and_slow_pieces_are_tallied() {
        let mut t = Tally::default();
        t.ok(CHUNK, 50, true); // ~167 MB/s
        t.ok(CHUNK, 2000, true); // slow, ~4 MB/s
        t.ok(4096, 0, false); // the short last piece does not count for speed
        let r = t.finish(End { started: "a".into(), finished: "b".into(), ..End::new("S", PassStatus::Complete, 2 * CHUNK + 4096, 2 * CHUNK + 4096) });
        assert_eq!((r.slow_chunks, r.min_mb_s, r.max_mb_s), (1, 4, 167));
        assert!(r.clean_and_complete());
    }

    #[test]
    fn a_pass_with_bad_ranges_or_missing_bytes_is_not_clean() {
        let mut t = Tally::default();
        t.ok(CHUNK, 50, true);
        t.bad(Range { offset: CHUNK, len: SUB_CHUNK });
        assert!(
            !t.finish(End { started: "a".into(), finished: "b".into(), ..End::new("S", PassStatus::Complete, CHUNK + SUB_CHUNK, CHUNK + SUB_CHUNK) })
                .clean_and_complete()
        );
        let mut t = Tally::default();
        t.ok(CHUNK, 50, true);
        assert!(!t.finish(End { started: "a".into(), finished: "b".into(), ..End::new("S", PassStatus::Partial, 10 * CHUNK, CHUNK) }).clean_and_complete());
    }

    #[test]
    fn durations_read_plainly() {
        assert_eq!(human_duration(45), "45 s");
        assert_eq!(human_duration(600), "10 min");
        assert_eq!(human_duration(3 * 3600 + 120), "3 h 2 min");
        assert_eq!(estimate_secs(1_200_000_000_000, false, false), 10_000);
    }
}
