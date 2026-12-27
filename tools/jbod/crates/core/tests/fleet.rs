//! The fleet rules. Every test of the Python suite's model/watch/capacity is ported (same names where they still apply), then boundary tests for each threshold
//! and one named test per finding of the independent review (docs/REVIEW-2026-10-27.md in the Python repo; docs/MIGRATION.md here lists each difference).
use std::collections::BTreeMap;

use jbod_core::capacity::{self, fits, growth_gb_per_day, headroom_gb};
use jbod_core::clock::parse_local;
use jbod_core::model::{self, Inputs, STORAGE_TROUBLE, bitlocker_state, build_fleet, identity_key};
use jbod_core::types::*;
use jbod_core::watch;

const NOW: &str = "2026-10-27 12:00";

fn now() -> i64 {
    parse_local(NOW).unwrap()
}

fn st(s: &str) -> Option<String> {
    Some(s.to_string())
}

fn ok_sources() -> Sources {
    Sources {
        inventory: SourceInfo::ok("fixture"),
        live: SourceInfo::ok("fixture"),
        events: SourceInfo::ok("fixture"),
        guard: SourceInfo::ok("fixture"),
        history: SourceInfo::ok("fixture"),
    }
}

/// The Python tests' `drive()`: a healthy 1 TB QVO on R:, read an hour... four hours before NOW.
fn drive() -> InventoryEntry {
    InventoryEntry {
        model: st("Samsung SSD 850 PRO 1TB"),
        serial: st("S1"),
        kind: st("SATA SSD"),
        size_gb: Some(931.5),
        connection: st("USB dock"),
        role: st("library"),
        volumes: st("R: Library"),
        connected: Some(true),
        name: st("Library"),
        used_gb: Some(100.0),
        free_gb: Some(800.0),
        smart_health: st("PASSED"),
        smart_date: st("2026-10-27 08:00"),
        smart_summary: st("realloc 0, uncorrectable 0, runtime bad blocks 0, CRC 0, hours 1,000"),
        prev_smart_summary: st(""),
        prev_smart_date: st(""),
        verdict: st("Healthy"),
        ..Default::default()
    }
}

fn with(f: impl FnOnce(&mut InventoryEntry)) -> InventoryEntry {
    let mut e = drive();
    f(&mut e);
    e
}

fn vol(letter: &str, size: f64, free: f64) -> LiveVolume {
    LiveVolume {
        letter: letter.to_string(),
        label: st("Library"),
        file_system: st("NTFS"),
        size_gb: Some(size),
        free_gb: Some(free),
        disk_number: Some(3),
        bus: st("USB"),
        health: st("Healthy"),
        bitlocker: Some(2),
        ..Default::default()
    }
}

fn expect(serial: &str, expected: &str) -> Config {
    let mut c = Config::default();
    c.drives.insert(serial.to_string(), DriveCfg { expected: st(expected), ..Default::default() });
    c
}

struct Case {
    inv: Vec<InventoryEntry>,
    live: Vec<LiveVolume>,
    events: Events,
    guard: Vec<GuardSet>,
    sources: Sources,
    cfg: Config,
    hist: BTreeMap<String, Vec<HistoryRecord>>,
}

impl Case {
    fn new(inv: Vec<InventoryEntry>) -> Self {
        Case {
            inv,
            live: vec![vol("R", 931.5, 800.0)],
            events: Events { since_hours: 24, ..Default::default() },
            guard: vec![set("Default", 1, "OK", false)], // a healthy registry: zero sets is itself a warning (finding 12)
            sources: ok_sources(),
            cfg: Config::default(),
            hist: BTreeMap::new(),
        }
    }
    fn live(mut self, v: Vec<LiveVolume>) -> Self {
        self.live = v;
        self
    }
    fn cfg(mut self, c: Config) -> Self {
        self.cfg = c;
        self
    }
    fn guard(mut self, g: Vec<GuardSet>) -> Self {
        self.guard = g;
        self
    }
    fn events(mut self, counts: &[(&str, u32)]) -> Self {
        self.events.counts = counts.iter().map(|(k, n)| (k.to_string(), *n)).collect();
        self.events.total = counts.iter().map(|(_, n)| n).sum();
        self
    }
    fn hist(mut self, serial: &str, recs: Vec<HistoryRecord>) -> Self {
        self.hist.insert(serial.to_string(), recs);
        self
    }
    fn run(&self) -> Fleet {
        let inputs = Inputs { inventory: &self.inv, live: &self.live, events: &self.events, guard: &self.guard, sources: self.sources.clone() };
        build_fleet(&inputs, &self.cfg, now(), &self.hist)
    }
}

fn first(c: Case) -> Drive {
    c.run().drives.remove(0)
}

fn texts(d: &Drive) -> String {
    d.findings.iter().map(|f| f.text.clone()).collect::<Vec<_>>().join(" | ")
}

fn set(name: &str, tier: i64, status: &str, sensitive: bool) -> GuardSet {
    GuardSet {
        name: st(name),
        tier: Some(tier),
        status: st(status),
        have_sound: Some(1),
        wanted: Some(2),
        sensitive,
        problems: vec!["x".to_string()],
        copies: Vec::new(),
    }
}

fn rec(date: &str, summary: &str) -> HistoryRecord {
    HistoryRecord { smart_date: date.to_string(), summary: summary.to_string(), serial: "S1".to_string(), ..Default::default() }
}

// ----------------------------------------------------------------------------------------------------------------------------- ported: Verdicts

#[test]
fn a_healthy_drive_is_ok() {
    let d = first(Case::new(vec![drive()]));
    assert_eq!((d.verdict.as_str(), d.findings.len(), d.connected), ("OK", 0, true));
}

#[test]
fn expected_online_but_missing_is_an_alert() {
    let f = Case::new(vec![drive()]).live(vec![]).cfg(expect("S1", "online")).run();
    assert_eq!(f.drives[0].verdict, "ALERT");
    assert!(f.alerts.iter().any(|a| a.level == "alert"));
}

#[test]
fn expected_offline_and_missing_is_fine() {
    let f = Case::new(vec![drive()]).live(vec![]).cfg(expect("S1", "offline")).run();
    assert_eq!(f.drives[0].verdict, "OFFLINE");
    assert!(f.alerts.is_empty());
}

#[test]
fn no_expectation_and_missing_is_just_not_connected() {
    let f = Case::new(vec![drive()]).live(vec![]).run();
    assert_eq!(f.drives[0].verdict, "NOT CONNECTED");
    assert!(f.alerts.is_empty());
}

#[test]
fn smart_not_passed_is_failing() {
    let f = Case::new(vec![with(|e| e.smart_health = st("FAILED!"))]).run();
    assert_eq!(f.drives[0].verdict, "FAILING");
    assert!(f.alerts.iter().any(|a| a.text.contains("SMART overall health")));
}

#[test]
fn a_standing_bad_block_count_is_watch() {
    let d = first(Case::new(vec![with(|e| e.smart_summary = st("realloc 2, uncorrectable 0, runtime bad blocks 2, CRC 0, hours 9"))]));
    assert_eq!(d.verdict, "WATCH");
}

#[test]
fn a_rising_bad_block_count_is_failing() {
    let d = first(Case::new(vec![with(|e| {
        e.smart_summary = st("realloc 3, CRC 0, hours 9");
        e.prev_smart_summary = st("realloc 2, CRC 0, hours 8");
        e.prev_smart_date = st("2026-10-22 18:05");
    })]));
    assert_eq!(d.verdict, "FAILING");
    assert!(texts(&d).contains("Reallocated sectors: 2 to 3 since 2026-10-22 18:05."), "{}", texts(&d));
}

#[test]
fn rising_crc_is_a_cable_warning_not_a_failure() {
    let d = first(Case::new(vec![with(|e| {
        e.smart_summary = st("realloc 0, CRC 9, hours 9");
        e.prev_smart_summary = st("realloc 0, CRC 7, hours 8");
        e.prev_smart_date = st("2026-10-22 18:05");
    })]));
    assert_eq!(d.verdict, "WARN");
    assert!(texts(&d).contains("Interface CRC errors:"), "{}", texts(&d));
}

#[test]
fn a_stale_reading_is_flagged() {
    let d = first(Case::new(vec![with(|e| e.smart_date = st("2026-10-10 08:00"))]));
    assert_eq!(d.verdict, "STALE");
    assert!(d.smart.stale);
}

#[test]
fn a_drive_over_its_guardrail_warns() {
    let d = first(Case::new(vec![drive()]).live(vec![vol("R", 1000.0, 100.0)]));
    assert_eq!(d.verdict, "WARN");
    assert!(texts(&d).contains("guardrail"));
}

#[test]
fn the_boot_drive_has_a_stricter_guardrail() {
    let d = first(
        Case::new(vec![with(|e| {
            e.volumes = st("C: Boot");
            e.name = st("Boot");
        })])
        .live(vec![vol("C", 1000.0, 250.0)]),
    );
    assert_eq!((d.kind.as_str(), d.limit_percent, d.verdict.as_str()), ("boot", Some(70.0), "WARN"));
}

#[test]
fn a_per_drive_limit_overrides_the_default() {
    let mut cfg = Config::default();
    cfg.drives.insert("S1".to_string(), DriveCfg { limit_percent: Some(95.0), ..Default::default() });
    let d = first(Case::new(vec![drive()]).live(vec![vol("R", 1000.0, 100.0)]).cfg(cfg));
    assert_eq!(d.verdict, "OK");
}

#[test]
fn windows_calling_a_disk_unhealthy_is_failing() {
    let mut v = vol("R", 931.5, 800.0);
    v.health = st("Unhealthy");
    assert_eq!(first(Case::new(vec![drive()]).live(vec![v])).verdict, "FAILING");
}

#[test]
fn no_smart_reading_is_unknown_not_ok() {
    let d = first(Case::new(vec![with(|e| {
        e.smart_health = st("");
        e.smart_summary = st("");
        e.smart_date = st("");
    })]));
    assert_eq!(d.verdict, "UNKNOWN");
}

#[test]
fn temperature_over_the_limit_warns_when_it_is_known() {
    let d = first(Case::new(vec![with(|e| e.smart_summary = st("realloc 0, temp 61, hours 9"))]));
    assert_eq!(d.verdict, "WARN");
}

#[test]
fn the_worst_finding_wins() {
    let d = first(
        Case::new(vec![with(|e| {
            e.smart_date = st("2026-10-10 08:00");
            e.smart_summary = st("realloc 2, hours 9");
        })])
        .live(vec![vol("R", 1000.0, 100.0)]),
    );
    assert_eq!(d.verdict, "WATCH");
}

#[test]
fn previous_reading_falls_back_to_the_history_log() {
    let d = first(
        Case::new(vec![with(|e| e.smart_summary = st("realloc 1, CRC 0, hours 9"))]).hist("S1", vec![rec("2026-10-20 08:00", "realloc 0, CRC 0, hours 5")]),
    );
    assert_eq!(d.verdict, "FAILING");
    assert_eq!(d.previous.date, "2026-10-20 08:00");
}

#[test]
fn a_drive_expected_offline_that_is_connected_is_reminded() {
    let d = first(Case::new(vec![drive()]).cfg(expect("S1", "offline")));
    assert_eq!(d.verdict, "OK");
    assert!(texts(&d).contains("Expected offline between backups. Connected now."), "{}", texts(&d));
}

#[test]
fn a_previous_reading_with_more_power_on_hours_is_another_drives_and_is_not_trusted() {
    let d = first(Case::new(vec![with(|e| {
        e.smart_summary = st("realloc 2, hours 100");
        e.prev_smart_summary = st("realloc 0, hours 900");
        e.prev_smart_date = st("2026-10-22 18:05");
    })]));
    assert_eq!(d.verdict, "WATCH", "a false 'rose from 0 to 2' must not be invented from another drive's record");
    assert!(texts(&d).contains("No trend: the previous reading"), "{}", texts(&d));
    assert_eq!(d.previous.summary, "");
}

#[test]
fn a_previous_reading_with_fewer_hours_is_used() {
    let d = first(Case::new(vec![with(|e| {
        e.smart_summary = st("realloc 3, hours 100");
        e.prev_smart_summary = st("realloc 2, hours 90");
        e.prev_smart_date = st("2026-10-22 18:05");
    })]));
    assert_eq!(d.verdict, "FAILING");
}

// -------------------------------------------------------------------------------------------------------------------------- ported: Joining

#[test]
fn a_volume_the_inventory_does_not_know_is_listed_and_warned_about() {
    let f = Case::new(vec![drive()]).live(vec![vol("R", 931.5, 800.0), vol("Z", 8.0, 4.0)]).run();
    let z = f.drives.iter().find(|d| d.letters == ["Z"]).unwrap();
    assert_eq!(z.verdict, "UNKNOWN");
    assert!(texts(z).contains("Not in the drive inventory"), "{}", texts(z));
}

