//! The grade on the card: A, B, C or Fail, from the SMART report and the read pass. Pure. The rules below are printed on every certificate word for word,
//! so a buyer can check the letter against the numbers next to it.
use serde::{Deserialize, Serialize};

use crate::readpass::{PassStatus, ReadResult};
use crate::smart::{DriveKind, SmartReport, TestOutcome};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Grade {
    A,
    B,
    C,
    Fail,
}

impl Grade {
    pub fn label(self) -> &'static str {
        match self {
            Grade::A => "A",
            Grade::B => "B",
            Grade::C => "C",
            Grade::Fail => "Fail",
        }
    }
    pub fn meaning(self) -> &'static str {
        match self {
            Grade::A => "Like new in use: no defects found, low wear, full surface read clean.",
            Grade::B => "Good: healthy, with normal signs of use.",
            Grade::C => "Works, with clear wear or a few remapped sectors. Fine for light or backup use.",
            Grade::Fail => "Not certified: a defect was found. Do not sell as working.",
        }
    }
}

pub const RULES: &[&str] = &[
    "Fail if any: SMART health check failed or could not be read; any pending or uncorrectable sector; NVMe media errors, a critical warning, or spare below its threshold; the newest finished self-test failed; the surface read found unreadable data; 90% or more of rated life used.",
    "C if any: 11 or more reallocated sectors; 70-89% of rated life used; over 50,000 power-on hours; more than 10 slow spots in the surface read; the surface read stopped early.",
    "B if any: 1-10 reallocated sectors; 30-69% of rated life used; 25,000-50,000 power-on hours; 1-10 slow spots; power-on hours or every defect counter not reported; no complete surface read (A needs one).",
    "A: none of the above.",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verdict {
    pub grade: Grade,
    /// Every rule that lowered the grade, in plain words; empty for an A.
    pub reasons: Vec<String>,
}

struct Acc {
    grade: Grade,
    reasons: Vec<String>,
}

impl Acc {
    fn at_most(&mut self, g: Grade, why: String) {
        self.grade = self.grade.max(g);
        self.reasons.push(format!("{}: {why}", g.label()));
    }
}

pub fn grade(s: &SmartReport, read: Option<&ReadResult>) -> Verdict {
    let mut a = Acc { grade: Grade::A, reasons: Vec::new() };

    match s.smart_passed {
        Some(true) => {}
        Some(false) => a.at_most(Grade::Fail, "the drive's own SMART health check says FAILED".into()),
        None => a.at_most(Grade::Fail, "the SMART health check could not be read".into()),
    }
    if let Some(p) = s.pending.filter(|p| *p > 0) {
        a.at_most(Grade::Fail, format!("{p} pending sector(s) (unstable, waiting to be remapped)"));
    }
    if let Some(u) = s.uncorrectable.filter(|u| *u > 0) {
        a.at_most(Grade::Fail, format!("{u} uncorrectable error(s)"));
    }
    if let Some(m) = s.media_errors.filter(|m| *m > 0) {
        a.at_most(Grade::Fail, format!("{m} NVMe media error(s)"));
    }
    if let Some(w) = s.critical_warning.filter(|w| *w != 0) {
        a.at_most(Grade::Fail, format!("NVMe critical warning is set (0x{w:02x})"));
    }
    if let (Some(spare), Some(thr)) = (s.available_spare_pct, s.available_spare_threshold_pct)
        && spare < thr
    {
        a.at_most(Grade::Fail, format!("spare blocks at {spare}%, below the drive's threshold of {thr}%"));
    }
    if let Some(t) = s.last_finished_test().filter(|t| t.outcome == TestOutcome::Failed) {
        a.at_most(Grade::Fail, format!("the newest self-test ({}) failed: {}", t.kind, t.status));
    }

    if s.reallocated.is_none() && s.pending.is_none() && s.uncorrectable.is_none() && s.media_errors.is_none() {
        a.at_most(Grade::B, "the drive reported no defect counters (reallocated, pending, uncorrectable or media errors)".into());
    }
    if let Some(w) = s.wear_used_pct {
        match w {
            90.. => a.at_most(Grade::Fail, format!("{w}% of rated life used")),
            70..=89 => a.at_most(Grade::C, format!("{w}% of rated life used")),
            30..=69 => a.at_most(Grade::B, format!("{w}% of rated life used")),
            _ => {}
        }
    }
    if let Some(r) = s.reallocated {
        match r {
            0 => {}
            1..=10 => a.at_most(Grade::B, format!("{r} reallocated sector(s)")),
            _ => a.at_most(Grade::C, format!("{r} reallocated sectors")),
        }
    }
    match s.power_on_hours {
        Some(h) if h > 50_000 => a.at_most(Grade::C, format!("{h} power-on hours")),
        Some(h) if h >= 25_000 => a.at_most(Grade::B, format!("{h} power-on hours")),
        Some(_) => {}
        None => a.at_most(Grade::B, "power-on hours not reported".into()),
    }

    match read {
        None => a.at_most(Grade::B, "no surface read was run".into()),
        Some(r) => {
            if !r.bad.is_empty() {
                a.at_most(Grade::Fail, format!("the surface read found {} unreadable byte(s) in {} range(s)", r.unreadable_bytes(), r.bad.len()));
            }
            match r.slow_chunks {
                0 => {}
                1..=10 => a.at_most(Grade::B, format!("{} slow spot(s) in the surface read", r.slow_chunks)),
                n => a.at_most(Grade::C, format!("{n} slow spots in the surface read")),
            }
            match r.status {
                PassStatus::Complete if r.bytes_read + r.unreadable_bytes() >= r.bytes_total => {}
                PassStatus::Complete | PassStatus::Partial => {
                    a.at_most(Grade::B, format!("the surface read covered {} of {} bytes, not the whole disk", r.bytes_read, r.bytes_total))
                }
                PassStatus::Stopped => {
                    a.at_most(Grade::C, format!("the surface read stopped early: {}", r.stop_reason.as_deref().unwrap_or("no reason recorded")))
                }
            }
        }
    }
    if s.kind == DriveKind::Unknown {
        a.reasons.push("note: the drive did not say whether it is an SSD or an HDD".into());
    }
    Verdict { grade: a.grade, reasons: a.reasons }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readpass::{CHUNK, End, Range, Tally};
    use crate::smart::parse;

    fn fixture(name: &str) -> SmartReport {
        parse(&std::fs::read_to_string(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()).unwrap()
    }

    fn clean_read(total: u64) -> ReadResult {
        let mut t = Tally::default();
        t.ok(total, 1000, false);
        t.finish(End { started: "a".into(), finished: "b".into(), ..End::new("S", PassStatus::Complete, total, total) })
    }

    #[test]
    fn a_healthy_ssd_with_a_clean_full_read_is_an_a() {
        let s = fixture("sata-ssd-healthy.json");
        let v = grade(&s, Some(&clean_read(s.capacity_bytes.unwrap())));
        assert_eq!(v.grade, Grade::A, "{:?}", v.reasons);
        assert!(v.reasons.is_empty());
    }

    #[test]
    fn without_a_full_read_the_best_grade_is_b() {
        let v = grade(&fixture("sata-ssd-healthy.json"), None);
        assert_eq!(v.grade, Grade::B);
        assert!(v.reasons.iter().any(|r| r.contains("no surface read")));
        let mut t = Tally::default();
        t.ok(CHUNK, 10, true);
        let partial = t.finish(End { started: "a".into(), finished: "b".into(), ..End::new("S", PassStatus::Partial, 100 * CHUNK, CHUNK) });
        assert_eq!(grade(&fixture("sata-ssd-healthy.json"), Some(&partial)).grade, Grade::B);
    }

    #[test]
    fn pending_sectors_and_a_failed_self_test_fail() {
        let v = grade(&fixture("hdd-pending.json"), None);
        assert_eq!(v.grade, Grade::Fail);
        assert!(v.reasons.iter().any(|r| r.contains("16 pending")));
        assert!(v.reasons.iter().any(|r| r.contains("self-test")));
    }

    #[test]
    fn a_worn_nvme_fails_for_every_reason_and_lists_them_all() {
        let v = grade(&fixture("nvme-worn.json"), None);
        assert_eq!(v.grade, Grade::Fail);
        for want in ["FAILED", "media error", "critical warning", "spare blocks at 4%", "93% of rated life", "self-test"] {
            assert!(v.reasons.iter().any(|r| r.contains(want)), "missing {want}: {:?}", v.reasons);
        }
    }

    #[test]
    fn an_old_but_clean_hdd_is_a_b_for_its_hours() {
        let s = fixture("hdd-old-clean.json");
        let v = grade(&s, Some(&clean_read(s.capacity_bytes.unwrap())));
        assert_eq!(v.grade, Grade::B, "{:?}", v.reasons);
        assert!(v.reasons.iter().any(|r| r.contains("28100 power-on hours")));
    }

    #[test]
    fn the_thresholds_sit_exactly_where_the_rules_say() {
        let mut s = fixture("sata-ssd-healthy.json");
        let read = clean_read(s.capacity_bytes.unwrap());
        let g = |s: &SmartReport| grade(s, Some(&read)).grade;
        s.reallocated = Some(1);
        assert_eq!(g(&s), Grade::B);
        s.reallocated = Some(10);
        assert_eq!(g(&s), Grade::B);
        s.reallocated = Some(11);
        assert_eq!(g(&s), Grade::C);
        s.reallocated = Some(0);
        s.wear_used_pct = Some(29);
        assert_eq!(g(&s), Grade::A);
        s.wear_used_pct = Some(30);
        assert_eq!(g(&s), Grade::B);
        s.wear_used_pct = Some(70);
        assert_eq!(g(&s), Grade::C);
        s.wear_used_pct = Some(90);
        assert_eq!(g(&s), Grade::Fail);
        s.wear_used_pct = Some(4);
        s.power_on_hours = Some(24_999);
        assert_eq!(g(&s), Grade::A);
        s.power_on_hours = Some(25_000);
        assert_eq!(g(&s), Grade::B);
        s.power_on_hours = Some(50_001);
        assert_eq!(g(&s), Grade::C);
        s.power_on_hours = None;
        assert_eq!(g(&s), Grade::B);
    }

    #[test]
    fn a_drive_that_hides_its_defect_counters_cannot_get_an_a() {
        let mut s = fixture("sata-ssd-healthy.json");
        let read = clean_read(s.capacity_bytes.unwrap());
        s.reallocated = None;
        s.uncorrectable = None;
        let v = grade(&s, Some(&read));
        assert_eq!(v.grade, Grade::B);
        assert!(v.reasons.iter().any(|r| r.contains("no defect counters")));
    }

    #[test]
    fn missing_health_never_certifies() {
        let mut s = fixture("sata-ssd-healthy.json");
        s.smart_passed = None;
        assert_eq!(grade(&s, None).grade, Grade::Fail);
    }

    #[test]
    fn unreadable_data_fails_and_slow_spots_lower_the_grade() {
        let s = fixture("sata-ssd-healthy.json");
        let total = s.capacity_bytes.unwrap();
        let mut bad = clean_read(total);
        bad.bad.push(Range { offset: 0, len: 65536 });
        assert_eq!(grade(&s, Some(&bad)).grade, Grade::Fail);
        let mut slow = clean_read(total);
        slow.slow_chunks = 3;
        assert_eq!(grade(&s, Some(&slow)).grade, Grade::B);
        slow.slow_chunks = 11;
        assert_eq!(grade(&s, Some(&slow)).grade, Grade::C);
        let mut stopped = clean_read(total);
        stopped.status = PassStatus::Stopped;
        stopped.stop_reason = Some("the drive went away".into());
        assert_eq!(grade(&s, Some(&stopped)).grade, Grade::C);
    }

    #[test]
    fn an_aborted_self_test_does_not_count_against_the_drive() {
        let mut s = fixture("sata-ssd-healthy.json");
        s.self_tests.insert(
            0,
            crate::smart::SelfTest { kind: "Extended offline".into(), outcome: TestOutcome::Aborted, status: "Aborted by host".into(), at_hours: Some(12040) },
        );
        assert_eq!(grade(&s, Some(&clean_read(s.capacity_bytes.unwrap()))).grade, Grade::A);
    }

    #[test]
    fn the_rules_text_names_every_threshold_the_code_uses() {
        let all = RULES.join(" ");
        for n in ["90%", "70-89%", "30-69%", "11 or more", "1-10 reallocated", "50,000", "25,000", "more than 10 slow", "1-10 slow"] {
            assert!(all.contains(n), "the card's rules must say {n}");
        }
    }
}
