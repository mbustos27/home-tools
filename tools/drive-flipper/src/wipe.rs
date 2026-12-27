//! The wipe: which method, the overwrite pattern, and the record. Pure. The rules that decide whether a wipe may run at all are in `safety`; the writing is in
//! `sys::rawdisk` and the program.
//!
//! Version 1 runs one method: a full overwrite with a pseudo-random pattern, then a second pass that reads every byte back and compares it (NIST SP 800-88
//! "Clear"). The pattern is derived from a seed and the byte's position, so the read-back proves the writes reached the disk: a drive that drops writes or
//! returns zeros fails the check. Firmware erase (ATA Secure Erase, NVMe Format/Sanitize) is detected and reported but not sent: it cannot be issued through
//! most USB bridges, and a firmware command that was never exercised on real hardware does not belong in a tool that writes to disks.
use serde::{Deserialize, Serialize};

use crate::readpass::Range;
use crate::smart::{DriveKind, SmartReport};

pub const METHOD_OVERWRITE: &str = "Verified overwrite: 1 pass of a pseudo-random pattern, every byte read back and compared (NIST SP 800-88 Clear)";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WipePlan {
    pub method: String,
    pub notes: Vec<String>,
}

pub fn plan(s: &SmartReport) -> WipePlan {
    let mut notes = Vec::new();
    match s.kind {
        DriveKind::Nvme => {
            notes.push(
                "SSD: an overwrite clears everything the computer can address; it cannot reach the drive's spare flash. A firmware erase reaches it.".into(),
            );
            match s.nvme_format_supported {
                Some(true) => notes.push("The drive offers NVMe Format (firmware erase). Drive Flipper 0.1 does not send it yet.".into()),
                Some(false) => notes.push("The drive does not offer NVMe Format.".into()),
                None => {}
            }
        }
        DriveKind::SataSsd => {
            notes.push(
                "SSD: an overwrite clears everything the computer can address; it cannot reach the drive's spare flash. A firmware erase reaches it.".into(),
            );
            match (s.ata_security_supported, s.ata_security_frozen) {
                (Some(true), Some(true)) => {
                    notes.push("ATA Secure Erase: offered but frozen (needs a power cycle on a direct SATA port). Not sent by Drive Flipper 0.1.".into())
                }
                (Some(true), _) => notes.push("ATA Secure Erase: offered. Not sent by Drive Flipper 0.1.".into()),
                (Some(false), _) => notes.push("ATA Secure Erase: not offered by the drive.".into()),
                _ => {}
            }
        }
        DriveKind::Hdd => notes.push("HDD: a full overwrite reaches every addressable sector; this is the standard clear for spinning disks.".into()),
        DriveKind::Unknown => {}
    }
    WipePlan { method: METHOD_OVERWRITE.into(), notes }
}

/// SplitMix64: a stateless mix, so any 8-byte word of the pattern can be made (and checked) from its position alone.
fn mix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn word(seed: u64, byte_offset: u64) -> [u8; 8] {
    mix(seed ^ (byte_offset / 8)).to_le_bytes()
}

/// Fill `buf` with the pattern for the bytes starting at `offset` (a multiple of 8: every disk offset is sector aligned).
pub fn fill(seed: u64, offset: u64, buf: &mut [u8]) {
    debug_assert_eq!(offset % 8, 0);
    for (i, chunk) in buf.chunks_mut(8).enumerate() {
        let w = word(seed, offset + (i as u64) * 8);
        chunk.copy_from_slice(&w[..chunk.len()]);
    }
}