#[test]
fn a_partition_with_no_letter_is_not_listed_as_an_unknown_drive() {
    let f = Case::new(vec![drive()]).live(vec![vol("R", 931.5, 800.0), vol("\0", 1.0, 1.0), vol("", 1.0, 1.0)]).run();
    assert_eq!(f.drives.len(), 1);
}

#[test]
fn used_space_is_summed_over_the_drives_volumes() {
    let e = with(|e| {
        e.volumes = st("E: System Reserved, L: Backup");
        e.size_gb = Some(400.3);
    });
    let d = first(Case::new(vec![e]).live(vec![vol("E", 0.3, 0.1), vol("L", 400.0, 300.0)]));
    assert_eq!((d.used_gb, d.used_percent), (Some(100.2), Some(25.0)));
}

#[test]
fn bitlocker_comes_from_the_largest_volume_and_the_first_of_equals() {
    let e = with(|e| e.volumes = st("E: Reserved, L: Backup"));
    let mut small = vol("E", 0.3, 0.1);
    small.bitlocker = Some(2);
    let mut big = vol("L", 931.0, 300.0);
    big.bitlocker = Some(1);
    assert_eq!(first(Case::new(vec![e.clone()]).live(vec![small, big])).bitlocker, "on");
    let (mut a, mut b) = (vol("E", 465.0, 100.0), vol("L", 465.0, 100.0));
    (a.bitlocker, b.bitlocker) = (Some(1), Some(2));
    assert_eq!(first(Case::new(vec![e]).live(vec![a, b])).bitlocker, "on", "equal volumes: the first wins, as Python's max() does");
}

#[test]
fn bitlocker_codes_other_than_one_and_two_are_unknown_never_off() {
    assert_eq!(bitlocker_state(Some(1)), "on");
    assert_eq!(bitlocker_state(Some(2)), "off");
    for code in [None, Some(0), Some(3), Some(6), Some(7), Some(9), Some(-1)] {
        assert_eq!(bitlocker_state(code), "unknown", "{code:?}");
    }
}

#[test]
fn without_a_live_query_the_inventory_flag_decides_and_says_so() {
    let mut c = Case::new(vec![drive()]).live(vec![]);
    c.sources.live = SourceInfo::failed("live volume query failed");
    let f = c.run();
    assert_eq!((f.drives[0].connected, f.drives[0].connected_basis.as_str()), (true, "inventory"));
    assert!(f.alerts.iter().any(|a| a.text.contains("live volume query failed")), "a failed live query is reported, not hidden");
}

#[test]
fn bay_and_expectation_come_from_the_config_by_the_drives_own_serial() {
    let mut cfg = Config::default();
    cfg.drives.insert("S1".to_string(), DriveCfg { bay: Some(3), bay_confirmed: Some(true), expected: st("online"), ..Default::default() });
    let d = first(Case::new(vec![drive()]).cfg(cfg));
    assert_eq!((d.bay, d.bay_confirmed, d.expected.as_str()), (Some(3), true, "online"));
}

#[test]
fn the_output_has_the_same_json_shape_as_the_python_suite() {
    let f = Case::new(vec![drive()]).run();
    let v = serde_json::to_value(&f).unwrap();
    let mut top: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
    top.sort();
    // the Python suite's keys, all still there; what Rust adds is listed so a new key is a deliberate act (docs/MIGRATION.md D25)
    assert_eq!(
        top,
        [
            "acknowledged",
            "alerts",
            "canStateOk",
            "coverage",
            "drives",
            "drops",
            "events",
            "freshness",
            "generatedAt",
            "generatedAtEpoch",
            "lastCheck",
            "needsAttention",
            "nextSteps",
            "okBlockedBy",
            "protection",
            "schemaVersion",
            "sources",
            "tool",
            "unknowns",
            "verdict"
        ]
    );
    let mut keys: Vec<_> = v["drives"][0].as_object().unwrap().keys().filter(|k| *k != "id").cloned().collect();
    keys.sort();
    assert_eq!(
        keys,
        [
            "bay",
            "bayConfirmed",
            "bitlocker",
            "bus",
            "connected",
            "connectedBasis",
            "doctorVerdict",
            "expected",
            "findings",
            "freeGB",
            "kind",
            "letters",
            "limitPercent",
            "model",
            "name",
            "notes",
            "previous",
            "role",
            "serial",
            "sizeGB",
            "smart",
            "type",
            "usedGB",
            "usedPercent",
            "verdict"
        ]
    );
    assert_eq!(f.generated_at, "2026-10-27T12:00:00");
}

// ------------------------------------------------------------------------------------------------------------------------- ported: Alerts

#[test]
fn storage_trouble_is_an_alert_but_duplicate_disk_ids_and_healthy_volume_messages_are_not() {
    let quiet = Case::new(vec![drive()]).events(&[("disk 158", 4), ("Microsoft-Windows-Ntfs 98", 114)]).run();
    assert!(quiet.alerts.is_empty(), "{:?}", quiet.alerts);
    let loud = Case::new(vec![drive()]).events(&[("disk 153", 2), ("UASPStor 129", 1)]).run();
    assert!(loud.alerts[0].text.contains("disk 153 x2"));
}

#[test]
fn every_storage_trouble_event_raises_an_alert() {
    // finding 9: the table of trouble keys is the contract; each one must alert on its own
    for key in STORAGE_TROUBLE {
        let f = Case::new(vec![drive()]).events(&[(key, 1)]).run();
        assert!(f.alerts.iter().any(|a| a.text.contains(&format!("{key} x1"))), "{key} raised no alert");
    }
    for key in ["disk 154", "storahci 129", "stornvme 129", "Microsoft-Windows-Ntfs 140", "Microsoft-Windows-Ntfs 55", "Ntfs 55"] {
        assert!(STORAGE_TROUBLE.contains(&key), "{key} is missing from the trouble table");
    }
    assert!(!STORAGE_TROUBLE.contains(&"Microsoft-Windows-Ntfs 98"), "Ntfs 98 is an information message ('Volume X is healthy')");
}

#[test]
fn copy_guardian_sets_needing_attention_are_an_alert_for_tier_1_and_2_only() {
    let g = vec![set("A", 1, "NEEDS COPY", false), set("B", 3, "NEEDS COPY", false), set("C", 2, "OK", false)];
    let f = Case::new(vec![drive()]).guard(g).run();
    assert_eq!(f.protection.needs_attention, Some(1));
    assert!(f.alerts[0].text.contains('A'));
}

#[test]
fn an_unreadable_source_is_reported_not_hidden() {
    let mut c = Case::new(vec![drive()]);
    c.sources.guard = SourceInfo::failed("Copy Guardian could not be read: boom");
    let f = c.run();
    assert!(!f.protection.ok);
    assert!(f.alerts[0].text.contains("boom"));
}

#[test]
fn a_skipped_source_is_not_an_alert() {
    let mut c = Case::new(vec![drive()]);
    c.sources.guard = SourceInfo::skipped("--no-guard");
    assert!(c.run().alerts.is_empty());
}

// ----------------------------------------------------------------------------------------------------------------------------- boundaries

#[test]
fn temperature_is_checked_at_the_limit_not_just_above_it() {
    for (t, expected) in [(54, "OK"), (55, "WARN"), (56, "WARN")] {
        let d = first(Case::new(vec![with(|e| e.smart_summary = Some(format!("realloc 0, temp {t}, hours 9")))]));
        assert_eq!(d.verdict, expected, "temp {t}");
    }
}

#[test]
fn staleness_starts_after_exactly_seven_days() {
    for (date, expected) in [("2026-10-20 12:00", "OK"), ("2026-10-20 11:00", "STALE")] {
        let d = first(Case::new(vec![with(|e| e.smart_date = st(date))]));
        assert_eq!(d.verdict, expected, "{date}");
    }
}

#[test]
fn the_guardrail_warns_only_above_it() {
    for (free, expected) in [(150.0, "OK"), (149.0, "WARN")] {
        let d = first(Case::new(vec![drive()]).live(vec![vol("R", 1000.0, free)]));
        assert_eq!(d.verdict, expected, "free {free} of 1000 (limit 85%)");
    }
}

#[test]
fn a_backup_drive_left_on_is_reported_after_the_limit_not_at_it() {
    let f = Case::new(vec![drive()]).cfg(expect("S1", "offline")).run();
    let t0 = 1_000_000.0;
    let (issues, state) = watch::check(&f, &Config::default(), t0, &BTreeMap::new());
    assert!(issues.is_empty());
    let (at_limit, _) = watch::check(&f, &Config::default(), t0 + 24.0 * 3600.0, &state);
    assert!(at_limit.is_empty(), "exactly 24 hours is allowed");
    let (over, _) = watch::check(&f, &Config::default(), t0 + 25.0 * 3600.0, &state);
    assert!(over[0].text.contains("Switched on for 25 h (limit 24 h)"));
}

#[test]
fn spare_and_life_used_thresholds_for_nvme() {
    for (summary, expected) in [
        ("spare 10%, used 0%, hours 5", "OK"),
        ("spare 9%, used 0%, hours 5", "FAILING"),
        ("spare 100%, used 89%, hours 5", "OK"),
        ("spare 100%, used 90%, hours 5", "WARN"),
        ("spare 100%, used 99%, hours 5", "WARN"),
        ("spare 100%, used 100%, hours 5", "FAILING"),
    ] {
        let d = first(Case::new(vec![with(|e| e.smart_summary = st(summary))]));
        assert_eq!(d.verdict, expected, "{summary}");
    }
}

// ----------------------------------------------------------------------------------------------------------------------- review findings

#[test]
fn finding_2_other_volume_on_the_backup_letter_is_not_the_backup_drive() {
    let backup = with(|e| {
        e.model = st("TOSHIBA HDWD110");
        e.serial = st("95TEST0AT");
        e.kind = st("HDD");
        e.size_gb = Some(500.1);
        e.volumes = st("E: System Reserved, L: Backup HDD");
        e.name = st("Backup HDD");
    });
    // the Backup HDD is off and a USB stick has taken E:
    let mut stick = vol("E", 8.0, 4.0);
    stick.model = st("SanDisk Ultra");
    let f = Case::new(vec![backup.clone()]).live(vec![stick]).cfg(expect("95TEST0AT", "online")).run();
    let d = &f.drives[0];
    assert!(!d.connected, "a stick on E: is not the Backup HDD");
    assert_eq!(d.verdict, "ALERT");
    assert!(texts(d).contains("E:/L: belongs to another disk"), "{}", texts(d));
    assert!(d.used_gb.map(|u| u > 50.0).unwrap_or(true), "the stick's space must not be shown as the backup's");
    // the same letter, no model reported by Windows: the size still gives it away
    let f = Case::new(vec![backup.clone()]).live(vec![vol("E", 8.0, 4.0)]).run();
    assert!(!f.drives[0].connected);
    assert_eq!(f.drives[0].verdict, "NOT CONNECTED");
    // the real drive: reserved partition plus the data partition
    let mut e = vol("E", 0.4, 0.1);
    let mut l = vol("L", 499.7, 460.0);
    e.model = st("TOSHIBA HDWD110");
    l.model = st("TOSHIBA HDWD110");
    let f = Case::new(vec![backup.clone()]).live(vec![e, l]).run();
    assert!(f.drives[0].connected, "{}", texts(&f.drives[0]));
    // only the small reserved partition is visible: not enough of the disk to call it connected
    let f = Case::new(vec![backup]).live(vec![vol("E", 0.4, 0.1)]).run();
    assert!(!f.drives[0].connected);
}

#[test]
fn finding_2_a_disk_of_the_right_size_but_the_wrong_model_is_not_the_drive() {
    let mut other = vol("R", 931.5, 800.0);
    other.model = st("WDC WD10EZEX");
    let f = Case::new(vec![drive()]).live(vec![other]).cfg(expect("S1", "online")).run();
    assert!(!f.drives[0].connected, "same size, different model: not the Samsung drive");
    assert!(texts(&f.drives[0]).contains("R: belongs to another disk"), "{}", texts(&f.drives[0]));
    // the same model written differently by Windows and by the inventory is still the same drive
    let mut same = vol("R", 931.5, 800.0);
    same.model = st("SAMSUNG  SSD 850-PRO 1TB");
    assert!(Case::new(vec![drive()]).live(vec![same]).run().drives[0].connected);
}

#[test]
fn finding_2_a_card_reader_that_took_an_expected_online_letter_is_an_alert() {
    let mut reader = vol("R", 0.0, 0.0);
    reader.model = st("Generic Card Reader");
    reader.size_gb = Some(15.0);
    reader.free_gb = Some(15.0);
    let f = Case::new(vec![drive()]).live(vec![reader]).cfg(expect("S1", "online")).run();
    assert_eq!(f.drives[0].verdict, "ALERT");
}

#[test]
fn finding_2_volumes_that_report_different_disks_are_not_one_drive() {
    let e = with(|e| {
        e.volumes = st("E: Reserved, L: Backup");
        e.size_gb = Some(400.3);
    });
    let mut a = vol("E", 0.3, 0.1);
    let mut b = vol("L", 400.0, 300.0);
    a.disk_number = Some(5);
    b.disk_number = Some(9);
    assert!(!first(Case::new(vec![e]).live(vec![a, b])).connected);
}

#[test]
fn finding_6_a_rise_keeps_alerting_after_a_second_doctor_run_made_the_previous_reading_equal_the_new_one() {
    // realloc went 0 -> 2 and SMART was then read again: its "previous" reading already says 2; the 0 is only in history.jsonl
    let d = first(
        Case::new(vec![with(|e| {
            e.smart_summary = st("realloc 2, hours 1,000");
            e.prev_smart_summary = st("realloc 2, hours 999");
            e.prev_smart_date = st("2026-10-27 07:59");
        })])
        .hist("S1", vec![rec("2026-10-25 08:00", "realloc 0, hours 960")]),
    );
    assert_eq!(d.verdict, "FAILING", "{}", texts(&d));
    assert!(texts(&d).contains("Reallocated sectors: 0 to 2 since 2026-10-25 08:00."), "{}", texts(&d));
}

#[test]
fn finding_6_the_real_h_drive_previous_reading_is_recognised_as_another_drives() {
    // real inventory (2026-10-26): H: carries the Backup HDD's previous reading, 314 hours, on the same minute as its own 16,512-hour reading
    let d = first(Case::new(vec![with(|e| {
        e.smart_date = st("2026-10-26 19:03");
        e.smart_summary = st("realloc 2, realloc events 0, pending 0, uncorrectable 0, CRC 3, hours 16,512");
        e.prev_smart_summary = st("realloc 0, realloc events 0, pending 0, uncorrectable 0, CRC 0, hours 314");
        e.prev_smart_date = st("2026-10-26 19:03");
    })]));
    assert_eq!(d.verdict, "WATCH", "no rise may be invented from a record that cannot be this drive's: {}", texts(&d));
    assert!(texts(&d).contains("No trend: the previous reading"), "{}", texts(&d));
}

#[test]
fn finding_6_history_lines_from_another_drive_are_ignored_too() {
    let d = first(
        Case::new(vec![with(|e| e.smart_summary = st("realloc 2, CRC 0, hours 16,000"))])
            .hist("S1", vec![rec("2026-10-26 19:00", "realloc 0, CRC 0, hours 300")]),
    );
    assert_eq!(d.verdict, "WATCH");
}

#[test]
fn finding_7_unrecognised_summaries_are_never_ok() {
    for summary in ["Reallocated_Sector_Ct: 12", "realloc=5 pending=3", "Media and Data Integrity Errors 9", "temperature 70", "something else entirely"] {
        let d = first(Case::new(vec![with(|e| e.smart_summary = st(summary))]));
        assert_eq!(d.verdict, "UNKNOWN", "{summary:?} read as {}", d.verdict);
        assert!(texts(&d).contains("summary not recognised"), "{summary:?}");
    }
    let nvme = first(Case::new(vec![with(|e| e.smart_summary = st("spare 3%, used 100%"))]));
    assert_eq!(nvme.verdict, "FAILING");
}

#[test]
fn finding_7_a_failing_drive_with_an_unreadable_summary_is_failing_not_unknown() {
    let d = first(Case::new(vec![with(|e| {
        e.smart_health = st("FAILED!");
        e.smart_summary = st("gibberish");
    })]));
    assert_eq!(d.verdict, "FAILING");
}

#[test]
fn finding_12_zero_registered_sets_is_a_warning() {
    let f = Case::new(vec![drive()]).guard(vec![]).run();
    assert!(f.alerts.iter().any(|a| a.text.contains("0 protected sets registered")), "{:?}", f.alerts);
    let f = Case::new(vec![drive()]).run();
    assert!(f.alerts.is_empty());
    let mut c = Case::new(vec![drive()]).guard(vec![]);
    c.sources.guard = SourceInfo::failed("could not be read");
    let f = c.run();
    assert!(!f.alerts.iter().any(|a| a.text.contains("no registered")), "an unreadable registry is reported as unreadable, not as empty");
}

#[test]
fn finding_13_the_doctors_verdict_is_carried_beside_the_suites_own() {
    let d = first(Case::new(vec![with(|e| e.verdict = st("Failing: replace"))]));
    assert_eq!((d.verdict.as_str(), d.doctor_verdict.as_str()), ("OK", "Failing: replace"));
}

#[test]
fn finding_14_drives_that_share_a_serial_do_not_share_settings() {
    let a = with(|e| {
        e.serial = st("0000000012AB");
        e.name = st("R drive");
        e.volumes = st("R: A");
    });
    let b = with(|e| {
        e.serial = st("0000000012AB");
        e.name = st("J drive");
        e.volumes = st("J: B");
        e.model = st("Samsung SSD 850 PRO 2TB");
        e.size_gb = Some(1863.0);
    });
    // a setting filed under the bare shared serial must apply to neither
    let f = Case::new(vec![a.clone(), b.clone()]).live(vec![vol("R", 931.5, 800.0), vol("J", 1863.0, 1000.0)]).cfg(expect("0000000012AB", "online")).run();
    assert!(f.drives.iter().all(|d| d.expected == "any"), "{:?}", f.drives.iter().map(|d| d.expected.clone()).collect::<Vec<_>>());
    // a setting filed under the identity key applies to that drive only
    let mut cfg = Config::default();
    cfg.drives.insert(identity_key(&b), DriveCfg { expected: st("offline"), ..Default::default() });
    let f = Case::new(vec![a, b]).live(vec![vol("R", 931.5, 800.0), vol("J", 1863.0, 1000.0)]).cfg(cfg).run();
    assert_eq!((f.drives[0].expected.as_str(), f.drives[1].expected.as_str()), ("any", "offline"));
}

#[test]
fn finding_14_history_of_one_drive_sharing_a_serial_does_not_leak_into_the_other() {
    let a = with(|e| {
        e.serial = st("0000000012AB");
        e.name = st("R drive");
        e.volumes = st("R: A");
        e.smart_summary = st("realloc 0, hours 1,000");
    });
    let b = with(|e| {
        e.serial = st("0000000012AB");
        e.name = st("J drive");
        e.volumes = st("J: B");
        e.smart_summary = st("realloc 4, hours 1,000");
        e.model = st("Samsung SSD 850 PRO 2TB");
        e.size_gb = Some(1863.0);
    });
    let mut r = rec("2026-10-25 08:00", "realloc 0, hours 960");
    r.serial = "0000000012AB".to_string();
    r.name = "R drive".to_string();
    let f = Case::new(vec![a, b]).live(vec![vol("R", 931.5, 800.0), vol("J", 1863.0, 1000.0)]).hist("0000000012AB", vec![r]).run();
    assert_eq!(f.drives[0].verdict, "OK");
    assert_eq!(f.drives[1].verdict, "WATCH", "the J drive must not borrow the R drive's history: {}", texts(&f.drives[1]));
}

#[test]
fn finding_14_a_record_filed_under_one_identity_is_not_read_by_a_drive_with_another() {
    let a = with(|e| {
        e.serial = st("0000000012AB");
        e.name = st("R drive");
        e.volumes = st("R: A");
        e.smart_summary = st("realloc 0, hours 1,000");
    });
    let b = with(|e| {
        e.serial = st("0000000012AB");
        e.name = st("J drive");
        e.volumes = st("J: B");
        e.smart_summary = st("realloc 4, hours 1,000");
        e.model = st("Samsung SSD 850 PRO 2TB");
        e.size_gb = Some(1863.0);
    });
    let mut r = rec("2026-10-25 08:00", "realloc 0, hours 960");
    r.serial = "0000000012AB".to_string();
    r.id = identity_key(&a);
    let f = Case::new(vec![a, b]).live(vec![vol("R", 931.5, 800.0), vol("J", 1863.0, 1000.0)]).hist("0000000012AB", vec![r]).run();
    assert_eq!(f.drives[1].verdict, "WATCH", "the J drive must not borrow a record filed under the R drive's identity: {}", texts(&f.drives[1]));
}

#[test]
fn identity_key_uses_serial_model_and_rounded_size() {
    assert_eq!(identity_key(&drive()), "S1|samsungssd850pro1tb|932");
    assert!(model::ambiguous_serials(&[drive()]).contains("0000000012AB"), "the bridge serial is always ambiguous");
}

// -------------------------------------------------------------------------------------------------------------------------------- watch

fn fleet_of(c: Case) -> Fleet {
    c.run()
}

#[test]
fn watch_a_quiet_fleet_has_nothing_to_report() {
    let f = fleet_of(Case::new(vec![drive()]).guard(vec![set("A", 1, "OK", false)]));
    assert!(watch::check(&f, &Config::default(), 1.0, &BTreeMap::new()).0.is_empty());
}

#[test]
fn watch_a_connected_drive_with_a_stale_reading_is_an_issue() {
    let f = fleet_of(Case::new(vec![with(|e| e.smart_date = st("2026-10-10 08:00"))]).guard(vec![set("A", 1, "OK", false)]));
    let issues = watch::check(&f, &Config::default(), 1.0, &BTreeMap::new()).0;
    assert_eq!(issues.len(), 1, "one stale reading is one issue, not two: {issues:?}");
    assert!(issues[0].text.starts_with("SMART last read 2026-10-10 08:00 (17 d ago; limit 7 d)."), "{}", issues[0].text);
}

#[test]
fn watch_a_rising_crc_count_is_an_issue() {
    let f = fleet_of(
        Case::new(vec![with(|e| {
            e.smart_summary = st("realloc 0, CRC 9, hours 9");
            e.prev_smart_summary = st("realloc 0, CRC 7, hours 8");
            e.prev_smart_date = st("2026-10-22 18:05");
        })])
        .guard(vec![set("A", 1, "OK", false)]),
    );
    assert!(watch::check(&f, &Config::default(), 1.0, &BTreeMap::new()).0[0].text.contains("Interface CRC errors: 7 to 9 since 2026-10-22 18:05."));
}

#[test]
fn watch_goes_by_the_code_of_a_finding_and_not_by_how_it_is_worded() {
    let mut f = fleet_of(
        Case::new(vec![with(|e| {
            e.smart_summary = st("realloc 0, CRC 9, hours 9");
            e.prev_smart_summary = st("realloc 0, CRC 7, hours 8");
            e.prev_smart_date = st("2026-10-22 18:05");
        })])
        .guard(vec![set("A", 1, "OK", false)]),
    );
    for finding in &mut f.drives[0].findings {
        finding.text = "reworded".to_string();
    }
    for item in &mut f.summary.needs_attention {
        item.text = "reworded".to_string();
    }
    let issues = watch::check(&f, &Config::default(), 1.0, &BTreeMap::new()).0;
    let rose = issues.iter().find(|a| a.code == Code::CounterRose).expect("a rising counter is watched by its code");
    assert_eq!((rose.subject.as_str(), rose.text.as_str()), ("crc", "reworded"));
    assert_eq!(rose.drive_id, f.drives[0].identity);
}

#[test]
fn every_code_has_a_unique_kebab_case_name() {
    let names: Vec<String> = Code::ALL.iter().map(|c| serde_json::to_value(c).unwrap().as_str().unwrap().to_string()).collect();
    let unique: std::collections::BTreeSet<&String> = names.iter().collect();
    assert_eq!(unique.len(), names.len(), "{names:?}");
    for n in &names {
        assert!(n.chars().all(|c| c.is_ascii_lowercase() || c == '-') && !n.starts_with('-') && !n.ends_with('-'), "{n}");
    }
    assert!(names.contains(&"counter-rose".to_string()) && names.contains(&"expected-online-missing".to_string()));
}

#[test]
fn findings_and_alerts_carry_their_code_and_subject() {
    let f = fleet_of(
        Case::new(vec![with(|e| e.smart_summary = st("realloc 3, hours 9"))])
            .live(vec![LiveVolume { health: st("Warning"), ..vol("R", 1000.0, 100.0) }])
            .guard(vec![set("A", 1, "OK", false)]),
    );
    let d = &f.drives[0];
    let codes: Vec<(Code, &str)> = d.findings.iter().map(|x| (x.code, x.subject.as_str())).collect();
    assert!(codes.contains(&(Code::BadBlocks, "realloc")), "{codes:?}");
    assert!(codes.contains(&(Code::WindowsHealth, "R")), "{codes:?}");
    assert!(codes.contains(&(Code::OverGuardrail, "")), "{codes:?}");
}

#[test]
fn a_volume_the_inventory_does_not_know_gets_an_id_of_its_own() {
    let f = fleet_of(
        Case::new(vec![with(|e| e.volumes = st("R: Library"))])
            .live(vec![vol("R", 1000.0, 100.0), vol("M", 500.0, 400.0)])
            .guard(vec![set("A", 1, "OK", false)]),
    );
    let unknown = f.drives.iter().find(|d| d.letters == ["M"]).expect("the unknown volume is listed");
    assert_eq!(unknown.identity, "unknown|M");
    assert!(unknown.findings.iter().any(|x| x.code == Code::DriveUnknown && x.subject == "M"));
    assert_ne!(unknown.identity, f.drives[0].identity);
}