/// The offset of the first byte that does not match the pattern, or None.
pub fn first_mismatch(seed: u64, offset: u64, buf: &[u8]) -> Option<u64> {
    for (i, chunk) in buf.chunks(8).enumerate() {
        let at = offset + (i as u64) * 8;
        let w = word(seed, at);
        if chunk != &w[..chunk.len()] {
            let j = chunk.iter().zip(w.iter()).position(|(a, b)| a != b).unwrap_or(0) as u64;
            return Some(at + j);
        }
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WipeStatus {
    Complete,
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WipeRecord {
    pub serial: String,
    pub model: String,
    pub method: String,
    pub notes: Vec<String>,
    pub seed: u64,
    pub status: WipeStatus,
    pub stop_reason: Option<String>,
    pub bytes_total: u64,
    pub bytes_written: u64,
    pub bytes_verified: u64,
    pub write_errors: Vec<Range>,
    /// Ranges that read back different from what was written, or could not be read back.
    pub mismatches: Vec<Range>,
    pub started_utc: String,
    pub finished_utc: String,
    pub duration_secs: u64,
}

impl WipeRecord {
    /// Verified means: every byte was written and read back equal. Anything less is not a wipe a buyer can rely on.
    pub fn verified(&self) -> bool {
        self.status == WipeStatus::Complete
            && self.write_errors.is_empty()
            && self.mismatches.is_empty()
            && self.bytes_written == self.bytes_total
            && self.bytes_verified == self.bytes_total
            && self.bytes_total > 0
    }
    /// The drive itself misbehaved (could not take or give back data): a defect, unlike a wipe that was stopped.
    pub fn found_defects(&self) -> bool {
        !self.write_errors.is_empty() || !self.mismatches.is_empty()
    }
}

/// Add a range to a list, merging with the previous one when they touch.
pub fn push_range(list: &mut Vec<Range>, r: Range) {
    if let Some(last) = list.last_mut()
        && last.offset + last.len == r.offset
    {
        last.len += r.len;
        return;
    }
    list.push(r);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pattern_is_the_same_whichever_way_the_disk_is_cut() {
        let mut whole = vec![0u8; 4096];
        fill(42, 8192, &mut whole);
        let mut a = vec![0u8; 512];
        let mut b = vec![0u8; 3584];
        fill(42, 8192, &mut a);
        fill(42, 8192 + 512, &mut b);
        assert_eq!(&whole[..512], &a[..]);
        assert_eq!(&whole[512..], &b[..]);
        assert_eq!(first_mismatch(42, 8192, &whole), None);
    }

    #[test]
    fn a_different_seed_or_place_gives_different_bytes() {
        let (mut a, mut b, mut c) = (vec![0u8; 512], vec![0u8; 512], vec![0u8; 512]);
        fill(1, 0, &mut a);
        fill(2, 0, &mut b);
        fill(1, 512, &mut c);
        assert_ne!(a, b);
        assert_ne!(a, c);
        assert!(a.iter().any(|x| *x != 0), "never all zeros");
    }

    #[test]
    fn a_dropped_write_or_a_flipped_bit_is_found_at_its_exact_byte() {
        let mut buf = vec![0u8; 4096];
        fill(7, 4096, &mut buf);
        buf[1001] ^= 0x10;
        assert_eq!(first_mismatch(7, 4096, &buf), Some(4096 + 1001));
        assert_eq!(first_mismatch(7, 0, &[0u8; 512]), Some(0), "a drive that returns zeros fails");
    }

    #[test]
    fn verified_needs_every_byte_written_and_read_back_equal() {
        let ok = WipeRecord {
            serial: "S".into(),
            model: "M".into(),
            method: METHOD_OVERWRITE.into(),
            notes: vec![],
            seed: 1,
            status: WipeStatus::Complete,
            stop_reason: None,
            bytes_total: 100,
            bytes_written: 100,
            bytes_verified: 100,
            write_errors: vec![],
            mismatches: vec![],
            started_utc: "a".into(),
            finished_utc: "b".into(),
            duration_secs: 1,
        };
        assert!(ok.verified() && !ok.found_defects());
        let mut short = ok.clone();
        short.bytes_verified = 99;
        assert!(!short.verified());
        let mut stopped = ok.clone();
        stopped.status = WipeStatus::Stopped;
        assert!(!stopped.verified() && !stopped.found_defects());
        let mut bad = ok.clone();
        bad.mismatches.push(Range { offset: 0, len: 512 });
        assert!(!bad.verified() && bad.found_defects());
        let mut empty = ok;
        empty.bytes_total = 0;
        empty.bytes_written = 0;
        empty.bytes_verified = 0;
        assert!(!empty.verified(), "a zero-byte wipe proves nothing");
    }

    #[test]
    fn the_plan_always_says_what_an_overwrite_cannot_do_on_an_ssd() {
        let mut s =
            crate::smart::parse(&std::fs::read_to_string(format!("{}/tests/fixtures/sata-ssd-healthy.json", env!("CARGO_MANIFEST_DIR"))).unwrap()).unwrap();
        s.ata_security_supported = Some(true);
        s.ata_security_frozen = Some(true);
        let p = plan(&s);
        assert_eq!(p.method, METHOD_OVERWRITE);
        assert!(p.notes.iter().any(|n| n.contains("spare flash")));
        assert!(p.notes.iter().any(|n| n.contains("frozen")));
        s.kind = DriveKind::Hdd;
        assert!(plan(&s).notes.iter().all(|n| !n.contains("spare flash")));
    }

    #[test]
    fn touching_ranges_merge() {
        let mut v = Vec::new();
        push_range(&mut v, Range { offset: 0, len: 512 });
        push_range(&mut v, Range { offset: 512, len: 512 });
        push_range(&mut v, Range { offset: 4096, len: 512 });
        assert_eq!(v, vec![Range { offset: 0, len: 1024 }, Range { offset: 4096, len: 512 }]);
    }
}