#[test]
fn the_fleet_header_has_a_schema_version_and_an_unset_epoch() {
    let f = fleet_of(Case::new(vec![drive()]).guard(vec![set("A", 1, "OK", false)]));
    assert_eq!((f.schema_version, f.tool.name.as_str(), f.generated_at_epoch), (1, "jbod", None));
}

#[test]
fn watch_standing_conditions_do_not_make_it_complain_every_day() {
    let f = fleet_of(
        Case::new(vec![with(|e| {
            e.smart_summary = st("realloc 2, hours 9");
            e.prev_smart_summary = st("realloc 2, hours 8");
            e.prev_smart_date = st("2026-10-22 18:05");
        })])
        .live(vec![vol("R", 1000.0, 100.0)])
        .guard(vec![set("A", 1, "OK", false)]),
    );
    assert_eq!(f.drives[0].verdict, "WATCH");
    assert!(watch::check(&f, &Config::default(), 1.0, &BTreeMap::new()).0.is_empty());
}

#[test]
fn watch_a_missing_expected_online_drive_and_storage_trouble_are_issues() {
    let f = fleet_of(Case::new(vec![drive()]).live(vec![]).cfg(expect("S1", "online")).events(&[("disk 157", 1)]).guard(vec![set("A", 1, "OK", false)]));
    let all = watch::check(&f, &Config::default(), 1.0, &BTreeMap::new()).0.iter().map(|i| i.text.clone()).collect::<Vec<_>>().join(" | ");
    assert!(all.contains("Not connected") && all.contains("disk 157"), "{all}");
}

#[test]
fn watch_a_backup_drive_left_on_too_long_is_an_issue_and_switching_it_off_resets_the_clock() {
    let on = fleet_of(Case::new(vec![drive()]).cfg(expect("S1", "offline")).guard(vec![set("A", 1, "OK", false)]));
    let off = fleet_of(Case::new(vec![drive()]).live(vec![]).cfg(expect("S1", "offline")).guard(vec![set("A", 1, "OK", false)]));
    let only_live_empty = |v: &[Alert]| v.iter().all(|i| i.code == Code::LiveEmpty); // the stand-in for "switched off" is an empty Windows answer, which watch rightly reports on its own
    let cfg = Config::default();
    let (issues, state) = watch::check(&on, &cfg, 0.0, &BTreeMap::new());
    assert!(issues.is_empty(), "just switched on: fine");
    let (issues, state) = watch::check(&on, &cfg, 30.0 * 3600.0, &state);
    assert!(issues[0].text.contains("Switched on for 30 h (limit 24 h)"));
    let (issues, state) = watch::check(&off, &cfg, 31.0 * 3600.0, &state);
    assert!(only_live_empty(&issues) && state.is_empty());
    let (issues, _) = watch::check(&on, &cfg, 40.0 * 3600.0, &state);
    assert!(issues.is_empty(), "switched on again: the clock started over");
}

#[test]
fn finding_10_watch_flags_windows_health_warnings_and_temperature() {
    let mut v = vol("R", 931.5, 800.0);
    v.health = st("Warning");
    let f = fleet_of(Case::new(vec![drive()]).live(vec![v]).guard(vec![set("A", 1, "OK", false)]));
    assert!(watch::check(&f, &Config::default(), 1.0, &BTreeMap::new()).0.iter().any(|i| i.text.contains("Windows volume health: R: is Warning")));
    let f = fleet_of(Case::new(vec![with(|e| e.smart_summary = st("realloc 0, temp 55, hours 9"))]).guard(vec![set("A", 1, "OK", false)]));
    assert!(watch::check(&f, &Config::default(), 1.0, &BTreeMap::new()).0.iter().any(|i| i.text.contains("Temperature: 55 C (reading of")));
    let f = fleet_of(Case::new(vec![with(|e| e.smart_summary = st("realloc 0, temp 54, hours 9"))]).guard(vec![set("A", 1, "OK", false)]));
    assert!(watch::check(&f, &Config::default(), 1.0, &BTreeMap::new()).0.is_empty(), "54 C is below the limit");
}

#[test]
fn watch_two_drives_with_the_same_serial_have_separate_clocks() {
    let a = with(|e| {
        e.serial = st("0000000012AB");
        e.name = st("A");
        e.volumes = st("R: A");
    });
    let b = with(|e| {
        e.serial = st("0000000012AB");
        e.name = st("B");
        e.volumes = st("J: B");
        e.model = st("Other model");
        e.size_gb = Some(500.0);
    });
    let mut cfg = Config::default();
    for e in [&a, &b] {
        cfg.drives.insert(identity_key(e), DriveCfg { expected: st("offline"), ..Default::default() });
    }
    let f = fleet_of(Case::new(vec![a, b]).live(vec![vol("R", 931.5, 800.0), vol("J", 500.0, 400.0)]).cfg(cfg.clone()).guard(vec![set("A", 1, "OK", false)]));
    let (_, state) = watch::check(&f, &cfg, 0.0, &BTreeMap::new());
    assert_eq!(state.len(), 2, "one clock per drive, not one per shared serial");
}

// ------------------------------------------------------------------------------------------------------------------------------ capacity

fn used_drive(size: f64, free: f64) -> Fleet {
    Case::new(vec![drive()]).live(vec![vol("R", size, free)]).run()
}

#[test]
fn capacity_headroom_is_what_can_be_written_before_the_guardrail() {
    assert_eq!(headroom_gb(&used_drive(1000.0, 300.0).drives[0]), Some(150.0));
    assert_eq!(headroom_gb(&used_drive(1000.0, 100.0).drives[0]), Some(-50.0));
}

fn grec(t: &str, used: f64) -> HistoryRecord {
    HistoryRecord { t: t.to_string(), used_gb: Some(used), ..Default::default() }
}

#[test]
fn capacity_growth_needs_two_readings_at_least_a_day_apart() {
    assert_eq!(growth_gb_per_day(&[grec("2026-10-20T12:00:00", 100.0), grec("2026-10-22T12:00:00", 110.0)]), Some(5.0));
    assert_eq!(growth_gb_per_day(&[grec("2026-10-20T12:00:00", 100.0)]), None);
    assert_eq!(growth_gb_per_day(&[grec("2026-10-20T01:00:00", 1.0), grec("2026-10-20T09:00:00", 9.0)]), None);
    assert_eq!(growth_gb_per_day(&[HistoryRecord::default(), grec("2026-10-20T12:00:00", 5.0)]), None);
    assert_eq!(growth_gb_per_day(&[grec("2026-10-20T12:00:00", 100.0), grec("2026-10-21T12:00:00", 105.0)]), Some(5.0), "exactly a day is enough");
}

#[test]
fn capacity_days_to_the_limit_comes_from_headroom_and_growth() {
    let f = used_drive(1000.0, 300.0);
    let mut hist = BTreeMap::new();
    hist.insert("S1".to_string(), vec![grec("2026-10-20T12:00:00", 690.0), grec("2026-10-22T12:00:00", 700.0)]);
    let r = &capacity::rows(&f, &hist)[0];
    assert_eq!((r.headroom_gb, r.growth_gb_per_day, r.days_to_limit), (Some(150.0), Some(5.0), Some(30)));
}

#[test]
fn capacity_a_backup_drive_or_a_full_drive_is_not_offered_as_a_place_to_put_things() {
    let backup = with(|e| {
        e.serial = st("S2");
        e.name = st("Backup");
        e.volumes = st("L: Backup");
        e.kind = st("HDD");
    });
    let full = with(|e| {
        e.serial = st("S3");
        e.name = st("Full");
        e.volumes = st("H: Full");
    });
    let mut cfg = Config::default();
    cfg.drives.insert("S2".to_string(), DriveCfg { expected: st("offline"), ..Default::default() });
    let f = Case::new(vec![drive(), backup, full]).live(vec![vol("R", 1000.0, 800.0), vol("L", 1000.0, 900.0), vol("H", 1000.0, 50.0)]).cfg(cfg).run();
    let rows = capacity::rows(&f, &BTreeMap::new());
    assert_eq!(fits(&rows, 100.0).iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["Library"]);
}

#[test]
fn capacity_a_size_equal_to_the_headroom_fits() {
    let f = used_drive(1000.0, 300.0); // headroom 150
    let rows = capacity::rows(&f, &BTreeMap::new());
    assert_eq!(fits(&rows, 150.0).len(), 1, "exactly the headroom fits");
    assert_eq!(fits(&rows, 150.1).len(), 0);
}

#[test]
fn capacity_a_drive_that_is_not_connected_has_no_row() {
    let f = Case::new(vec![drive()]).live(vec![]).run();
    assert!(capacity::rows(&f, &BTreeMap::new()).is_empty());
}

// ================================================================================================================================ second independent review

#[test]
fn finding_1_an_empty_string_where_a_number_belongs_does_not_lose_the_record() {
    // The inventory holds "UsedGB": "" when it does not know; 7 of the 14 real inventory entries do
    let e: InventoryEntry = serde_json::from_str(r#"{"Serial":"S9","Name":"Real","Volumes":"R: x","UsedGB":"","FreeGB":"","SizeGB":"931.5","Connected":"True","DiskIds":["1943337720"],"SmartDate":"2026-10-27 08:00","SmartSummary":"realloc 0, hours 5","SmartHealth":"PASSED"}"#).unwrap();
    assert_eq!((e.used_gb, e.free_gb, e.size_gb, e.connected), (None, None, Some(931.5), Some(true)));
    assert_eq!(e.disk_ids, ["1943337720"]);
    let g: GuardSet =
        serde_json::from_str(r#"{"name":"A","tier":"1","status":"DIVERGED","haveSound":"1","wanted":2,"problems":null,"sensitive":"false"}"#).unwrap();
    assert_eq!((g.tier, g.have_sound, g.sensitive, g.problems.len()), (Some(1), Some(1), false, 0));
    let h: HistoryRecord = serde_json::from_str(r#"{"serial":"S1","usedGB":"","freeGB":null,"smartDate":"2026-10-25 08:00","summary":"realloc 0"}"#).unwrap();
    assert_eq!((h.used_gb, h.free_gb), (None, None));
    let v: LiveVolume = serde_json::from_str(r#"{"Letter":"R","SizeGB":"","BitLocker":"2","DiskNumber":"3"}"#).unwrap();
    assert_eq!((v.size_gb, v.bitlocker, v.disk_number), (None, Some(2), Some(3)));
}

#[test]
fn finding_1_a_tier_1_set_that_needs_attention_is_not_lost_to_a_wrongly_typed_field() {
    let g: GuardSet = serde_json::from_str(r#"{"name":"A","tier":"1","status":"DIVERGED","problems":null}"#).unwrap();
    let f = Case::new(vec![drive()]).guard(vec![g]).run();
    assert_eq!(f.protection.needs_attention, Some(1));
}

#[test]
fn finding_1_a_source_with_skipped_items_says_so_in_the_alerts() {
    let mut c = Case::new(vec![drive()]);
    c.sources.inventory.warnings = vec!["2 inventory item(s) could not be understood and were left out (first problem: x)".to_string()];
    let f = c.run();
    assert!(f.alerts.iter().any(|a| a.text.starts_with("The drive inventory: 2 inventory item(s)")), "{:?}", f.alerts);
}

#[test]
fn finding_2_a_lone_old_previous_reading_is_still_compared_with() {
    // the backup HDD is read rarely: its only previous reading is 35 days old
    let hdd = |summary: &str| {
        with(|e| {
            e.smart_summary = Some(summary.to_string());
            e.prev_smart_summary = st("realloc 0, CRC 0, hours 100");
            e.prev_smart_date = st("2026-09-22 08:00");
        })
    };
    let d = first(Case::new(vec![hdd("realloc 8, CRC 0, hours 300")]));
    assert_eq!(d.verdict, "FAILING", "{}", texts(&d));
    assert!(texts(&d).contains("Reallocated sectors: 0 to 8 since 2026-09-22 08:00."), "{}", texts(&d));
    assert_eq!(first(Case::new(vec![hdd("realloc 0, CRC 50, hours 300")])).verdict, "WARN", "a CRC rise over the same gap is still a warning");
}

#[test]
fn finding_2_an_old_rise_stops_alerting_once_a_newer_reading_shows_the_count_unchanged() {
    let d = first(
        Case::new(vec![with(|e| e.smart_summary = st("realloc 2, hours 1,000"))])
            .hist("S1", vec![rec("2026-08-01 08:00", "realloc 0, hours 500"), rec("2026-10-20 08:00", "realloc 2, hours 900")]),
    );
    assert_eq!(d.verdict, "WATCH", "a rise 87 days ago is a standing count once a recent reading says 2: {}", texts(&d));
    let fall =
        first(Case::new(vec![with(|e| e.smart_summary = st("realloc 0, hours 1,000"))]).hist("S1", vec![rec("2026-10-25 08:00", "realloc 2, hours 960")]));
    assert_eq!(fall.verdict, "OK", "a counter that went down is not a rise");
}

#[test]
fn finding_6_the_rise_window_includes_exactly_thirty_days() {
    let hist = |old: &str| vec![rec(old, "realloc 0, hours 300"), rec("2026-10-26 08:00", "realloc 2, hours 990")];
    let current = || with(|e| e.smart_summary = st("realloc 2, hours 1,000"));
    assert_eq!(first(Case::new(vec![current()]).hist("S1", hist("2026-09-27 12:00"))).verdict, "FAILING", "exactly 30 days old is inside the window");
    assert_eq!(first(Case::new(vec![current()]).hist("S1", hist("2026-09-27 11:59"))).verdict, "WATCH", "a minute older is outside it");
}

#[test]
fn finding_6_the_hours_plausibility_slack_is_two_hours() {
    let drive_with_prev = |prev_date: &str| {
        with(|e| {
            e.smart_summary = st("realloc 3, hours 100");
            e.prev_smart_summary = st("realloc 0, hours 90");
            e.prev_smart_date = Some(prev_date.to_string());
        })
    };
    // 10 hours of power-on time since the previous reading, which is dated 8 h before the current one (08:00): 10 <= 8 + 2
    assert_eq!(first(Case::new(vec![drive_with_prev("2026-10-27 00:00")])).verdict, "FAILING");
    // dated 7 h before: 10 > 7 + 2, so the hours cannot be this drive's and the reading is ignored
    let d = first(Case::new(vec![drive_with_prev("2026-10-27 01:00")]));
    assert_eq!(d.verdict, "WATCH", "{}", texts(&d));
    assert!(texts(&d).contains("does not fit") || texts(&d).contains("do not fit this drive (100 h)"), "{}", texts(&d));
}

#[test]
fn finding_3_watch_reports_what_it_could_not_check() {
    let cfg = Config::default();
    let none = BTreeMap::new();
    let f = fleet_of(Case::new(vec![with(|e| e.smart_summary = st("Reallocated_Sector_Ct: 12"))]));
    assert_eq!(f.drives[0].verdict, "UNKNOWN");
    let issues = watch::check(&f, &cfg, 1.0, &none).0;
    assert!(issues.iter().any(|i| i.text.contains("summary not recognised")), "{issues:?}");
    let f = fleet_of(Case::new(vec![with(|e| {
        e.smart_health = st("");
        e.smart_summary = st("");
        e.smart_date = st("");
    })]));
    assert!(watch::check(&f, &cfg, 1.0, &none).0.iter().any(|i| i.text.contains("SMART: never read for this drive")));
    // a volume the inventory does not know is a watch issue too: status says "could not judge" (exit 4) and a scheduled run must not say less
    let f = fleet_of(Case::new(vec![drive()]).live(vec![vol("R", 931.5, 800.0), vol("Z", 8.0, 4.0)]));
    let issues = watch::check(&f, &cfg, 1.0, &none).0;
    assert!(issues.iter().any(|i| i.code == Code::DriveUnknown && i.subject == "Z"), "{issues:?}");
}

#[test]
fn finding_3_watch_reports_a_letter_taken_by_a_different_disk_even_when_the_drive_is_not_expected_online() {
    let mut other = vol("R", 931.5, 800.0);
    other.model = st("WDC WD10EZEX");
    let f = fleet_of(Case::new(vec![drive()]).live(vec![other]));
    assert!(watch::check(&f, &Config::default(), 1.0, &BTreeMap::new()).0.iter().any(|i| i.text.starts_with("R: belongs to another disk")));
}

#[test]
fn finding_4_two_drives_that_look_alike_are_told_apart_by_their_disk_ids() {
    let mk = |name: &str, letter: &str, id: &str| {
        with(|e| {
            e.serial = st("0000000012AB");
            e.name = st(name);
            e.volumes = Some(format!("{letter}: x"));
            e.disk_ids = vec![id.to_string()];
        })
    };
    let (g, j) = (mk("R drive", "R", "1943337720"), mk("J drive", "J", "4253136959"));
    assert_ne!(identity_key(&g), identity_key(&j), "same serial, model and size: only the disk id differs");
    let mut cfg = Config::default();
    cfg.drives.insert(identity_key(&j), DriveCfg { expected: st("offline"), ..Default::default() });
    let f = Case::new(vec![g.clone(), j.clone()]).live(vec![vol("R", 931.5, 800.0), vol("J", 931.5, 800.0)]).cfg(cfg).run();
    assert_eq!((f.drives[0].expected.as_str(), f.drives[1].expected.as_str()), ("any", "offline"), "a setting for J no longer leaks to R");
    // each drive gets its own key to file a setting under; two drives that cannot be told apart get none
    let k = model::config_key(&f, &f.drives[1]).unwrap();
    assert_eq!(k.key, identity_key(&j));
    let twin = Case::new(vec![mk("A", "R", ""), mk("B", "J", "")]).live(vec![vol("R", 931.5, 800.0), vol("J", 931.5, 800.0)]).run();
    let err = model::config_key(&twin, &twin.drives[0]).unwrap_err();
    assert!(err.contains("looks exactly like another drive"), "{err}");
}

#[test]
fn config_keys_use_the_plain_serial_when_it_is_unique_and_the_identity_when_it_is_shared() {
    let f = Case::new(vec![drive()]).run();
    let k = model::config_key(&f, &f.drives[0]).unwrap();
    assert_eq!(k.key, "S1");
    assert!(k.others.contains(&f.drives[0].identity), "an older identity-keyed entry must be folded in");
    let a = with(|e| e.serial = st("DUP"));
    let b = with(|e| {
        e.serial = st("DUP");
        e.model = st("Other");
        e.volumes = st("J: B");
        e.name = st("B");
    });
    let f = Case::new(vec![a, b]).live(vec![vol("R", 931.5, 800.0), vol("J", 931.5, 800.0)]).run();
    let k = model::config_key(&f, &f.drives[0]).unwrap();
    assert_eq!(k.key, f.drives[0].identity, "a serial that appears twice is shared even if it is not the bridge serial");
    assert!(k.others.contains(&"DUP".to_string()));
    assert!(model::serial_is_shared(&f, &f.drives[0]));
}

#[test]
fn ambiguous_serials_are_those_seen_twice_and_the_bridge_serial() {
    let one = model::ambiguous_serials(&[drive()]);
    assert!(one.contains("0000000012AB") && !one.contains("S1"));
    let two = model::ambiguous_serials(&[drive(), with(|e| e.volumes = st("J: B"))]);
    assert!(two.contains("S1"), "two entries with one serial");
}

#[test]
fn finding_7_a_foreign_disk_that_took_a_retired_entrys_letter_is_listed_and_judged() {
    let retired = with(|e| {
        e.model = st("Example SSD 1TB");
        e.connected = Some(false);
    });
    let mut foreign = vol("R", 1800.0, 900.0);
    foreign.model = st("Seagate Backup Plus");
    foreign.health = st("Unhealthy");
    let f = Case::new(vec![retired]).live(vec![foreign]).run();
    assert!(!f.drives[0].connected);
    assert!(texts(&f.drives[0]).contains("R: belongs to another disk"), "{}", texts(&f.drives[0]));
    let unknown = f.drives.iter().find(|d| d.serial.is_empty() && d.letters == ["R"]).expect("the foreign disk is listed as an unknown drive");
    assert_eq!(unknown.verdict, "FAILING", "Windows says it is Unhealthy");
    assert!(f.alerts.iter().any(|a| a.level == "fail" && a.text.contains("Windows volume health: R: is Unhealthy")), "{:?}", f.alerts);
}

#[test]
fn finding_7_an_unknown_volume_with_a_windows_warning_is_flagged_but_a_healthy_one_is_not_an_alert() {
    let mut warn = vol("Z", 8.0, 4.0);
    warn.health = st("Warning");
    let f = Case::new(vec![drive()]).live(vec![vol("R", 931.5, 800.0), warn]).run();
    let z = f.drives.iter().find(|d| d.letters == ["Z"]).unwrap();
    assert_eq!(z.verdict, "UNKNOWN");
    assert!(texts(z).contains("Windows volume health: Z: is Warning"));
    let f = Case::new(vec![drive()]).live(vec![vol("R", 931.5, 800.0), vol("Z", 8.0, 4.0)]).run();
    assert!(f.alerts.is_empty());
}

#[test]
fn finding_8_history_lines_are_matched_by_identity_and_a_drive_without_a_name_still_finds_its_own() {
    let a = with(|e| {
        e.serial = st("0000000012AB");
        e.name = None;
        e.model = st("Model A");
        e.volumes = st("R: A");
        e.smart_summary = st("realloc 3, hours 1,000");
    });
    let b = with(|e| {
        e.serial = st("0000000012AB");
        e.name = None;
        e.model = st("Model B");
        e.volumes = st("J: B");
        e.size_gb = Some(500.0);
        e.smart_summary = st("realloc 0, hours 1,000");
    });
    let (ka, kb) = (identity_key(&a), identity_key(&b));
    let mut r1 = rec("2026-10-26 08:00", "realloc 0, hours 990");
    (r1.serial, r1.id, r1.name) = ("0000000012AB".to_string(), ka.clone(), "Model A".to_string());
    let mut r2 = rec("2026-10-26 08:00", "realloc 9, hours 990");
    (r2.serial, r2.id, r2.name) = ("0000000012AB".to_string(), kb.clone(), "Model B".to_string());
    let f = Case::new(vec![a, b]).live(vec![vol("R", 931.5, 800.0), vol("J", 500.0, 400.0)]).hist("0000000012AB", vec![r1, r2]).run();
    assert_eq!(f.drives[0].verdict, "FAILING", "A rose from its own 0 to 3: {}", texts(&f.drives[0]));
    assert_eq!(f.drives[1].verdict, "OK", "B must not borrow A's history, nor A's 9");
    let mut legacy = rec("2026-10-26 08:00", "x");
    legacy.name = "Model A".to_string(); // an older line: a name, no identity
    let hist: BTreeMap<String, Vec<HistoryRecord>> = [("0000000012AB".to_string(), vec![legacy])].into();
    assert_eq!(model::records_for(&hist, "0000000012AB", &ka, "Model A", true).len(), 1, "a line without an id still matches a shared serial by name");
    assert_eq!(model::records_for(&hist, "0000000012AB", &ka, "someone else", true).len(), 0);
}

#[test]
fn finding_13_a_reading_with_an_unusable_date_is_not_ok() {
    for date in ["", "2025-10-27T08:00", "27/10/2025 08:00", "yesterday"] {
        let d = first(Case::new(vec![with(|e| e.smart_date = st(date))]));
        assert_eq!(d.verdict, "WARN", "{date:?}: {}", texts(&d));
        assert!(texts(&d).contains("SMART read date missing or unreadable"), "{date:?}");
    }
}

#[test]
fn finding_14_the_messages_read_cleanly() {
    let mut other = vol("R", 931.5, 800.0);
    other.model = st("WDC WD10EZEX");
    let f = Case::new(vec![drive()]).live(vec![other]).run();
    assert!(!texts(&f.drives[0]).contains("::"), "{}", texts(&f.drives[0]));
}

#[test]
fn finding_14_two_inventory_entries_claiming_one_connected_letter_are_both_warned() {
    let a = with(|e| e.name = st("First"));
    let b = with(|e| {
        e.name = st("Second");
        e.serial = st("S2");
    });
    let f = Case::new(vec![a, b]).run();
    assert!(f.drives.iter().all(|d| texts(d).contains("R: is claimed by 2 inventory entries.")), "{:?}", f.drives.iter().map(texts).collect::<Vec<_>>());
}

#[test]
fn the_identity_size_check_is_skipped_when_a_volume_reports_no_size() {
    // a locked volume may report no size: that is "unknown", not "a different disk"
    let mut locked = vol("R", 931.5, 800.0);
    locked.size_gb = None;
    assert!(first(Case::new(vec![drive()]).live(vec![locked])).connected);
}

#[test]
fn the_identity_size_share_is_sixty_percent() {
    assert!(!first(Case::new(vec![drive()]).live(vec![vol("R", 549.0, 400.0)])).connected, "58.9% of the disk");
    assert!(first(Case::new(vec![drive()]).live(vec![vol("R", 560.0, 400.0)])).connected, "60.1% of the disk");
}

#[test]
fn protection_counts_tier_2_and_ignores_tier_3() {
    let f = Case::new(vec![drive()]).guard(vec![set("T2", 2, "NEEDS COPY", false), set("T3", 3, "NEEDS COPY", false)]).run();
    assert_eq!(f.protection.needs_attention, Some(1), "tier 2 counts, tier 3 does not");
    assert!(f.alerts[0].text.contains("T2") && !f.alerts[0].text.contains("T3"));
}

#[test]
fn windows_health_unknown_or_healthy_is_not_a_finding() {
    for h in ["Unknown", "Healthy", "healthy", ""] {
        let mut v = vol("R", 931.5, 800.0);
        v.health = Some(h.to_string());
        let d = first(Case::new(vec![drive()]).live(vec![v]));
        assert!(d.findings.is_empty(), "{h:?}: {}", texts(&d));
    }
}

#[test]
fn watch_does_not_report_a_stale_reading_for_a_drive_that_is_not_connected() {
    let f = fleet_of(Case::new(vec![with(|e| e.smart_date = st("2026-10-01 08:00"))]).live(vec![]).cfg(expect("S1", "offline")));
    assert!(!f.drives[0].connected);
    let issues = watch::check(&f, &Config::default(), 1.0, &BTreeMap::new()).0;
    assert!(
        issues.iter().all(|i| i.code == Code::LiveEmpty),
        "an offline backup's old reading is expected, not an issue (an empty Windows answer is reported on its own): {issues:?}"
    );
}

// ------------------------------------------------------------------------------------------------------------ slice 1b: the account of what needs a look

use jbod_core::attention::Severity;

fn severities(f: &Fleet) -> Vec<(Severity, Code, String)> {
    f.summary.needs_attention.iter().map(|i| (i.severity, i.code, i.subject.clone())).collect()
}

#[test]
fn a_healthy_fleet_with_every_input_read_is_ok_and_may_say_so() {
    let f = Case::new(vec![drive()]).run();
    assert_eq!(f.summary.verdict, "OK");
    assert!(f.summary.can_state_ok && f.summary.ok_blocked_by.is_empty() && f.summary.needs_attention.is_empty());
    assert_eq!(f.summary.coverage.checked, ["inventory", "live", "events", "guard", "history"]);
    assert!(f.summary.coverage.not_checked.is_empty());
}

#[test]
fn a_warning_makes_the_verdict_attention_even_though_it_raises_no_alert() {
    let f = Case::new(vec![with(|e| e.smart_summary = st("realloc 0, temp 61, hours 9"))]).run();
    assert!(f.alerts.is_empty(), "a temperature warning is not an interruption: {:?}", f.alerts);
    assert_eq!(f.summary.verdict, "ATTENTION");
    assert!(!f.summary.can_state_ok);
    assert!(severities(&f).contains(&(Severity::Warn, Code::TemperatureHigh, "temp".to_string())));
    assert_eq!(f.summary.ok_blocked_by, ["temperature-high:temp (Library)"]);
}

#[test]
fn a_stale_reading_is_unknown_and_not_ok() {
    let f = Case::new(vec![with(|e| e.smart_date = st("2026-10-01 08:00"))]).run();
    assert_eq!(f.summary.verdict, "UNKNOWN");
    assert!(severities(&f).contains(&(Severity::Unknown, Code::SmartStale, String::new())));
    assert!(!f.summary.can_state_ok);
    assert_eq!(f.summary.unknowns.len(), 1);
    assert!(f.summary.freshness.oldest_smart_age_hours.unwrap() > 24.0 * 20.0);
}

#[test]
fn a_skipped_source_is_unknown_without_being_an_alert_and_is_listed_as_not_checked() {
    let mut case = Case::new(vec![drive()]);
    case.sources.live = SourceInfo::skipped("--no-live");
    let f = case.run();
    assert!(f.alerts.is_empty(), "{:?}", f.alerts);
    assert_eq!(f.summary.verdict, "UNKNOWN");
    assert!(severities(&f).contains(&(Severity::Unknown, Code::SourceSkipped, "live".to_string())));
    assert_eq!(f.summary.coverage.checked, ["inventory", "events", "guard", "history"]);
    assert_eq!(f.summary.coverage.not_checked[0].what, "live");
}

#[test]
fn an_unreadable_source_is_attention_and_not_checked() {
    let mut case = Case::new(vec![drive()]);
    case.sources.events = SourceInfo::failed("the event log could not be queried");
    let f = case.run();
    assert_eq!(f.summary.verdict, "ATTENTION");
    assert!(severities(&f).contains(&(Severity::Warn, Code::SourceUnreadable, "events".to_string())));
    assert!(f.summary.coverage.not_checked.iter().any(|n| n.what == "events" && n.why.contains("could not be queried")));
}

#[test]
fn standing_conditions_are_listed_but_do_not_withhold_ok() {
    let f = Case::new(vec![with(|e| {
        e.smart_summary = st("realloc 2, hours 1,000");
        e.prev_smart_summary = st("realloc 2, hours 990");
        e.prev_smart_date = st("2026-10-22 18:05");
    })])
    .live(vec![vol("R", 1000.0, 100.0)])
    .run();
    let standing: Vec<Code> = f.summary.needs_attention.iter().filter(|i| i.severity == Severity::Standing).map(|i| i.code).collect();
    assert!(standing.contains(&Code::BadBlocks) && standing.contains(&Code::OverGuardrail), "{standing:?}");
    assert_eq!(f.summary.verdict, "OK");
    assert!(f.summary.can_state_ok && f.summary.ok_blocked_by.is_empty());
}

#[test]
fn an_alert_is_part_of_the_account_with_its_own_severity() {
    let f = Case::new(vec![drive()]).live(vec![]).cfg(expect("S1", "online")).run();
    assert_eq!(f.summary.verdict, "ATTENTION");
    assert!(severities(&f).contains(&(Severity::Alert, Code::ExpectedOnlineMissing, String::new())));
    assert_eq!(f.summary.needs_attention[0].severity, Severity::Alert, "the worst come first");
}

#[test]
fn an_unlisted_volume_is_unknown_and_so_is_a_drive_without_a_reading() {
    let f = Case::new(vec![with(|e| {
        e.smart_summary = st("");
        e.smart_health = st("");
    })])
    .live(vec![vol("R", 931.5, 800.0), vol("M", 500.0, 400.0)])
    .run();
    let s = severities(&f);
    assert!(s.contains(&(Severity::Unknown, Code::DriveUnknown, "M".to_string())), "{s:?}");
    assert!(s.contains(&(Severity::Unknown, Code::SmartMissing, String::new())), "{s:?}");
    assert!(f.summary.coverage.not_checked.iter().any(|n| n.what == "smart: Library"));
}

/// Invariants over a spread of fleets: nothing that needs a look is missing from the account, and nothing unread is called OK.
#[test]
fn the_account_never_loses_an_alert_a_bad_drive_or_an_unread_input() {
    let summaries = [
        "realloc 0, hours 1,000",
        "realloc 3, hours 1,000",
        "realloc 0, CRC 9, hours 1,000",
        "realloc 0, temp 61, hours 1,000",
        "gibberish",
        "spare 4%, used 1%, hours 1,000",
        "",
    ];
    let dates = ["2026-10-27 08:00", "2026-10-01 08:00", "not a date"];
    let mut checked = 0;
    for summary in summaries {
        for date in dates {
            for (skip_live, break_events, live_health) in
                [(false, false, "Healthy"), (true, false, "Healthy"), (false, true, "Healthy"), (false, false, "Warning"), (false, false, "Unhealthy")]
            {
                let mut case = Case::new(vec![with(|e| {
                    e.smart_summary = st(summary);
                    e.smart_date = st(date);
                    e.prev_smart_summary = st("realloc 0, CRC 7, hours 8");
                    e.prev_smart_date = st("2026-10-22 18:05");
                })])
                .live(vec![LiveVolume { health: st(live_health), ..vol("R", 931.5, 800.0) }]);
                if skip_live {
                    case.sources.live = SourceInfo::skipped("--no-live");
                }
                if break_events {
                    case.sources.events = SourceInfo::failed("unreadable");
                }
                let f = case.run();
                let keys: Vec<(Code, &str, &str)> = f.summary.needs_attention.iter().map(|i| (i.code, i.subject.as_str(), i.drive_id.as_str())).collect();
                for a in &f.alerts {
                    assert!(keys.contains(&(a.code, a.subject.as_str(), a.drive_id.as_str())), "alert {a:?} missing from the account of {summary:?} {date:?}");
                }
                for d in &f.drives {
                    if matches!(d.verdict.as_str(), "FAILING" | "ALERT" | "WARN" | "STALE" | "UNKNOWN") {
                        assert!(
                            f.summary.needs_attention.iter().any(|i| i.drive_id == d.identity && i.severity != Severity::Standing),
                            "{} is {} but nothing lists it ({summary:?} {date:?})",
                            d.name,
                            d.verdict
                        );
                    }
                }
                let issues = watch::check(&f, &Config::default(), 1.0, &BTreeMap::new()).0;
                for i in issues.iter().filter(|i| !i.drive_id.is_empty() && i.code != Code::OfflineLeftOn) {
                    // "could not be checked" repackages the drive's own could-not-tell finding under watch's code
                    let listed = if i.code == Code::SmartUnchecked {
                        f.summary.unknowns.iter().any(|u| u.drive_id == i.drive_id)
                    } else {
                        keys.contains(&(i.code, i.subject.as_str(), i.drive_id.as_str()))
                    };
                    assert!(listed, "watch issue {i:?} missing from the account");
                }
                if f.sources.live.state != SourceState::Read || f.sources.events.state != SourceState::Read {
                    assert_ne!(f.summary.verdict, "OK", "an input was not read");
                    assert!(!f.summary.can_state_ok);
                }
                assert_eq!(f.summary.can_state_ok, f.summary.verdict == "OK");
                checked += 1;
            }
        }
    }
    assert_eq!(checked, summaries.len() * dates.len() * 5);
}

// ------------------------------------------------------------------------------------------------------------------ review of slices 1 and 2

#[test]
fn a_bad_block_count_with_no_earlier_reading_is_not_called_steady() {
    let f = Case::new(vec![with(|e| e.smart_summary = st("realloc 0, pending 50, hours 1,000"))]).run();
    assert_ne!(f.summary.verdict, "OK", "50 pending sectors seen for the first time must not read as a standing condition");
    assert!(severities(&f).contains(&(Severity::Unknown, Code::BadBlocks, "pending".to_string())), "{:?}", severities(&f));
}

#[test]
fn a_fleet_with_no_drives_or_no_volumes_from_windows_is_not_ok() {
    let f = Case::new(vec![]).live(vec![]).run();
    assert_eq!(f.summary.verdict, "UNKNOWN");
    assert!(severities(&f).iter().any(|(_, c, _)| *c == Code::NoDrives));
    let f = Case::new(vec![drive()]).live(vec![]).run();
    assert_eq!(f.summary.verdict, "UNKNOWN");
    assert!(severities(&f).iter().any(|(_, c, _)| *c == Code::LiveEmpty), "Windows returning no volumes is not a clean bill: {:?}", severities(&f));
    // an inventory-only run (live skipped) is already UNKNOWN for its own reason and does not also claim the query came back empty
    let mut case = Case::new(vec![drive()]).live(vec![]);
    case.sources.live = SourceInfo::skipped("--no-live");
    assert!(!severities(&case.run()).iter().any(|(_, c, _)| *c == Code::LiveEmpty));
}

#[test]
fn two_warnings_about_one_source_stay_two_entries() {
    let mut case = Case::new(vec![drive()]);
    case.sources.events.warnings = vec!["one item could not be read".to_string(), "another item could not be read".to_string()];
    let f = case.run();
    let subjects: Vec<&str> = f.summary.needs_attention.iter().filter(|i| i.code == Code::SourceWarning).map(|i| i.subject.as_str()).collect();
    assert_eq!(subjects, ["events#1", "events#2"]);
    assert_eq!(f.summary.ok_blocked_by.len(), 2);
}

#[test]
fn the_same_problem_on_two_drives_is_two_entries_and_the_worst_come_first() {
    let a = with(|e| e.smart_summary = st("realloc 0, temp 61, hours 9"));
    let b = with(|e| {
        e.serial = st("S2");
        e.name = st("Second");
        e.volumes = st("H: Second");
        e.smart_summary = st("realloc 0, temp 62, hours 9");
        e.smart_date = st("2026-10-26 08:00");
    });
    let f = Case::new(vec![a, b]).live(vec![vol("R", 931.5, 800.0), vol("H", 931.5, 800.0)]).run();
    let temps: Vec<&str> = f.summary.needs_attention.iter().filter(|i| i.code == Code::TemperatureHigh).map(|i| i.drive.as_str()).collect();
    assert_eq!(temps, ["Library", "Second"], "both drives keep their own entry");
    // the oldest reading is the older drive's, not the newest
    assert!((f.summary.freshness.oldest_smart_age_hours.unwrap() - 28.0).abs() < 0.01, "{:?}", f.summary.freshness);
    // worst first: an alert sorts before a warning whatever order the drives were found in
    let gone = with(|e| {
        e.serial = st("S3");
        e.name = st("Gone");
        e.volumes = st("M: Gone");
    });
    let warm = with(|e| e.smart_summary = st("realloc 0, temp 61, hours 9"));
    let g = Case::new(vec![warm, gone]).live(vec![vol("R", 931.5, 800.0)]).cfg(expect("S3", "online")).run();
    assert_eq!(g.summary.needs_attention[0].severity, Severity::Alert, "{:?}", severities(&g));
}

#[test]
fn a_drive_that_is_not_connected_does_not_set_the_oldest_reading() {
    let old = with(|e| {
        e.serial = st("S9");
        e.name = st("Shelf");
        e.volumes = st("M: Shelf");
        e.smart_date = st("2026-01-01 08:00");
    });
    let f = Case::new(vec![drive(), old]).live(vec![vol("R", 931.5, 800.0)]).run();
    assert!((f.summary.freshness.oldest_smart_age_hours.unwrap() - 4.0).abs() < 0.01, "{:?}", f.summary.freshness);
}

#[test]
fn a_previous_reading_that_belongs_to_another_drive_makes_the_verdict_unknown_not_ok() {
    let f = Case::new(vec![with(|e| {
        e.smart_summary = st("realloc 0, hours 1,000");
        e.prev_smart_summary = st("realloc 0, hours 22,000");
        e.prev_smart_date = st("2026-10-22 18:05");
    })])
    .run();
    assert_eq!(f.summary.verdict, "UNKNOWN", "{:?}", severities(&f));
    assert!(severities(&f).iter().any(|(sev, c, _)| *sev == Severity::Unknown && *c == Code::PreviousReadingIgnored));
}

#[test]
fn every_could_not_tell_reading_is_listed_as_not_checked() {
    for (summary, date, what) in [("gibberish", "2026-10-27 08:00", "unrecognised"), ("realloc 0, hours 9", "not a date", "unusable date")] {
        let f = Case::new(vec![with(|e| {
            e.smart_summary = st(summary);
            e.smart_date = st(date);
        })])
        .run();
        assert!(f.summary.coverage.not_checked.iter().any(|n| n.what == "smart: Library"), "{what}: {:?}", f.summary.coverage);
    }
}

#[test]
fn watch_agrees_with_the_account_for_life_used_an_unusable_date_a_twin_letter_and_a_blind_drive() {
    let cfg = Config::default();
    let none = BTreeMap::new();
    let used = fleet_of(Case::new(vec![with(|e| e.smart_summary = st("hours 1,000, used 92%"))]));
    assert!(watch::check(&used, &cfg, 1.0, &none).0.iter().any(|i| i.code == Code::LifeUsed), "92% of rated life used is a warning in status and in watch");
    let dated = fleet_of(Case::new(vec![with(|e| e.smart_date = st("garbage"))]));
    assert!(watch::check(&dated, &cfg, 1.0, &none).0.iter().any(|i| i.code == Code::SmartDateUnusable));
    let twin = with(|e| {
        e.serial = st("S2");
        e.name = st("Twin");
    });
    let dup = fleet_of(Case::new(vec![drive(), twin]));
    assert!(watch::check(&dup, &cfg, 1.0, &none).0.iter().any(|i| i.code == Code::DuplicateLetterClaim));
    let blind = fleet_of(Case::new(vec![with(|e| {
        e.serial = st("");
        e.smart_summary = st("");
        e.smart_health = st("");
        e.smart_date = st("");
    })]));
    assert!(watch::check(&blind, &cfg, 1.0, &none).0.iter().any(|i| i.code == Code::SmartMissing), "a drive with no serial and no reading is still reported");
}

// ---------------------------------------------------------------------------------------------------------------------- slice 3a: structured findings and steps

#[test]
fn the_temperature_finding_carries_its_reading_and_numbers() {
    let d = first(Case::new(vec![with(|e| e.smart_summary = st("realloc 0, temp 61, hours 9"))]));
    let f = d.findings.iter().find(|f| f.code == Code::TemperatureHigh).unwrap();
    assert_eq!(f.text, "Temperature: 61 C (reading of 2026-10-27 08:00; warn at 55 C).");
    assert_eq!((f.value, f.limit, f.basis, f.read_at.as_deref()), (Some(61.0), Some(55.0), Some(Basis::Reading), Some("2026-10-27 08:00")));
}

#[test]
fn the_stale_finding_carries_its_age_in_days_and_its_limit() {
    let d = first(Case::new(vec![with(|e| e.smart_date = st("2026-10-01 08:00"))]));
    let f = d.findings.iter().find(|f| f.code == Code::SmartStale).unwrap();
    assert!((f.value.unwrap() - 26.17).abs() < 0.01, "{:?}", f.value);
    assert_eq!((f.limit, f.read_at.as_deref()), (Some(7.0), Some("2026-10-01 08:00")));
    assert!(f.text.starts_with("SMART last read 2026-10-01 08:00 (26 d ago; limit 7 d)."), "{}", f.text);
}

#[test]
fn a_standing_condition_is_assigned_no_command_and_adds_none_to_next_steps() {
    let f = Case::new(vec![with(|e| {
        e.smart_summary = st("realloc 2, hours 1,000");
        e.prev_smart_summary = st("realloc 2, hours 990");
        e.prev_smart_date = st("2026-10-22 18:05");
    })])
    .live(vec![vol("R", 1000.0, 100.0)])
    .run();
    let standing: Vec<_> = f.summary.needs_attention.iter().filter(|i| i.severity == Severity::Standing).collect();
    assert!(standing.len() >= 2 && standing.iter().all(|i| i.steps.is_empty()), "{standing:?}");
    assert!(f.summary.next_steps.is_empty(), "{:?}", f.summary.next_steps);
}

#[test]
fn an_entry_names_the_steps_that_address_it_and_next_steps_counts_them() {
    let f = Case::new(vec![with(|e| e.smart_date = st("2026-10-01 08:00"))]).run();
    let stale = f.summary.needs_attention.iter().find(|i| i.code == Code::SmartStale).unwrap();
    assert_eq!(stale.steps, ["read-smart"]);
    assert_eq!(f.summary.next_steps.iter().map(|s| (s.id.as_str(), s.items)).collect::<Vec<_>>(), [("read-smart", 1)]);
}

// ------------------------------------------------------------------------------------------------------------------------ slice 6: explain

use jbod_core::explain::{self, RuleState};

fn explained(c: Case) -> (Fleet, explain::Explanation) {
    let cfg = c.cfg.clone();
    let f = c.run();
    let e = explain::explain(&f, &f.drives[0], &cfg);
    (f, e)
}

fn rule<'a>(e: &'a explain::Explanation, code: Code, subject: &str) -> &'a explain::Rule {
    e.rules.iter().find(|r| r.code == code && r.subject == subject).unwrap_or_else(|| panic!("no rule {code:?}/{subject}"))
}

#[test]
fn every_code_is_either_explained_or_marked_as_not_about_one_drive() {
    let mut all: Vec<Code> = explain::EXPLAINED.iter().chain(explain::NOT_PER_DRIVE.iter()).copied().collect();
    assert_eq!(all.len(), Code::ALL.len(), "a code is in both lists or in neither");
    all.sort();
    let mut want = Code::ALL.to_vec();
    want.sort();
    assert_eq!(all, want);
}

#[test]
fn a_drive_gets_a_row_for_every_explained_code() {
    let (_, e) = explained(Case::new(vec![drive()]));
    for code in explain::EXPLAINED {
        assert!(e.rules.iter().any(|r| r.code == code), "no row for {code:?}");
    }
    assert_eq!((e.passed + e.fired + e.not_run), e.rules.len());
}

#[test]
fn what_a_rule_measured_and_compared_with_is_stated() {
    let (_, e) = explained(Case::new(vec![with(|x| x.smart_summary = st("realloc 0, temp 61, hours 9"))]));
    let t = rule(&e, Code::TemperatureHigh, "temp");
    assert_eq!(t.state, RuleState::Fired);
    assert_eq!((t.measured.as_str(), t.compared_with.as_str()), ("61 C", "warn at 55 C"));
    assert_eq!(t.source, "SMART reading 2026-10-27 08:00 (4 h old)");
    let h = rule(&e, Code::SmartHealth, "");
    assert_eq!((h.state, h.measured.as_str(), h.compared_with.as_str()), (RuleState::Passed, "PASSED", "PASSED"));
}

#[test]
fn a_rule_that_could_not_run_says_why() {
    let (_, e) = explained(Case::new(vec![drive()]));
    let spare = rule(&e, Code::SpareLow, "spare");
    assert_eq!((spare.state, spare.reason.as_deref()), (RuleState::NotRun, Some("the counter is not in this reading")));
    let rose = rule(&e, Code::CounterRose, "crc");
    assert_eq!(rose.state, RuleState::NotRun);
    assert_eq!(rose.reason.as_deref(), Some("no earlier plausible reading to compare with"));
    let (_, away) = explained(Case::new(vec![drive()]).live(vec![]));
    assert_eq!(rule(&away, Code::SmartHealth, "").state, RuleState::NotRun);
    assert!(rule(&away, Code::SmartHealth, "").reason.as_deref().unwrap().contains("not connected"));
    assert_ne!(rule(&away, Code::ExpectedOnlineMissing, "").state, RuleState::NotRun, "the expectation rule still runs for a drive that is away");
}

#[test]
fn a_rising_counter_shows_what_it_was_compared_with() {
    let (_, e) = explained(Case::new(vec![with(|x| {
        x.smart_summary = st("realloc 8, CRC 0, hours 1,000");
        x.prev_smart_summary = st("realloc 0, CRC 0, hours 900");
        x.prev_smart_date = st("2026-10-22 18:05");
    })]));
    let r = rule(&e, Code::CounterRose, "realloc");
    assert_eq!((r.state, r.measured.as_str(), r.compared_with.as_str()), (RuleState::Fired, "8", "0 on 2026-10-22 18:05"));
    assert!(e.reading.baseline.iter().any(|b| b.counter == "realloc" && b.value == 0 && b.since == "2026-10-22 18:05"), "{:?}", e.reading.baseline);
    assert_eq!((e.reading.previous.as_str(), e.reading.previous_summary.as_str()), ("2026-10-22 18:05", "realloc 0, CRC 0, hours 900"));
}

#[test]
fn the_settings_that_applied_say_where_they_came_from() {
    let mut cfg = Config::default();
    cfg.drives.insert("S1".to_string(), DriveCfg { expected: st("offline"), bay: Some(3), limit_percent: Some(70.0), ..Default::default() });
    let (_, e) = explained(Case::new(vec![drive()]).cfg(cfg));
    assert_eq!((e.config.expected.as_str(), e.config.expected_from.as_str()), ("offline", "config.json, key S1"));
    assert_eq!((e.config.limit_percent, e.config.limit_from.as_str()), (Some(70.0), "config.json, key S1"));
    assert_eq!((e.config.bay, e.config.bay_confirmed), (Some(3), false));
    let (_, plain) = explained(Case::new(vec![drive()]));
    assert_eq!((plain.config.expected_from.as_str(), plain.config.limit_from.as_str()), ("default", "default for a ssd drive"));
    assert!(plain.config.key.is_none());
}

#[test]
fn the_counters_in_the_reading_are_defined_and_never_given_a_cause() {
    let (_, e) = explained(Case::new(vec![with(|x| x.smart_summary = st("realloc 0, CRC 7, temp 40, hours 9"))]));
    let names: Vec<&str> = e.reference.iter().map(|(n, _)| n.as_str()).collect();
    assert!(names.contains(&"Interface CRC errors") && names.contains(&"Reallocated sectors") && names.contains(&"Temperature"), "{names:?}");
    for (_, text) in &e.reference {
        let low = text.to_lowercase();
        for banned in ["cable", "bridge", "because", "caused", "replace", "back up", "should"] {
            assert!(!low.contains(banned), "`{text}` contains `{banned}`");
        }
    }
}

/// The explain view cannot disagree with the verdict: every finding of a drive is a fired rule, and the worst fired rule is the drive's verdict.
#[test]
fn the_rules_that_fired_are_the_findings_and_add_up_to_the_verdict() {
    let summaries = [
        "realloc 0, hours 1,000",
        "realloc 3, hours 1,000",
        "realloc 0, CRC 9, hours 1,000",
        "realloc 0, temp 61, hours 1,000",
        "gibberish",
        "spare 4%, used 1%, hours 1,000",
        "hours 1,000, used 95%",
        "",
    ];
    let dates = ["2026-10-27 08:00", "2026-10-01 08:00", "not a date"];
    let mut checked = 0;
    for summary in summaries {
        for date in dates {
            for (live_health, expect_online, away) in
                [("Healthy", false, false), ("Warning", false, false), ("Unhealthy", false, false), ("Healthy", true, true)]
            {
                let cfg = if expect_online { expect("S1", "online") } else { Config::default() };
                let mut case = Case::new(vec![with(|e| {
                    e.smart_summary = st(summary);
                    e.smart_date = st(date);
                    e.prev_smart_summary = st("realloc 0, CRC 7, hours 8");
                    e.prev_smart_date = st("2026-10-22 18:05");
                })])
                .cfg(cfg.clone())
                .live(if away { vec![] } else { vec![LiveVolume { health: st(live_health), ..vol("R", 931.5, 100.0) }] });
                case.guard = vec![set("A", 1, "OK", false)];
                let f = case.run();
                let d = &f.drives[0];
                let e = explain::explain(&f, d, &cfg);
                assert_eq!(e.passed + e.fired + e.not_run, e.rules.len());
                for finding in &d.findings {
                    let hit = e.rules.iter().any(|r| {
                        r.state == RuleState::Fired
                            && r.code == finding.code
                            && (r.subject == finding.subject || !matches!(finding.code, Code::BadBlocks | Code::CounterRose | Code::WindowsHealth))
                    });
                    assert!(hit, "finding {:?} of {summary:?} {date:?} has no fired rule", finding.code);
                }
                if d.connected {
                    let from_rules = explain::verdict_from_rules(&e.rules);
                    let expect_verdict = if d.verdict == "UNKNOWN" { "OK" } else { d.verdict.as_str() };
                    assert_eq!(
                        from_rules,
                        expect_verdict,
                        "{summary:?} {date:?}: findings {:?}",
                        d.findings.iter().map(|x| (x.code, x.level.clone())).collect::<Vec<_>>()
                    );
                }
                checked += 1;
            }
        }
    }
    assert_eq!(checked, summaries.len() * dates.len() * 4);
}

// ------------------------------------------------------------------------------------------------------------------ review 3: what the fixes pin

#[test]
fn watch_reports_windows_returning_nothing_and_a_fleet_with_no_drive() {
    let none = BTreeMap::new();
    let empty_live = fleet_of(Case::new(vec![drive()]).live(vec![]));
    assert!(watch::check(&empty_live, &Config::default(), 1.0, &none).0.iter().any(|i| i.code == Code::LiveEmpty));
    let no_drives = fleet_of(Case::new(vec![]).live(vec![]));
    assert!(watch::check(&no_drives, &Config::default(), 1.0, &none).0.iter().any(|i| i.code == Code::NoDrives));
}

#[test]
fn an_entry_keeps_one_id_in_status_and_in_watch() {
    let f = fleet_of(Case::new(vec![with(|e| e.smart_summary = st("Reallocated_Sector_Ct: 12"))]));
    let from_items = notify::issues_from_items(&f);
    let from_watch = notify::issues_from_alerts(&f, &watch::check(&f, &Config::default(), 1.0, &BTreeMap::new()).0);
    let id = |v: &[notify::Issue], code: Code| v.iter().find(|i| i.code == code).map(|i| i.id.clone());
    assert!(id(&from_items, Code::SmartUnrecognised).is_some());
    assert_eq!(id(&from_items, Code::SmartUnrecognised), id(&from_watch, Code::SmartUnrecognised));
}

use jbod_core::notify;

#[test]
fn the_planner_gets_the_number_of_the_right_counter_and_the_count_of_storage_events() {
    let f = fleet_of(
        Case::new(vec![with(|e| {
            e.smart_summary = st("realloc 0, pending 5, CRC 9, hours 1,000");
            e.prev_smart_summary = st("realloc 0, pending 1, CRC 7, hours 900");
            e.prev_smart_date = st("2026-10-22 18:05");
        })])
        .events(&[("disk 153", 2), ("UASPStor 129", 3), ("Microsoft-Windows-Ntfs 98", 40)]),
    );
    let issues = notify::issues_from_items(&f);
    let value = |code: Code, subject: &str| issues.iter().find(|i| i.code == code && i.subject == subject).and_then(|i| i.value);
    assert_eq!(value(Code::CounterRose, "crc"), Some(9.0));
    assert_eq!(value(Code::CounterRose, "pending"), Some(5.0), "each counter has its own number");
    assert_eq!(value(Code::StorageTrouble, ""), Some(5.0), "only the events that count as trouble are summed");
}

#[test]
fn an_acknowledgement_of_a_stale_reading_holds_for_that_reading_and_not_for_the_next() {
    let stale = |date: &str| {
        let f = fleet_of(Case::new(vec![with(|e| e.smart_date = st(date))]));
        notify::issues_from_items(&f).into_iter().find(|i| i.code == Code::SmartStale).unwrap()
    };
    let (a, later_hour) = (stale("2026-10-01 08:00"), stale("2026-10-01 08:00"));
    assert_eq!(a.value, None, "its age rises every hour and must not make an acknowledgement lapse");
    let ack = notify::make_ack(&a, 0, "now", "later", 3 * 86_400, "").unwrap();
    assert_eq!(ack.basis_at_ack.as_deref(), Some("2026-10-01 08:00"));
    let acks = notify::Acks { acks: vec![ack], ..Default::default() };
    let p = notify::plan(&[later_hour], &acks, &notify::NotifyState::default(), 100, 100);
    assert_eq!(p.acknowledged.len(), 1, "the same reading is still the one acknowledged");
    let p = notify::plan(&[stale("2026-10-05 08:00")], &acks, &notify::NotifyState::default(), 100, 100);
    assert!(p.acknowledged.is_empty() && p.reopened.len() == 1, "a newer reading that is also stale is a new finding");
}

#[test]
fn the_files_the_suite_needs_to_read_cannot_be_acknowledged() {
    for code in [Code::ConfigDamaged, Code::AcksDamaged] {
        let i = notify::Issue::new(code, "warn", "x", "", "", "damaged", None);
        let err = notify::make_ack(&i, 0, "now", "later", 86_400, "").unwrap_err();
        assert!(err.contains("cannot be acknowledged"), "{err}");
        let forged = notify::Ack { id: i.id.clone(), key: i.key.clone(), expires_at_epoch: 1_000_000, ..Default::default() };
        let p = notify::plan(&[i], &notify::Acks { acks: vec![forged], ..Default::default() }, &notify::NotifyState::default(), 10, 10);
        assert!(p.acknowledged.is_empty(), "an acknowledgement written by hand does not hide it either");
    }
}

#[test]
fn explain_has_a_rule_for_a_letter_two_entries_claim_and_shows_it_fired() {
    let a = drive();
    let b = with(|e| {
        e.serial = st("S2");
        e.name = st("Twin");
    });
    let f = Case::new(vec![a, b]).run();
    let e = explain::explain(&f, &f.drives[0], &Config::default());
    let r = rule(&e, Code::DuplicateLetterClaim, "R");
    assert_eq!(r.state, RuleState::Fired);
    assert!(r.measured.contains("R: is claimed by 2 inventory entries"), "{}", r.measured);
    assert_eq!(
        explain::verdict_from_rules(&e.rules),
        "OK",
        "a note, like the model's own finding, does not raise the verdict: {:?}",
        e.rules.iter().filter(|r| r.state == RuleState::Fired).map(|r| (r.code, r.level.clone())).collect::<Vec<_>>()
    );
    let (_, plain) = explained(Case::new(vec![drive()]));
    assert_eq!(rule(&plain, Code::DuplicateLetterClaim, "R").state, RuleState::Passed);
}

#[test]
fn a_drive_with_no_reading_runs_none_of_the_smart_rules_and_an_unlisted_volume_says_why() {
    let (_, e) = explained(Case::new(vec![with(|x| {
        x.smart_summary = st("");
        x.smart_health = st("");
        x.smart_date = st("2026-01-01 08:00");
    })]));
    let stale = rule(&e, Code::SmartStale, "");
    assert_eq!(
        (stale.state, stale.reason.as_deref()),
        (RuleState::NotRun, Some("there is no reading to age")),
        "a date with no reading is not a reading that passed"
    );
    let f = Case::new(vec![drive()]).live(vec![vol("R", 931.5, 800.0), vol("M", 500.0, 400.0)]).run();
    let unknown = f.drives.iter().find(|d| d.letters == ["M"]).unwrap();
    let e = explain::explain(&f, unknown, &Config::default());
    let health = rule(&e, Code::SmartHealth, "");
    assert_eq!(health.state, RuleState::NotRun);
    assert!(health.reason.as_deref().unwrap().contains("no record of this drive"), "{:?}", health.reason);
}

#[test]
fn a_windows_health_rule_that_fired_measures_what_windows_said() {
    let f = Case::new(vec![drive()]).live(vec![LiveVolume { health: st("Warning"), ..vol("R", 931.5, 800.0) }]).run();
    let e = explain::explain(&f, &f.drives[0], &Config::default());
    let r = rule(&e, Code::WindowsHealth, "R");
    assert_eq!(r.state, RuleState::Fired);
    assert!(r.measured.contains("is Warning"), "{}", r.measured);
}

#[test]
fn tier_one_means_protection_and_windows_health_even_as_warnings() {
    assert_eq!(notify::tier_of(Code::ProtectionShort, "warn"), notify::Tier::T1);
    assert_eq!(notify::tier_of(Code::WindowsHealth, "warn"), notify::Tier::T1);
    assert_eq!(notify::tier_of(Code::StorageTrouble, "warn"), notify::Tier::T1);
    assert_eq!(notify::tier_of(Code::DifferentDiskAtLetter, "warn"), notify::Tier::T1);
}

#[test]
fn an_acknowledgement_that_has_expired_or_covers_a_failure_never_counts_as_lapsed() {
    let rose = notify::Issue::new(Code::CounterRose, "warn", "crc", "A", "id-A", "rose", Some(9.0));
    let ack = |value: f64, until: i64| notify::Ack {
        id: rose.id.clone(),
        key: rose.key.clone(),
        expires_at_epoch: until,
        value_at_ack: Some(value),
        ..Default::default()
    };
    let expired =
        notify::plan(std::slice::from_ref(&rose), &notify::Acks { acks: vec![ack(7.0, 50)], ..Default::default() }, &notify::NotifyState::default(), 100, 100);
    assert!(expired.reopened.is_empty(), "an expired acknowledgement is not reopened, it is simply over");
    let fail = notify::Issue::new(Code::CounterRose, "fail", "realloc", "A", "id-A", "rose", Some(9.0));
    let forged = notify::Ack { id: fail.id.clone(), key: fail.key.clone(), expires_at_epoch: 1_000, value_at_ack: Some(1.0), ..Default::default() };
    let p = notify::plan(&[fail], &notify::Acks { acks: vec![forged], ..Default::default() }, &notify::NotifyState::default(), 100, 100);
    assert!(p.reopened.is_empty() && p.acknowledged.is_empty());
}

// ----------------------------------------------------------------------------------------------------------------------------- link counters (docs/MIGRATION.md D45)

#[test]
fn link_counters_in_the_summary_are_read_and_their_growth_is_a_finding_while_a_first_reading_is_a_baseline() {
    // smartctl -x on R: on 2026-11-12: 1628 resets between command acceptance and completion, 2268 hardware resets, 118 power cycles
    let summary = "realloc 0, CRC 7, cmd resets 1628, hw resets 2268, power cycles 118, hours 13372";
    let first_reading = first(Case::new(vec![with(|e| e.smart_summary = st(summary))]));
    assert_eq!(first_reading.smart.counters["cmd_resets"], 1628);
    assert_eq!((first_reading.smart.counters["hw_resets"], first_reading.smart.counters["power_cycles"]), (2268, 118));
    assert!(!first_reading.findings.iter().any(|f| f.code == Code::CounterRose), "a first reading is a baseline: {}", texts(&first_reading));
    // the next reading, a week later (the fixture drive was read on 2026-10-27)
    let later = first(Case::new(vec![with(|e| {
        e.smart_summary = st("realloc 0, CRC 7, cmd resets 1700, hw resets 2268, power cycles 120, hours 13540");
        e.prev_smart_summary = st(summary);
        e.prev_smart_date = st("2026-10-20 08:00");
    })]));
    let rose: Vec<&str> = later.findings.iter().filter(|f| f.code == Code::CounterRose).map(|f| f.subject.as_str()).collect();
    assert_eq!(rose, ["cmd_resets"], "only what grew: hardware resets are level and power cycles are not trouble: {}", texts(&later));
    assert!(texts(&later).contains("Resets between command acceptance and completion: 1628 to 1700 since 2026-10-20 08:00."), "{}", texts(&later));
    assert_eq!(later.verdict, "WARN");
}

#[test]
fn link_counter_growth_is_remembered_in_history_like_any_other_counter() {
    let d = first(
        Case::new(vec![with(|e| e.smart_summary = st("realloc 0, cmd resets 1700, hw resets 2300, hours 13540"))])
            .hist("S1", vec![rec("2026-10-20 08:00", "realloc 0, cmd resets 1628, hw resets 2268, hours 13400")]),
    );
    let rose: Vec<&str> = d.findings.iter().filter(|f| f.code == Code::CounterRose).map(|f| f.subject.as_str()).collect();
    assert_eq!(rose, ["cmd_resets", "hw_resets"], "{}", texts(&d));
}
