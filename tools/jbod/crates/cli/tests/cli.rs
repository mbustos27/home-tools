//! The command line end to end, with every source replaced by a fixture file and a fixed "now". The Python suite's CLI tests are ported, then the findings that show at this level.
use std::fs;
use std::path::PathBuf;

use assert_cmd::Command;
use serde_json::{Value, json};
use tempfile::TempDir;

struct Fx {
    dir: TempDir,
}

fn seeded_state() -> String {
    let now = NOW_EPOCH;
    json!({"v": 1, "firstCaptureEpoch": now - 3 * 86_400, "lastCaptureEpoch": now - 3600, "lastCaptureAt": "2026-10-27T11:00:00",
        "coveredFromEpoch": now - 20 * 86_400, "coveredFromAt": "2026-10-07T12:00:00", "logOldestEpoch": now - 20 * 86_400, "channels": []})
    .to_string()
}

/// The fixed "now" of every test (2026-10-27 12:00, read as UTC) in seconds.
const NOW_EPOCH: i64 = 20_753 * 86_400 + 12 * 3600;

fn entry(serial: &str, name: &str, volumes: &str, kind: &str, connected: bool) -> Value {
    json!({"Model": "Samsung SSD 850 PRO 1TB", "Serial": serial, "Type": kind, "SizeGB": 931.5, "Connection": "USB dock", "Role": "library", "Volumes": volumes, "Connected": connected,
        "Name": name, "UsedGB": 100.0, "FreeGB": 800.0, "SmartHealth": "PASSED", "SmartDate": "2026-10-27 08:00",
        "SmartSummary": "realloc 0, uncorrectable 0, runtime bad blocks 0, CRC 0, hours 1,000", "PrevSmartSummary": "", "PrevSmartDate": "", "Verdict": "Healthy"})
}

fn vol(letter: &str) -> Value {
    json!({"Letter": letter, "Label": "Library", "FileSystem": "NTFS", "SizeGB": 931.5, "FreeGB": 800.0, "DiskNumber": 3, "Bus": "USB", "Health": "Healthy", "BitLocker": 2})
}

impl Fx {
    fn new() -> Fx {
        let fx = Fx { dir: tempfile::tempdir().unwrap() };
        fx.put("inv.json", &json!([entry("S1", "Library", "R: Library", "SATA SSD", true), entry("S2", "Backup HDD", "L: Backup HDD", "HDD", false)]));
        fx.put("live.json", &json!([vol("R")]));
        fx.put("ev.json", &json!([]));
        fx.put("g.json", &json!([{"name": "Docs", "tier": 1, "status": "OK", "haveSound": 2, "wanted": 2}]));
        fx.put("drops-events.json", &json!([]));
        fx.seed_ledger();
        fx
    }
    /// A drop ledger that was kept an hour before the fixed "now" and holds nothing: a PC whose scheduled check has been running. A test about a missing ledger calls `no_ledger`.
    fn seed_ledger(&self) {
        fs::create_dir_all(self.home()).unwrap();
        fs::write(self.home().join("drops.jsonl"), "").unwrap();
        fs::write(self.home().join("drops-state.json"), seeded_state()).unwrap();
    }
    /// True when the state folder holds exactly what `new` put there: a command that "writes nothing" left it alone.
    fn home_is_untouched(&self) -> bool {
        let mut names: Vec<String> =
            fs::read_dir(self.home()).map(|d| d.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_string()).collect()).unwrap_or_default();
        names.sort();
        names == ["drops-state.json", "drops.jsonl"]
            && fs::read_to_string(self.home().join("drops-state.json")).is_ok_and(|t| t == seeded_state())
            && fs::read_to_string(self.home().join("drops.jsonl")).is_ok_and(|t| t.is_empty())
    }
    fn no_ledger(&self) {
        let _ = fs::remove_file(self.home().join("drops.jsonl"));
        let _ = fs::remove_file(self.home().join("drops-state.json"));
    }
    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }
    fn put(&self, name: &str, v: &Value) {
        fs::write(self.path(name), v.to_string()).unwrap();
    }
    fn home(&self) -> PathBuf {
        self.path("home")
    }
    fn cmd(&self) -> Command {
        let mut c = Command::cargo_bin("jbod").unwrap();
        c.env_clear()
            .env("JBOD_HOME", self.home())
            .env("JBOD_INVENTORY", self.path("inv.json"))
            .env("JBOD_LIVE_FILE", self.path("live.json"))
            .env("JBOD_EVENTS_FILE", self.path("ev.json"))
            .env("JBOD_GUARD_FILE", self.path("g.json"))
            .env("JBOD_DROPS_FILE", self.path("drops-events.json"))
            .env("JBOD_PROGRAM", r"C:\Program Files\jbod\jbod.exe")
            .env("JBOD_NOW", "2026-10-27 12:00")
            .env("JBOD_TOAST_FILE", self.path("toasts.jsonl"));
        c
    }
    fn run(&self, args: &[&str]) -> (i32, String) {
        let out = self.cmd().args(args).output().unwrap();
        (out.status.code().unwrap_or(-1), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    }
    fn config(&self) -> Value {
        serde_json::from_str(&fs::read_to_string(self.home().join("config.json")).unwrap()).unwrap()
    }
}

#[test]
fn status_json_has_the_documented_shape() {
    let fx = Fx::new();
    let (code, out) = fx.run(&["status", "--json"]);
    assert_eq!(code, 0, "{out}");
    let f: Value = serde_json::from_str(&out).unwrap();
    // a consumer reads the keys it needs and ignores the rest: new keys are additive, so this lists what must stay
    for key in [
        "acknowledged",
        "alerts",
        "canStateOk",
        "coverage",
        "drives",
        "events",
        "freshness",
        "generatedAt",
        "generatedAtEpoch",
        "lastCheck",
        "drops",
        "needsAttention",
        "okBlockedBy",
        "protection",
        "schemaVersion",
        "sources",
        "tool",
        "unknowns",
        "verdict",
    ] {
        assert!(f.get(key).is_some(), "the key {key} is missing from {out}");
    }
    let names: Vec<_> = f["drives"].as_array().unwrap().iter().map(|d| d["name"].as_str().unwrap().to_string()).collect();
    assert_eq!(names, ["Library", "Backup HDD"]);
    assert_eq!(f["generatedAt"], "2026-10-27T12:00:00");
}

#[test]
fn status_json_carries_a_schema_version_a_tool_and_an_epoch() {
    let fx = Fx::new();
    let f: Value = serde_json::from_str(&fx.run(&["status", "--json"]).1).unwrap();
    assert_eq!(f["schemaVersion"], 1);
    assert_eq!(f["tool"]["name"], "jbod");
    assert!(!f["tool"]["version"].as_str().unwrap().is_empty(), "the version comes from the crate");
    // under the fixed clock the epoch is the fixed time read as UTC: 2026-10-27 12:00 is day 20,753
    assert_eq!(f["generatedAtEpoch"], 20_753 * 86_400 + 12 * 3600);
    for d in f["drives"].as_array().unwrap() {
        assert!(!d["id"].as_str().unwrap().is_empty(), "every drive has an id a consumer can key on: {d}");
    }
    for name in ["inventory", "live", "events", "guard"] {
        assert_eq!(f["sources"][name]["state"], "read", "{name}");
    }
}

#[test]
fn a_skipped_source_and_an_unreadable_one_are_told_apart_by_state() {
    let fx = Fx::new();
    let f: Value = serde_json::from_str(&fx.run(&["status", "--json", "--no-live"]).1).unwrap();
    assert_eq!(f["sources"]["live"]["state"], "skipped");
    assert_eq!(f["sources"]["events"]["state"], "skipped");
    assert_eq!(f["sources"]["inventory"]["state"], "read");
}

#[test]
fn alerts_carry_a_code_a_subject_and_the_drive_id() {
    let fx = Fx::new();
    assert_eq!(fx.run(&["expect", "L", "online"]).0, 0);
    let f: Value = serde_json::from_str(&fx.run(&["status", "--json"]).1).unwrap();
    let a = f["alerts"].as_array().unwrap().iter().find(|a| a["code"] == "expected-online-missing").expect("the missing drive raises its code");
    assert_eq!(a["drive"], "Backup HDD");
    assert!(!a["driveId"].as_str().unwrap().is_empty());
    assert_eq!(a["subject"], "");
}

#[test]
fn status_strict_exits_1_only_when_there_is_an_alert() {
    let fx = Fx::new();
    assert_eq!(fx.run(&["status", "--strict"]).0, 0);
    assert_eq!(fx.run(&["expect", "L", "online"]).0, 0);
    let (code, out) = fx.run(&["status", "--strict"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("Expected online. Not connected"), "{out}");
}

#[test]
fn expect_resolves_a_drive_by_letter_name_or_serial() {
    let fx = Fx::new();
    for target in ["R", "r:", "Library", "S1"] {
        let (code, out) = fx.run(&["expect", target, "online"]);
        assert_eq!(code, 0, "{target}: {out}");
    }
    let (code, out) = fx.run(&["expect", "nothing", "online"]);
    assert_ne!(code, 0);
    assert!(out.contains("exactly one drive"), "{out}");
    assert_eq!(fx.run(&["expect", "R", "sometimes"]).0, 2, "a bad state is a usage error");
}

#[test]
fn bays_records_refuses_a_duplicate_and_confirms() {
    let fx = Fx::new();
    let (code, out) = fx.run(&["bays", "--set", "1", "R"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("not yet confirmed"));
    let (code, out) = fx.run(&["bays", "--set", "1", "Backup HDD"]);
    assert_ne!(code, 0);
    assert!(out.contains("already recorded"), "{out}");
    assert_eq!(fx.run(&["bays", "--confirm", "1"]).0, 0);
    let listing = fx.run(&["bays"]).1;
    assert!(listing.contains("bay 1   Library"), "{listing}");
    assert!(!listing.contains("1?"), "a confirmed bay has no question mark");
    assert_eq!(fx.config()["drives"]["S1"], json!({"bay": 1, "bayConfirmed": true}));
}

#[test]
fn confirming_an_empty_bay_is_refused() {
    let fx = Fx::new();
    let (code, out) = fx.run(&["bays", "--confirm", "2"]);
    assert_ne!(code, 0);
    assert!(out.contains("no drive is recorded"), "{out}");
}

#[test]
fn record_writes_the_history_once() {
    let fx = Fx::new();
    assert!(fx.run(&["record"]).1.contains("Recorded 2"), "both drives have a SMART reading");
    assert!(fx.run(&["record"]).1.contains("Recorded 0"));
}

#[test]
fn health_prints_the_counters() {
    let (code, out) = Fx::new().run(&["health"]);
    assert_eq!(code, 0);
    assert!(out.contains("realloc 0"), "{out}");
}

#[test]
fn watch_is_silent_when_quiet_and_all_is_well() {
    let fx = Fx::new();
    let (code, out) = fx.run(&["watch", "--quiet"]);
    assert_eq!((code, out.trim()), (0, ""));
    assert!(fx.run(&["watch"]).1.contains("nothing needs attention"));
}

#[test]
fn watch_exits_1_and_logs_when_something_is_wrong() {
    let fx = Fx::new();
    fx.run(&["expect", "L", "online"]);
    let (code, out) = fx.run(&["watch"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("1 issue(s)"), "{out}");
    assert!(fs::read_to_string(fx.home().join("watch.log")).unwrap().contains("1 issue(s)"));
}

#[test]
fn a_dry_run_writes_nothing() {
    let fx = Fx::new();
    fx.run(&["expect", "L", "online"]);
    let before: Vec<_> = fs::read_dir(fx.home()).unwrap().map(|e| e.unwrap().file_name()).collect();
    fx.run(&["watch", "--dry-run"]);
    let after: Vec<_> = fs::read_dir(fx.home()).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(before, after);
}

#[test]
fn capacity_lists_drives_and_what_fits() {
    let (code, out) = Fx::new().run(&["capacity", "--need", "100"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Library") && out.contains("100 GB would fit"), "{out}");
    assert!(out.split("would fit").nth(1).unwrap().contains("Library ("), "{out}");
}

#[test]
fn commands_that_are_not_ported_yet_say_so_and_exit_3() {
    for c in ["drill", "backup-day", "encrypt-check"] {
        let (code, out) = Fx::new().run(&[c]);
        assert_eq!(code, 3, "{c}");
        assert!(out.contains("not in the Rust version yet"), "{c}: {out}");
    }
}

#[test]
fn finding_8_a_damaged_config_is_loud_and_is_never_overwritten() {
    let fx = Fx::new();
    fx.run(&["expect", "L", "online"]);
    let bad = "{\"drives\": {\"S2\": {\"expected\": \"online\"},}";
    fs::write(fx.home().join("config.json"), bad).unwrap();
    let (code, out) = fx.run(&["watch", "--dry-run"]);
    assert_eq!(code, 1, "watch must not exit 0 while the expectations are not being applied: {out}");
    assert!(out.contains("config.json") && out.contains("damaged"), "{out}");
    assert!(fx.run(&["status"]).1.contains("config.json"), "status shows it too");
    let (code, out) = fx.run(&["expect", "R", "online"]);
    assert_ne!(code, 0, "{out}");
    assert!(out.contains("damaged"), "{out}");
    assert_eq!(fs::read_to_string(fx.home().join("config.json")).unwrap(), bad, "the damaged file is untouched");
}

#[test]
fn finding_13_the_text_view_says_where_connected_comes_from_and_shows_the_doctors_verdict() {
    let fx = Fx::new();
    let mut inv = vec![entry("S1", "Library", "R: Library", "SATA SSD", true), entry("S2", "Backup HDD", "L: Backup HDD", "HDD", false)];
    inv[0]["Verdict"] = json!("Failing: replace");
    fx.put("inv.json", &Value::Array(inv));
    let live = fx.run(&["status"]).1;
    assert!(live.contains("the inventory says \"Failing: replace\""), "{live}");
    let (_, offline) = fx.run(&["status", "--no-live"]);
    assert!(offline.contains("from the drive inventory, not from a live Windows query"), "{offline}");
}

#[test]
fn finding_15_a_drive_with_no_serial_gets_a_clear_error_not_a_crash() {
    let fx = Fx::new();
    fx.put("live.json", &json!([vol("R"), vol("Z")]));
    let (code, out) = fx.run(&["expect", "Z", "online"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("no serial of its own"), "{out}");
    assert!(!out.contains("panicked"), "{out}");
}

#[test]
fn finding_14_a_setting_for_a_drive_with_the_shared_bridge_serial_is_filed_under_its_identity_key() {
    let fx = Fx::new();
    let mut a = entry("0000000012AB", "R drive", "R: A", "SATA SSD", true);
    let mut b = entry("0000000012AB", "J drive", "J: B", "SATA SSD", true);
    a["Model"] = json!("Samsung SSD 850 PRO 1TB");
    b["Model"] = json!("Samsung SSD 840 EVO");
    b["SizeGB"] = json!(465.8);
    fx.put("inv.json", &json!([a, b]));
    let mut j = vol("J");
    j["SizeGB"] = json!(465.8);
    j["FreeGB"] = json!(300.0);
    fx.put("live.json", &json!([vol("R"), j]));
    assert_eq!(fx.run(&["expect", "J", "offline"]).0, 0);
    let cfg = fx.config();
    let keys: Vec<_> = cfg["drives"].as_object().unwrap().keys().cloned().collect();
    assert_eq!(keys, ["0000000012AB|samsungssd840evo|466"], "{cfg}");
    let status: Value = serde_json::from_str(&fx.run(&["status", "--json"]).1).unwrap();
    let expected: Vec<_> = status["drives"].as_array().unwrap().iter().map(|d| d["expected"].as_str().unwrap().to_string()).collect();
    assert_eq!(expected, ["any", "offline"], "the setting reached the J drive only");
}

#[test]
fn finding_2_a_letter_taken_by_another_disk_is_reported_by_status() {
    let fx = Fx::new();
    let mut backup = entry("S2", "Backup HDD", "E: System Reserved, L: Backup HDD", "HDD", false);
    backup["SizeGB"] = json!(500.1);
    backup["Model"] = json!("TOSHIBA HDWD110");
    fx.put("inv.json", &json!([entry("S1", "Library", "R: Library", "SATA SSD", true), backup]));
    let mut stick = vol("E");
    stick["SizeGB"] = json!(8.0);
    stick["FreeGB"] = json!(4.0);
    stick["Model"] = json!("SanDisk Ultra");
    fx.put("live.json", &json!([vol("R"), stick]));
    fx.run(&["expect", "Backup HDD", "online"]);
    let (_, out) = fx.run(&["status"]);
    assert!(out.contains("E:/L: belongs to another disk"), "{out}");
    let (code, _) = fx.run(&["status", "--strict"]);
    assert_eq!(code, 1);
}

// ================================================================================================================================ second independent review

#[test]
fn finding_1_an_inventory_with_empty_strings_for_numbers_shows_every_drive_and_unreadable_items_are_reported() {
    let fx = Fx::new();
    let mut a = entry("S1", "Library", "R: Library", "SATA SSD", true);
    a["UsedGB"] = json!("");
    a["FreeGB"] = json!("");
    let mut b = entry("S2", "Backup HDD", "L: Backup HDD", "HDD", false);
    b["UsedGB"] = json!("");
    fx.put("inv.json", &json!([a, b, "a stray string", 7]));
    let (code, out) = fx.run(&["status", "--json"]);
    assert_eq!(code, 0, "{out}");
    let f: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(f["drives"].as_array().unwrap().len(), 2, "both entries survive an empty UsedGB");
    let alerts: Vec<_> = f["alerts"].as_array().unwrap().iter().map(|a| a["text"].as_str().unwrap().to_string()).collect();
    assert!(alerts.iter().any(|t| t.starts_with("The drive inventory: 2 inventory item(s) were not records")), "{alerts:?}");
    assert_eq!(f["sources"]["inventory"]["warnings"].as_array().unwrap().len(), 1);
}

#[test]
fn finding_5_expect_is_not_overridden_by_an_older_entry_for_the_same_drive() {
    let fx = Fx::new();
    fs::create_dir_all(fx.home()).unwrap();
    // an earlier version filed the Backup HDD's setting under its identity key; the plain serial is what would be written now
    fs::write(fx.home().join("config.json"), r#"{"drives": {"S2|samsungssd850pro1tb|932": {"expected": "offline", "bay": 3, "bayConfirmed": true}}}"#).unwrap();
    let (code, out) = fx.run(&["expect", "L", "online"]);
    assert_eq!(code, 0, "{out}");
    let status: Value = serde_json::from_str(&fx.run(&["status", "--json"]).1).unwrap();
    assert_eq!(status["drives"][1]["expected"], "online", "what the command said is what is in effect");
    assert_eq!(status["drives"][1]["bay"], 3, "the bay the older entry held was carried over, not lost");
    let cfg = fx.config();
    assert!(cfg["drives"].get("S2|samsungssd850pro1tb|932").is_none(), "the old entry was folded in and removed: {cfg}");
    assert_eq!(cfg["drives"]["S2"]["expected"], "online");
}

#[test]
fn finding_6_two_drives_cannot_be_recorded_in_one_bay_and_confirm_refuses_an_ambiguous_bay() {
    let fx = Fx::new();
    let mut a = entry("0000000012AB", "R drive", "R: A", "SATA SSD", true);
    let mut b = entry("0000000012AB", "J drive", "J: B", "SATA SSD", true);
    a["DiskIds"] = json!(["1943337720"]);
    b["DiskIds"] = json!(["4253136959"]);
    fx.put("inv.json", &json!([a, b]));
    fx.put("live.json", &json!([vol("R"), vol("J")]));
    assert_eq!(fx.run(&["bays", "--set", "2", "R"]).0, 0);
    let (code, out) = fx.run(&["bays", "--set", "2", "J"]);
    assert_ne!(code, 0, "{out}");
    assert!(out.contains("already recorded for R drive"), "{out}");
    // a hand-edited config that puts both in bay 2 must not let --confirm pick one silently
    let cfg = fx.config();
    let key_g = cfg["drives"].as_object().unwrap().keys().next().unwrap().clone();
    assert!(key_g.contains("1943337720"), "the key carries the disk id: {key_g}");
    fs::write(fx.home().join("config.json"), json!({"drives": {key_g: {"bay": 2}, "0000000012AB|samsungssd850pro1tb|932|4253136959": {"bay": 2}}}).to_string())
        .unwrap();
    let (code, out) = fx.run(&["bays", "--confirm", "2"]);
    assert_ne!(code, 0, "{out}");
    assert!(out.contains("more than one drive is recorded in bay 2"), "{out}");
}

#[test]
fn finding_7_a_foreign_disk_on_a_retired_letter_is_listed_judged_and_reported() {
    let fx = Fx::new();
    let mut old = entry("S3", "Old 870", "R: Old", "SATA SSD", false);
    old["Model"] = json!("Example SSD 1TB");
    fx.put("inv.json", &json!([old]));
    let mut foreign = vol("R");
    foreign["SizeGB"] = json!(1800.0);
    foreign["Model"] = json!("Seagate Backup Plus");
    foreign["Health"] = json!("Unhealthy");
    fx.put("live.json", &json!([foreign]));
    let (code, out) = fx.run(&["status", "--strict"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("R: belongs to another disk"), "the mismatch finding is shown even though the old entry is not connected: {out}");
    assert!(out.contains("Windows volume health: R: is Unhealthy"), "{out}");
    assert!(out.contains("(Seagate") || out.contains("R:") && out.contains("FAILING"), "{out}");
}

#[test]
fn finding_9_a_damaged_watch_state_is_reported_and_kept() {
    let fx = Fx::new();
    fx.run(&["watch"]);
    fs::write(fx.home().join("watch-state.json"), "{\"onSince\": {").unwrap();
    let (code, out) = fx.run(&["watch"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("watch-state.json") && out.contains("damaged") && out.contains("clocks restart"), "{out}");
    assert!(fx.home().join("watch-state.json.damaged").exists(), "a copy of the damaged file is kept");
}

#[test]
fn finding_10_keys_this_version_does_not_know_survive_expect() {
    let fx = Fx::new();
    fs::create_dir_all(fx.home()).unwrap();
    fs::write(fx.home().join("config.json"), r#"{"limits": {"nvme": 95}, "drives": {"S1": {"note": "the R: drive", "retired": false}}, "future": 1}"#).unwrap();
    assert_eq!(fx.run(&["expect", "R", "online"]).0, 0);
    let cfg = fx.config();
    assert_eq!(cfg["limits"]["nvme"], 95, "{cfg}");
    assert_eq!(cfg["drives"]["S1"]["note"], "the R: drive");
    assert_eq!(cfg["drives"]["S1"]["retired"], false);
    assert_eq!(cfg["drives"]["S1"]["expected"], "online");
    assert_eq!(cfg["future"], 1);
}

#[test]
fn finding_14_watch_always_asks_windows_and_copy_guardian() {
    let (code, out) = Fx::new().run(&["watch", "--no-live"]);
    assert_eq!(code, 2, "watch has no skip flags: a scheduled check that skipped its sources would pass for the wrong reason: {out}");
}

#[test]
fn finding_13_a_reading_with_an_unusable_date_shows_in_watch() {
    let fx = Fx::new();
    let mut inv = vec![entry("S1", "Library", "R: Library", "SATA SSD", true), entry("S2", "Backup HDD", "L: Backup HDD", "HDD", false)];
    inv[0]["SmartDate"] = json!("27/10/2026 08:00");
    fx.put("inv.json", &Value::Array(inv));
    let (code, out) = fx.run(&["watch", "--dry-run"]);
    assert_eq!(code, 1, "an unusable date is a warning in status and a scheduled run says the same (the review found watch silent about it): {out}");
    assert!(out.contains("SMART read date missing or unreadable"), "{out}");
    assert!(fx.run(&["status"]).1.contains("SMART read date missing or unreadable"));
}

#[test]
fn the_verdict_follows_what_was_read_and_what_was_found() {
    let fx = Fx::new();
    let f: Value = serde_json::from_str(&fx.run(&["status", "--json"]).1).unwrap();
    assert_eq!(f["verdict"], "OK", "{f}");
    assert_eq!(f["canStateOk"], true);
    let skipped: Value = serde_json::from_str(&fx.run(&["status", "--json", "--no-live"]).1).unwrap();
    assert_eq!(skipped["verdict"], "UNKNOWN");
    assert_eq!(skipped["canStateOk"], false);
    assert!(skipped["okBlockedBy"].as_array().unwrap().iter().any(|b| b == "source-skipped:live"), "{skipped}");
    assert!(skipped["alerts"].as_array().unwrap().is_empty(), "skipping an input the caller chose is not an alert");
    assert_eq!(fx.run(&["expect", "L", "online"]).0, 0);
    let missing: Value = serde_json::from_str(&fx.run(&["status", "--json"]).1).unwrap();
    assert_eq!(missing["verdict"], "ATTENTION");
    assert_eq!(missing["needsAttention"][0]["severity"], "alert");
}

#[test]
fn damaged_history_lines_are_counted_in_the_history_source_and_raise_a_warning() {
    let fx = Fx::new();
    let f: Value = serde_json::from_str(&fx.run(&["status", "--json"]).1).unwrap();
    assert_eq!(f["sources"]["history"]["state"], "read");
    assert_eq!(f["sources"]["history"]["detail"], "no history yet");
    fs::create_dir_all(fx.home()).unwrap();
    fs::write(fx.home().join("history.jsonl"), "{\"serial\":\"S1\",\"smartDate\":\"2026-10-20 08:00\"}\n{torn").unwrap();
    let f: Value = serde_json::from_str(&fx.run(&["status", "--json"]).1).unwrap();
    assert_eq!(f["verdict"], "ATTENTION", "{f}");
    let a = f["alerts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["code"] == "source-warning" && a["subject"] == "history#1")
        .expect("the skipped line raises a warning");
    assert!(a["text"].as_str().unwrap().contains("1 line(s) of history.jsonl could not be read"), "{a}");
}

#[test]
fn record_writes_lines_of_format_two_with_an_epoch() {
    let fx = Fx::new();
    let (code, out) = fx.run(&["record"]);
    assert_eq!(code, 0, "{out}");
    let text = fs::read_to_string(fx.home().join("history.jsonl")).unwrap();
    let line: Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    assert_eq!(line["v"], 2);
    assert_eq!(line["epoch"], 20_753 * 86_400 + 12 * 3600);
}

// ------------------------------------------------------------------------------------------------------ slice 2: truthful views and exit codes

fn last_line(out: &str) -> &str {
    out.trim_end().lines().last().unwrap_or("")
}

fn put_summary(fx: &Fx, summary: &str, date: &str) {
    let mut e = entry("S1", "Library", "R: Library", "SATA SSD", true);
    e["SmartSummary"] = json!(summary);
    e["SmartDate"] = json!(date);
    fx.put("inv.json", &json!([e, entry("S2", "Backup HDD", "L: Backup HDD", "HDD", false)]));
}

#[test]
fn the_closing_line_follows_the_verdict_in_six_scenarios() {
    // healthy
    let fx = Fx::new();
    let (code, out) = fx.run(&["status", "--strict"]);
    assert_eq!((code, last_line(&out)), (0, "Verdict: OK. 1 drive OK; 5 of 5 sources read; oldest SMART reading 4h."), "{out}");
    // a warning with no alert
    let fx = Fx::new();
    put_summary(&fx, "realloc 0, temp 61, hours 9", "2026-10-27 08:00");
    let (code, out) = fx.run(&["status", "--strict"]);
    assert_eq!((code, last_line(&out)), (1, "Verdict: ATTENTION. 1 drive needs attention; 5 of 5 sources read."), "{out}");
    // a stale reading
    let fx = Fx::new();
    put_summary(&fx, "realloc 0, hours 9", "2026-10-01 08:00");
    let (code, out) = fx.run(&["status", "--strict"]);
    assert_eq!(
        (code, last_line(&out)),
        (
            4,
            "Verdict: UNKNOWN. Nothing failed, but 1 thing could not be checked (smart-stale (Library)); 1 drive with a STALE SMART reading, oldest 26d; 5 of 5 sources read."
        ),
        "{out}"
    );
    // inputs the caller chose to skip
    let fx = Fx::new();
    let (code, out) = fx.run(&["status", "--strict", "--no-live"]);
    assert_eq!(code, 4, "{out}");
    assert_eq!(
        last_line(&out),
        "Verdict: UNKNOWN. Nothing failed, but 2 things could not be checked (source-skipped:live, source-skipped:events); 2 of 5 sources not read (live, events).",
        "{out}"
    );
    // an input that could not be read
    let fx = Fx::new();
    fs::remove_file(fx.path("g.json")).unwrap();
    let (code, out) = fx.run(&["status", "--strict"]);
    assert_eq!(code, 1, "{out}");
    assert!(last_line(&out).starts_with("Verdict: ATTENTION.") && last_line(&out).contains("1 of 5 sources not read (guard)"), "{out}");
    // a damaged config.json
    let fx = Fx::new();
    fs::create_dir_all(fx.home()).unwrap();
    fs::write(fx.home().join("config.json"), "{broken").unwrap();
    let (code, out) = fx.run(&["status", "--strict"]);
    assert_eq!(code, 1, "{out}");
    assert!(last_line(&out).starts_with("Verdict: ATTENTION. 1 item not tied to one drive"), "{out}");
}

#[test]
fn no_view_says_there_are_no_alerts_and_the_json_agrees_with_the_text() {
    let fx = Fx::new();
    for args in [&["status"][..], &["status", "--no-live"], &["status", "--brief"]] {
        let (_, out) = fx.run(args);
        assert!(!out.contains("No alerts"), "{args:?}: {out}");
        let json: Value = serde_json::from_str(&fx.run(&["status", "--json"]).1).unwrap();
        assert!(out.contains(&format!("Verdict: {}", json["verdict"].as_str().unwrap())) || args.contains(&"--no-live"), "{out}");
    }
}

#[test]
fn status_brief_is_short_and_says_how_old_what_it_read_is() {
    let fx = Fx::new();
    put_summary(&fx, "realloc 0, temp 61, hours 9", "2026-10-27 08:00");
    let (code, out) = fx.run(&["status", "--brief"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.lines().count() <= 8, "{out}");
    assert!(out.starts_with("JBOD 2026-10-27 12:00:00  Verdict: ATTENTION."), "{out}");
    assert!(out.contains("Read: inventory (0h old), live, events, guard, history"), "{out}");
    assert!(out.contains("Drives: 1 connected, 1 not connected; oldest SMART reading 4h"), "{out}");
    assert!(out.contains("! Library: Temperature: 61 C (reading of 2026-10-27 08:00; warn at 55 C)."), "{out}");
    assert_eq!(fx.run(&["status", "--brief", "--json"]).0, 2, "--brief and --json do not combine");
}

#[test]
fn a_drive_that_is_not_connected_stays_listed_with_its_last_reading() {
    let fx = Fx::new();
    let mut e = entry("S3", "Old stick", "M: Old", "SATA SSD", false);
    e["SmartDate"] = json!("2026-10-20 08:00");
    fx.put("inv.json", &json!([entry("S1", "Library", "R: Library", "SATA SSD", true), e]));
    let (_, out) = fx.run(&["status"]);
    assert!(out.contains("Old stick (M) not connected; last SMART reading 2026-10-20 08:00"), "{out}");
}

#[test]
fn the_exit_codes_are_the_documented_table() {
    let fx = Fx::new();
    assert_eq!(fx.run(&["status"]).0, 0, "fine");
    assert_eq!(fx.run(&["status", "--strict", "--no-live"]).0, 4, "could not determine");
    assert_eq!(fx.run(&["drill"]).0, 3, "not in this version");
    assert_eq!(fx.run(&["nothing-like-this"]).0, 2, "usage");
    assert_eq!(fx.run(&["expect", "nobody", "online"]).0, 1, "a command that fails ends with 1");
}

#[test]
fn a_command_that_is_not_ported_names_itself() {
    for c in ["drill", "backup-day", "encrypt-check"] {
        let (code, out) = Fx::new().run(&[c]);
        assert_eq!(code, 3, "{c}");
        assert!(out.contains(&format!("`jbod {c}` is not in the Rust version yet")) && out.contains(&format!("jbod.py {c}")), "{c}: {out}");
        assert!(!out.contains('<'), "no placeholder is printed: {out}");
    }
}

// ------------------------------------------------------------------------------------------------------------------ review of slices 1 and 2: the views

#[test]
fn a_standing_condition_is_named_beside_an_ok_verdict_and_shown_in_brief() {
    let fx = Fx::new();
    let mut v = vol("R");
    v["FreeGB"] = json!(100.0);
    fx.put("live.json", &json!([v]));
    let (code, out) = fx.run(&["status", "--strict"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(
        last_line(&out),
        "Verdict: OK. 1 drive connected: 0 OK, 1 with a standing condition (over-guardrail: Library); 5 of 5 sources read; oldest SMART reading 4h.",
        "{out}"
    );
    let (_, brief) = fx.run(&["status", "--brief"]);
    assert!(
        brief.contains("Library: ") && brief.contains("guardrail 85%") && brief.contains("standing"),
        "the standing condition is not hidden in --brief: {brief}"
    );
}

#[test]
fn record_reads_nothing_and_says_so_instead_of_recording_zero() {
    let fx = Fx::new();
    fs::remove_file(fx.path("inv.json")).unwrap();
    let (code, out) = fx.run(&["record"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("nothing was recorded") && !out.contains("Recorded 0"), "{out}");
}

#[test]
fn views_built_from_an_unread_input_or_a_damaged_config_say_so_and_exit_4() {
    let fx = Fx::new();
    fs::remove_file(fx.path("inv.json")).unwrap();
    for args in [&["health"][..], &["capacity", "--need", "10"], &["bays"]] {
        let (code, out) = fx.run(args);
        assert_eq!(code, 4, "{args:?}: {out}");
        assert!(out.contains("Note: inventory could not be read"), "{args:?}: {out}");
    }
    let fx = Fx::new();
    fs::create_dir_all(fx.home()).unwrap();
    fs::write(fx.home().join("config.json"), "{broken").unwrap();
    let (code, out) = fx.run(&["capacity", "--need", "10"]);
    assert_eq!(code, 4, "{out}");
    assert!(out.contains("Note: config.json") && out.contains("Default settings were used"), "{out}");
    let fx = Fx::new();
    assert_eq!(fx.run(&["capacity"]).0, 0, "a clean run exits 0");
}

#[test]
fn history_lists_the_lines_it_cannot_read_and_repair_moves_them_aside() {
    let fx = Fx::new();
    fs::create_dir_all(fx.home()).unwrap();
    let good = "{\"serial\":\"S1\",\"smartDate\":\"2026-10-20 08:00\"}";
    fs::write(fx.home().join("history.jsonl"), format!("{good}\n{{torn\n{good}\nnot json at all")).unwrap();
    let (code, out) = fx.run(&["history"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("2 reading(s)") && out.contains("(line 2, 4)") && out.contains("jbod history --repair"), "{out}");
    let (code, out) = fx.run(&["history", "--repair"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Moved 2 damaged line(s) to history.bad.jsonl; 2 reading(s) stay"), "{out}");
    let bad = fs::read_to_string(fx.home().join("history.bad.jsonl")).unwrap();
    assert_eq!(bad, "{torn\nnot json at all\n", "nothing is deleted: the lines are in the side file");
    let kept = fs::read_to_string(fx.home().join("history.jsonl")).unwrap();
    assert_eq!(kept, format!("{good}\n{good}\n"));
    assert_eq!(fx.run(&["history"]).0, 0);
    let (code, out) = fx.run(&["history", "--repair"]);
    assert!(code == 0 && out.contains("no damaged lines"), "{out}");
    let f: Value = serde_json::from_str(&fx.run(&["status", "--json"]).1).unwrap();
    assert!(f["alerts"].as_array().unwrap().iter().all(|a| a["subject"] != "history#1"), "the warning goes away once the lines are moved");
}

#[test]
fn watch_prints_what_it_found_even_when_its_state_cannot_be_saved() {
    let fx = Fx::new();
    assert_eq!(fx.run(&["expect", "L", "online"]).0, 0);
    // a directory where the state file should be: reading it fails and saving over it fails too
    fs::create_dir_all(fx.home().join("watch-state.json")).unwrap();
    let (code, out) = fx.run(&["watch"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("Expected online. Not connected"), "the issue is printed before the save error: {out}");
    let last = last_line(&out);
    assert!(last.contains("watch-state.json") && !last.starts_with(' '), "the save error follows the findings as the last line: {out}");
}

// ------------------------------------------------------------------------------------------------------------------ slice 3a: structured findings and next steps

fn json_of(fx: &Fx, args: &[&str]) -> Value {
    serde_json::from_str(&fx.run(args).1).unwrap()
}

fn finding<'a>(f: &'a Value, code: &str) -> &'a Value {
    f["drives"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|d| d["findings"].as_array().unwrap().iter())
        .find(|x| x["code"] == code)
        .unwrap_or_else(|| panic!("no {code} in {f}"))
}

#[test]
fn findings_carry_the_numbers_and_dates_their_text_is_made_from() {
    let fx = Fx::new();
    put_summary(&fx, "realloc 0, temp 61, hours 9", "2026-10-27 08:00");
    let f = json_of(&fx, &["status", "--json"]);
    let t = finding(&f, "temperature-high");
    assert_eq!(
        (t["value"].as_f64(), t["limit"].as_f64(), t["basis"].as_str(), t["readAt"].as_str()),
        (Some(61.0), Some(55.0), Some("reading"), Some("2026-10-27 08:00")),
        "{t}"
    );
    assert_eq!(t["text"], "Temperature: 61 C (reading of 2026-10-27 08:00; warn at 55 C).");
    let fx = Fx::new();
    let mut e = entry("S1", "Library", "R: Library", "SATA SSD", true);
    e["SmartSummary"] = json!("realloc 8, hours 1,000");
    e["PrevSmartSummary"] = json!("realloc 0, hours 900");
    e["PrevSmartDate"] = json!("2026-10-22 18:05");
    fx.put("inv.json", &json!([e, entry("S2", "Backup HDD", "L: Backup HDD", "HDD", false)]));
    let f = json_of(&fx, &["status", "--json"]);
    let r = finding(&f, "counter-rose");
    assert_eq!((r["from"].as_f64(), r["value"].as_f64(), r["since"].as_str()), (Some(0.0), Some(8.0), Some("2026-10-22 18:05")), "{r}");
    assert_eq!(r["text"], "Reallocated sectors: 0 to 8 since 2026-10-22 18:05.");
    assert!(!r["text"].as_str().unwrap().contains("back up"), "no coaching in the line");
}

#[test]
fn every_command_a_step_names_is_a_command_that_exists() {
    for def in jbod_core::steps::ALL {
        if let Some(rest) = def.command.strip_prefix("jbod ") {
            let args: Vec<&str> = rest.split(' ').collect();
            let (code, out) = Fx::new().run(&args);
            assert_ne!(code, 2, "`{}` does not parse: {out}", def.command);
            assert_ne!(code, 3, "`{}` is not in this version: {out}", def.command);
        } else {
            assert!(["smartctl ", "notepad ", "python "].iter().any(|p| def.command.starts_with(p)), "{}", def.command);
        }
    }
    let ids: Vec<&str> = jbod_core::steps::ALL.iter().map(|d| d.id).collect();
    let mut sorted = ids.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(sorted.len(), ids.len(), "step ids are unique");
}

#[test]
fn a_listed_entry_points_at_the_steps_that_address_it_and_the_text_view_prints_them() {
    let fx = Fx::new();
    put_summary(&fx, "realloc 0, hours 9", "2026-10-01 08:00");
    let f = json_of(&fx, &["status", "--json"]);
    let stale = f["needsAttention"].as_array().unwrap().iter().find(|i| i["code"] == "smart-stale").unwrap();
    assert_eq!(stale["steps"], json!(["read-smart"]));
    let step = f["nextSteps"].as_array().unwrap().iter().find(|s| s["id"] == "read-smart").unwrap();
    assert_eq!((step["effect"].as_str(), step["runBy"].as_str(), step["items"].as_u64()), (Some("needs-admin"), Some("user-only"), Some(1)), "{step}");
    let (_, out) = fx.run(&["status"]);
    assert!(out.contains("Commands for what is listed above:") && out.contains("smartctl -x") && out.contains("[needs-admin; user-only]"), "{out}");
    assert!(last_line(&out).starts_with("Verdict: UNKNOWN."), "the verdict line stays last: {out}");
    let clean = json_of(&Fx::new(), &["status", "--json"]);
    assert!(clean["nextSteps"].as_array().unwrap().is_empty());
}

#[test]
fn an_entry_with_no_command_says_so_with_an_empty_list() {
    let fx = Fx::new();
    fs::create_dir_all(fx.home()).unwrap();
    fs::write(fx.home().join("config.json"), "{broken").unwrap();
    let f = json_of(&fx, &["status", "--json"]);
    let damaged = f["needsAttention"].as_array().unwrap().iter().find(|i| i["code"] == "config-damaged").unwrap();
    assert_eq!(damaged["steps"], json!([]), "a file only the person can fix has nothing to run");
}

#[test]
fn a_torn_history_line_points_at_the_repair_command_which_an_agent_may_run() {
    let fx = Fx::new();
    fs::create_dir_all(fx.home()).unwrap();
    fs::write(fx.home().join("history.jsonl"), "{torn").unwrap();
    let f = json_of(&fx, &["status", "--json"]);
    let step = f["nextSteps"].as_array().unwrap().iter().find(|s| s["id"] == "repair-history").expect("the repair command is offered");
    assert_eq!(
        (step["command"].as_str(), step["effect"].as_str(), step["runBy"].as_str()),
        (Some("jbod history --repair"), Some("writes-suite-state"), Some("agent-ok"))
    );
}

// ------------------------------------------------------------------------------------------------------------------ slice 4: heartbeat, attention file, history from watch

fn watch_at(fx: &Fx, now: &str, args: &[&str]) -> (i32, String) {
    let out = fx.cmd().env("JBOD_NOW", now).args(args).output().unwrap();
    (out.status.code().unwrap_or(-1), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

fn heartbeat(fx: &Fx) -> Value {
    serde_json::from_str(&fs::read_to_string(fx.home().join("heartbeat.json")).unwrap()).unwrap()
}

#[test]
fn watch_leaves_a_heartbeat_an_attention_file_and_history() {
    let fx = Fx::new();
    let (code, out) = fx.run(&["watch"]);
    assert_eq!(code, 0, "{out}");
    let h = heartbeat(&fx);
    assert_eq!(h["v"], 1);
    assert_eq!(
        (h["startedAt"].as_str(), h["finishedAt"].as_str(), h["lastOkAt"].as_str()),
        (Some("2026-10-27T12:00:00"), Some("2026-10-27T12:00:00"), Some("2026-10-27T12:00:00"))
    );
    assert_eq!(h["finishedAtEpoch"], 20_753 * 86_400 + 12 * 3600);
    assert_eq!(h["verdict"], "OK");
    for name in ["inventory", "live", "events", "guard", "history"] {
        assert_eq!(h["sources"][name]["state"], "read", "{name}");
    }
    assert_eq!(h["delivery"]["attention-file"], "written");
    assert!(h["delivery"]["history"].as_str().unwrap().starts_with("recorded"), "{h}");
    let history = fs::read_to_string(fx.home().join("history.jsonl")).unwrap();
    assert!(history.lines().count() >= 1 && history.contains("\"v\":2"), "{history}");
    let md = fs::read_to_string(fx.home().join("attention.md")).unwrap();
    assert!(md.starts_with("# JBOD attention") && md.contains("Verdict: OK."), "{md}");
    assert!(md.contains("nothing to interrupt for"), "{md}");
}

#[test]
fn the_last_time_everything_was_read_does_not_move_when_an_input_cannot_be_read() {
    let fx = Fx::new();
    assert_eq!(watch_at(&fx, "2026-10-27 12:00", &["watch", "--scheduled"]).0, 0);
    fs::remove_file(fx.path("ev.json")).unwrap();
    let (code, out) = watch_at(&fx, "2026-10-27 13:00", &["watch", "--scheduled"]);
    assert_eq!(code, 4, "an input that could not be read ends a scheduled run with 4: {out}");
    let h = heartbeat(&fx);
    assert_eq!(h["finishedAt"], "2026-10-27T13:00:00", "the check itself is recorded");
    assert_eq!(h["lastOkAt"], "2026-10-27T12:00:00", "but the last full read stays where it was");
    assert_eq!(h["sources"]["events"]["state"], "unreadable");
    let md = fs::read_to_string(fx.home().join("attention.md")).unwrap();
    assert!(md.contains("Windows event log: not read") && md.contains("Verdict: ATTENTION"), "{md}");
    // and once it can be read again the mark moves
    fx.put("ev.json", &json!([]));
    assert_eq!(watch_at(&fx, "2026-10-27 14:00", &["watch", "--scheduled"]).0, 0);
    assert_eq!(heartbeat(&fx)["lastOkAt"], "2026-10-27T14:00:00");
}

#[test]
fn a_scheduled_run_exits_zero_when_it_ran_whatever_it_found() {
    let fx = Fx::new();
    assert_eq!(fx.run(&["expect", "L", "online"]).0, 0);
    let (code, out) = fx.run(&["watch", "--scheduled"]);
    assert_eq!(code, 0, "the scheduler's last result says the check ran: {out}");
    assert!(out.contains("Expected online. Not connected"), "{out}");
    assert_eq!(heartbeat(&fx)["issues"], 1);
    assert!(fs::read_to_string(fx.home().join("attention.md")).unwrap().contains("Expected online. Not connected"));
    assert_eq!(fx.run(&["watch"]).0, 1, "without --scheduled the exit still says something needs attention");
}

#[test]
fn a_dry_run_writes_no_heartbeat_attention_file_or_history() {
    let fx = Fx::new();
    assert_eq!(fx.run(&["watch", "--dry-run"]).0, 0);
    for f in ["heartbeat.json", "attention.md", "history.jsonl", "watch-state.json"] {
        assert!(!fx.home().join(f).exists(), "{f}");
    }
}

#[test]
fn status_says_when_the_scheduled_check_last_ran() {
    let fx = Fx::new();
    let (_, out) = fx.run(&["status"]);
    assert!(out.contains("Scheduled check: none yet (jbod watch has not run)."), "{out}");
    assert!(json_of(&fx, &["status", "--json"])["lastCheck"].is_null());
    assert_eq!(watch_at(&fx, "2026-10-27 12:00", &["watch"]).0, 0);
    let (_, out) = watch_at(&fx, "2026-10-27 15:00", &["status"]);
    assert!(out.contains("Scheduled check: last ran 3h ago; every input last read 3h ago."), "{out}");
    let last = json_of_at(&fx, "2026-10-27 15:00");
    assert_eq!(
        (last["finishedAt"].as_str(), last["ageHours"].as_f64(), last["lastOkAt"].as_str(), last["lastOkAgeHours"].as_f64()),
        (Some("2026-10-27T12:00:00"), Some(3.0), Some("2026-10-27T12:00:00"), Some(3.0))
    );
}

fn json_of_at(fx: &Fx, now: &str) -> Value {
    let (_, out) = watch_at(fx, now, &["status", "--json"]);
    serde_json::from_str::<Value>(&out).unwrap()["lastCheck"].clone()
}

#[test]
fn a_damaged_heartbeat_is_reported_kept_and_replaced_without_stopping_the_run() {
    let fx = Fx::new();
    fs::create_dir_all(fx.home()).unwrap();
    fs::write(fx.home().join("heartbeat.json"), "{broken").unwrap();
    let f = json_of(&fx, &["status", "--json"]);
    assert_eq!(f["verdict"], "ATTENTION", "{f}");
    let a = f["alerts"].as_array().unwrap().iter().find(|a| a["code"] == "heartbeat-damaged").expect("the damaged file is an alert");
    assert!(a["text"].as_str().unwrap().contains("heartbeat.json.damaged"), "{a}");
    assert!(fx.home().join("heartbeat.json.damaged").exists(), "a copy is kept");
    let (code, out) = fx.run(&["watch", "--scheduled"]);
    assert_eq!(code, 0, "the run carries on: {out}");
    assert!(out.contains("heartbeat.json"), "and it says what it found: {out}");
    assert_eq!(heartbeat(&fx)["v"], 1, "a good heartbeat replaces the damaged one");
    assert_eq!(json_of(&fx, &["status", "--json"])["verdict"], "OK");
}

// ------------------------------------------------------------------------------------------------------------------ slice 5: one registry, no drift

fn registry(fx: &Fx) -> Vec<Value> {
    let (code, out) = fx.run(&["docs", "--json"]);
    assert_eq!(code, 0, "{out}");
    serde_json::from_str::<Vec<Value>>(&out).unwrap()
}

#[test]
fn the_registry_lists_exactly_the_commands_the_program_has_each_with_its_help() {
    let fx = Fx::new();
    let docs = registry(&fx);
    let (code, help) = fx.run(&["--help"]);
    assert_eq!(code, 0, "{help}");
    let mut in_help: Vec<String> = help
        .lines()
        .skip_while(|l| !l.starts_with("Commands:"))
        .skip(1)
        .take_while(|l| !l.trim().is_empty())
        .filter_map(|l| l.split_whitespace().next().map(str::to_string))
        .filter(|n| n != "help")
        .collect();
    in_help.sort();
    let mut listed: Vec<String> = docs.iter().map(|c| c["name"].as_str().unwrap().to_string()).collect();
    listed.sort();
    assert_eq!(in_help, listed, "a command is missing from the registry or from clap");
    for c in &docs {
        let name = c["name"].as_str().unwrap();
        let (_, per) = fx.run(&[name, "--help"]);
        assert!(per.contains(c["purpose"].as_str().unwrap()), "`jbod {name} --help` does not carry the registry's purpose: {per}");
        assert!(c["example"].as_str().unwrap().starts_with(&format!("jbod {name}")), "the example of {name} is not an example of it");
    }
}

#[test]
fn every_ported_example_runs_and_every_python_only_command_exits_3() {
    for c in registry(&Fx::new()) {
        let args: Vec<&str> = c["example"].as_str().unwrap().split(' ').skip(1).collect();
        let (code, out) = Fx::new().run(&args);
        if c["ported"] == true {
            assert!(code != 2 && code != 3, "`{}` should run: exit {code}: {out}", c["example"]);
        } else {
            assert_eq!(code, 3, "`{}` is marked Python-only but did not exit 3: {out}", c["example"]);
        }
    }
}

#[test]
fn the_readme_and_the_agent_file_carry_the_current_command_list() {
    let (code, generated) = Fx::new().run(&["docs", "--markdown"]);
    assert_eq!(code, 0);
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    for file in ["README.md", "docs/agent-commands.md"] {
        let text = fs::read_to_string(root.join(file)).unwrap().replace("\r\n", "\n");
        let begin = text.find("<!-- commands:begin -->").unwrap_or_else(|| panic!("{file} has no begin marker")) + "<!-- commands:begin -->\n".len();
        let end = text.find("<!-- commands:end -->").unwrap_or_else(|| panic!("{file} has no end marker"));
        assert_eq!(&text[begin..end], generated, "{file} is out of date: run `python tools\\update_docs.py`");
    }
}

#[test]
fn the_exit_codes_in_the_docs_are_the_ones_the_program_uses() {
    let (_, md) = Fx::new().run(&["docs", "--markdown"]);
    for (n, word) in [(0, "fine"), (1, "needs attention"), (2, "usage"), (3, "not in this version"), (4, "could not determine")] {
        assert!(md.lines().any(|l| l.starts_with(&format!("- {n}: ")) && l.contains(word)), "exit {n} ({word}) is not documented: {md}");
    }
}

#[test]
fn completions_are_generated_for_powershell() {
    let (code, out) = Fx::new().run(&["completions", "powershell"]);
    assert_eq!(code, 0);
    assert!(out.contains("Register-ArgumentCompleter") && out.contains("jbod") && out.contains("capacity"), "{out}");
    assert_eq!(Fx::new().run(&["completions", "klingon"]).0, 2, "an unknown shell is a usage error");
}

// ------------------------------------------------------------------------------------------------------------------------ slice 6: explain and history views

#[test]
fn explain_prints_every_rule_the_reading_the_settings_and_what_the_counters_count() {
    let fx = Fx::new();
    put_summary(&fx, "realloc 0, temp 61, hours 9", "2026-10-27 08:00");
    let (code, out) = fx.run(&["explain", "R"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.starts_with("Library: WARN\n"), "{out}");
    assert!(out.contains("passed, 1 fired,") && out.contains("(fired: temperature-high:temp)"), "{out}");
    assert!(out.contains("FIRED   Temperature: 61 C; compared with warn at 55 C; SMART reading 2026-10-27 08:00 (4 h old)"), "{out}");
    assert!(out.contains("passed  SMART overall health: PASSED; compared with PASSED;"), "{out}");
    assert!(out.contains("not run Available spare: the counter is not in this reading"), "{out}");
    assert!(out.contains("Reading now:  2026-10-27 08:00  realloc 0, temp 61, hours 9"), "{out}");
    assert!(out.contains("Settings: expected any (default); guardrail 85% (default for a ssd drive); bay none"), "{out}");
    assert!(out.contains("What the counters count:") && out.contains("Temperature: Temperature the drive reported when the reading was taken."), "{out}");
}

#[test]
fn explain_json_has_the_rules_and_the_counts() {
    let fx = Fx::new();
    let e = json_of(&fx, &["explain", "R", "--json"]);
    assert_eq!(e["drive"], "Library");
    assert_eq!(e["verdict"], "OK");
    assert_eq!(e["fired"], 0);
    let rules = e["rules"].as_array().unwrap();
    assert_eq!(e["passed"].as_u64().unwrap() + e["notRun"].as_u64().unwrap(), rules.len() as u64);
    assert!(rules.iter().any(|r| r["code"] == "smart-health" && r["state"] == "passed"));
    assert!(rules.iter().any(|r| r["code"] == "spare-low" && r["state"] == "not-run" && r["reason"] == "the counter is not in this reading"));
}

#[test]
fn explain_names_the_drive_it_could_not_find_and_says_when_an_input_was_not_read() {
    let fx = Fx::new();
    let (code, out) = fx.run(&["explain", "nobody"]);
    assert_eq!(code, 1);
    assert!(out.contains("does not name exactly one drive"), "{out}");
    fs::remove_file(fx.path("ev.json")).unwrap();
    let (code, out) = fx.run(&["explain", "R"]);
    assert_eq!(code, 0, "an unread event log is not one of the inputs this view depends on: {out}");
}

#[test]
fn history_lists_a_drives_readings_with_their_count_and_span() {
    let fx = Fx::new();
    let (_, out) = fx.run(&["history", "R"]);
    assert!(out.contains("Library: no readings recorded yet"), "{out}");
    fs::create_dir_all(fx.home()).unwrap();
    let rec = |date: &str, summary: &str, used: f64| json!({"t": "x", "serial": "S1", "name": "Library", "smartDate": date, "health": "PASSED", "summary": summary, "usedGB": used});
    let lines = [rec("2026-10-20 08:00", "realloc 0, hours 900", 100.0), rec("2026-10-27 08:00", "realloc 2, hours 1,068", 130.0)];
    fs::write(fx.home().join("history.jsonl"), lines.iter().map(Value::to_string).collect::<Vec<_>>().join("\n") + "\n").unwrap();
    let (code, out) = fx.run(&["history", "R"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Library: 2 reading(s) from 2026-10-20 08:00 to 2026-10-27 08:00, spanning 7 d"), "{out}");
    assert!(out.contains("2026-10-20 08:00  900 h") && out.contains("realloc 2") && out.contains("130 GB used"), "{out}");
    assert!(out.contains("Now: 2026-10-27 08:00"), "{out}");
    assert_eq!(fx.run(&["history", "R", "--repair"]).0, 2, "a drive and --repair do not combine");
}

// ------------------------------------------------------------------------------------------------------------------ slice 7: acknowledgements, snoozes, the planner in watch

fn warm(fx: &Fx) {
    put_summary(fx, "realloc 0, temp 61, hours 9", "2026-10-27 08:00");
}

fn id_of_code(fx: &Fx, code: &str) -> String {
    let f = json_of(fx, &["status", "--json"]);
    f["needsAttention"].as_array().unwrap().iter().find(|i| i["code"] == code).unwrap_or_else(|| panic!("no {code} in {f}"))["id"].as_str().unwrap().to_string()
}

fn acks_file(fx: &Fx) -> Value {
    serde_json::from_str(&fs::read_to_string(fx.home().join("acks.json")).unwrap()).unwrap()
}

#[test]
fn every_entry_has_an_id_and_the_text_views_show_it() {
    let fx = Fx::new();
    warm(&fx);
    let f = json_of(&fx, &["status", "--json"]);
    for i in f["needsAttention"].as_array().unwrap() {
        let id = i["id"].as_str().unwrap();
        assert!(id.len() == 4 && id.chars().all(|c| c.is_ascii_hexdigit()), "{i}");
    }
    let id = id_of_code(&fx, "temperature-high");
    let (_, out) = fx.run(&["watch", "--dry-run"]);
    assert!(out.contains(&format!("[{id}] ! Library: Temperature: 61 C")), "{out}");
    assert_eq!(id_of_code(&fx, "temperature-high"), id, "the same finding keeps its id");
}

#[test]
fn an_acknowledgement_silences_watch_but_never_the_verdict_and_unack_takes_it_back() {
    let fx = Fx::new();
    warm(&fx);
    let id = id_of_code(&fx, "temperature-high");
    assert_eq!(fx.run(&["watch", "--dry-run"]).0, 1);
    let (code, out) = fx.run(&["ack", &id, "--note", "known, enclosure fan"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains(&format!("Acknowledged {id}")) && out.contains("still counts in the verdict") && out.contains("Reminders stop until 2026-11-03 12:00:00"),
        "{out}"
    );
    assert!(out.contains("rises above 61"), "{out}");
    let saved = acks_file(&fx);
    assert_eq!((saved["acks"][0]["id"].as_str(), saved["acks"][0]["note"].as_str()), (Some(id.as_str()), Some("known, enclosure fan")));
    // watch no longer exits 1 for it, and says what it held back
    let (code, out) = fx.run(&["watch", "--dry-run"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("1 acknowledged, 0 snoozed"), "{out}");
    // but the account and the verdict still carry it
    let f = json_of(&fx, &["status", "--json"]);
    assert_eq!(f["verdict"], "ATTENTION");
    assert_eq!(f["acknowledged"][0]["id"], id.as_str());
    assert!(f["needsAttention"].as_array().unwrap().iter().any(|i| i["id"] == id.as_str()));
    let (code, out) = fx.run(&["status", "--strict"]);
    assert_eq!(code, 1, "--strict still follows the verdict: {out}");
    assert!(out.contains("Acknowledged (listed, still counted in the verdict; reminders stop") && out.contains(&format!("[{id}]")), "{out}");
    let (_, list) = fx.run(&["ack", "--list"]);
    assert!(list.contains(&format!("[{id}]")) && list.contains("known, enclosure fan") && list.contains("reopens above 61"), "{list}");
    assert_eq!(fx.run(&["unack", &id]).0, 0);
    assert_eq!(fx.run(&["watch", "--dry-run"]).0, 1, "taken back: it is reported again");
    assert!(fx.run(&["ack", "--list"]).1.contains("No acknowledgements or snoozes in force."));
}

#[test]
fn a_failure_cannot_be_acknowledged_and_nonsense_is_refused() {
    let fx = Fx::new();
    let mut e = entry("S1", "Library", "R: Library", "SATA SSD", true);
    e["SmartHealth"] = json!("FAILED!");
    fx.put("inv.json", &json!([e, entry("S2", "Backup HDD", "L: Backup HDD", "HDD", false)]));
    let id = id_of_code(&fx, "smart-health");
    let (code, out) = fx.run(&["ack", &id]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("cannot be acknowledged"), "{out}");
    assert!(!fx.home().join("acks.json").exists(), "nothing was written");
    let (code, out) = fx.run(&["ack", "zzzz"]);
    assert_eq!(code, 1);
    assert!(out.contains("no listed finding has the id zzzz"), "{out}");
    assert_eq!(fx.run(&["ack"]).0, 1, "no id and no --list");
    assert_eq!(fx.run(&["ack", ""]).0, 1, "an empty id would match everything");
    assert_eq!(fx.run(&["unack", "zzzz"]).0, 1);
}

#[test]
fn how_long_an_acknowledgement_lasts_follows_the_caps_and_says_when_it_was_shortened() {
    let fx = Fx::new();
    put_summary(&fx, "realloc 0, hours 9", "2026-10-01 08:00"); // a stale reading: a finding about not seeing
    let id = id_of_code(&fx, "smart-stale");
    let (code, out) = fx.run(&["ack", &id, "--for", "7d"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("until 2026-10-30 12:00:00") && out.contains("not seeing can be acknowledged for at most 3 days"), "{out}");
    let fx = Fx::new();
    warm(&fx);
    let id = id_of_code(&fx, "temperature-high");
    let (_, out) = fx.run(&["ack", &id, "--until", "2026-11-05"]);
    assert!(out.contains("until 2026-11-05 00:00:00"), "{out}");
    let (_, out) = fx.run(&["ack", &id, "--for", "90d"]);
    assert!(out.contains("until 2026-11-26 12:00:00") && out.contains("at most 30 days"), "{out}");
    assert_ne!(fx.run(&["ack", &id, "--for", "2d", "--until", "2026-11-05"]).0, 0, "--for and --until do not combine");
    let (code, out) = fx.run(&["ack", &id, "--until", "2026-10-01"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("not in the future"), "{out}");
    assert_eq!(fx.run(&["ack", &id, "--for", "soon"]).0, 1);
}

#[test]
fn a_snooze_holds_back_a_scope_and_is_listed_and_cleared() {
    let fx = Fx::new();
    warm(&fx);
    assert_eq!(fx.run(&["watch", "--dry-run"]).0, 1);
    let (code, out) = fx.run(&["snooze", "--drive", "Library", "--for", "4h", "--note", "swapping a cable"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Snoozed drive Library until 2026-10-27 16:00:00") && out.contains("never snoozed"), "{out}");
    let (code, out) = fx.run(&["watch", "--dry-run"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("0 acknowledged, 1 snoozed"), "{out}");
    assert!(fx.run(&["ack", "--list"]).1.contains("drive Library until 2026-10-27 16:00:00 - swapping a cable"));
    assert_eq!(fx.run(&["snooze", "--clear"]).0, 0);
    assert_eq!(fx.run(&["watch", "--dry-run"]).0, 1);
    // scopes
    assert_eq!(fx.run(&["snooze", "--kind", "temperature-high"]).0, 0);
    assert_eq!(fx.run(&["watch", "--dry-run"]).0, 0);
    assert_eq!(fx.run(&["snooze", "--clear"]).0, 0);
    assert_eq!(fx.run(&["snooze", "--all", "--for", "30d"]).1.matches("at most 7 days").count(), 1, "the cap is said");
    assert_eq!(fx.run(&["snooze"]).0, 1, "no scope");
    let (code, out) = fx.run(&["snooze", "--kind", "nonsense"]);
    assert_eq!(code, 1);
    assert!(out.contains("is not a kind of finding") && out.contains("temperature-high"), "{out}");
}

#[test]
fn a_snooze_does_not_cover_an_alert() {
    let fx = Fx::new();
    assert_eq!(fx.run(&["expect", "L", "online"]).0, 0);
    assert_eq!(fx.run(&["snooze", "--all"]).0, 0);
    let (code, out) = fx.run(&["watch", "--dry-run"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("Expected online. Not connected"), "{out}");
}

#[test]
fn a_damaged_acks_file_hides_nothing_is_reported_and_is_never_written_over() {
    let fx = Fx::new();
    warm(&fx);
    let id = id_of_code(&fx, "temperature-high");
    assert_eq!(fx.run(&["ack", &id]).0, 0);
    fs::write(fx.home().join("acks.json"), "{broken").unwrap();
    let f = json_of(&fx, &["status", "--json"]);
    assert!(f["alerts"].as_array().unwrap().iter().any(|a| a["code"] == "acks-damaged"), "{f}");
    assert_eq!(f["acknowledged"], json!([]), "nothing is acknowledged while the file is damaged");
    assert_eq!(fx.run(&["watch", "--dry-run"]).0, 1, "the finding is reported again");
    assert!(fx.home().join("acks.json.damaged").exists(), "a copy is kept");
    let (code, out) = fx.run(&["ack", &id]);
    assert_eq!(code, 1, "{out}");
    assert_eq!(fs::read_to_string(fx.home().join("acks.json")).unwrap(), "{broken", "the damaged file is left for the person to repair");
    assert_eq!(fx.run(&["snooze", "--all"]).0, 1);
}

#[test]
fn watch_plans_what_to_tell_and_a_drive_expected_online_must_be_missing_twice() {
    let fx = Fx::new();
    assert_eq!(fx.run(&["expect", "L", "online"]).0, 0);
    let notify_of = |now: &str| {
        let (code, out) = watch_at(&fx, now, &["watch", "--scheduled"]);
        assert_eq!(code, 0, "{out}");
        heartbeat(&fx)
    };
    let first = notify_of("2026-10-27 12:00");
    assert_eq!(first["notify"]["toast"], 0, "missing in one run only: not yet told");
    assert!(first["delivery"]["toast"].as_str().unwrap().contains("nothing to send"), "{first}");
    let second = notify_of("2026-10-27 12:30");
    assert_eq!(second["notify"]["toast"], 1, "missing in two runs in a row: it would be told");
    assert!(
        second["delivery"]["toast"].as_str().unwrap().contains("not sent: the toast channel is not set up (jbod notify --register) (1 would be told)"),
        "{second}"
    );
    assert!(fx.home().join("notify-state.json").exists());
    // nothing was delivered, so nothing is marked as told: the next run would try again
    assert_eq!(notify_of("2026-10-27 13:00")["notify"]["toast"], 1);
    assert!(!fx.path("toasts.jsonl").exists(), "nothing is shown while the channel is not set up");
}

fn toasts(fx: &Fx) -> Vec<Value> {
    fs::read_to_string(fx.path("toasts.jsonl")).unwrap_or_default().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

#[test]
fn notify_says_what_it_would_write_and_writes_nothing_until_asked() {
    let fx = Fx::new();
    let (code, out) = fx.run(&["notify"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Set up:  no") && out.contains(r"HKCU\Software\Classes\AppUserModelId\JbodSuite.Watch"), "{out}");
    assert!(!fx.path("toasts.jsonl.registered").exists() && fx.home_is_untouched(), "asking changes nothing");
    let (code, out) = fx.run(&["notify", "--test"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("nothing was shown") && out.contains("jbod notify --register"), "{out}");
    assert!(!fx.path("toasts.jsonl").exists());
    assert_eq!(fx.run(&["notify", "--test", "--register"]).0, 2, "one thing at a time");
    assert_eq!(fx.run(&["notify", "--register", "--unregister"]).0, 2);
}

#[test]
fn notify_register_test_and_unregister_each_do_only_their_one_thing() {
    let fx = Fx::new();
    let (code, out) = fx.run(&["notify", "--register"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("DisplayName = \"JBOD suite\"") && out.contains("To undo: jbod notify --unregister"), "{out}");
    assert!(fx.path("toasts.jsonl.registered").exists());
    assert!(fx.run(&["notify"]).1.contains("Set up:  yes"));
    let (code, out) = fx.run(&["notify", "--test"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Nothing was recorded"), "{out}");
    let shown = toasts(&fx);
    assert_eq!(shown.len(), 1);
    assert_eq!((shown[0]["title"].as_str(), shown[0]["keys"].clone()), (Some("JBOD suite"), json!([])));
    assert!(fx.home_is_untouched(), "a test toast writes nothing to the suite's folder");
    let (code, out) = fx.run(&["notify", "--unregister"]);
    assert_eq!(code, 0, "{out}");
    assert!(!fx.path("toasts.jsonl.registered").exists());
    assert_eq!(fx.run(&["notify", "--unregister"]).0, 0, "removing what is not there is not an error");
}

#[test]
fn a_tier_one_finding_is_toasted_once_marked_told_and_not_repeated_within_four_hours() {
    let fx = Fx::new();
    assert_eq!(fx.run(&["expect", "L", "online"]).0, 0);
    assert_eq!(fx.run(&["notify", "--register"]).0, 0);
    let run = |now: &str| {
        let (code, out) = watch_at(&fx, now, &["watch", "--scheduled"]);
        assert_eq!(code, 0, "{out}");
        heartbeat(&fx)
    };
    assert!(run("2026-10-27 12:00")["delivery"]["toast"].as_str().unwrap().contains("nothing to send"));
    let told = run("2026-10-27 12:30");
    assert!(told["delivery"]["toast"].as_str().unwrap().starts_with("sent (1 finding(s), tier 1)"), "{told}");
    let shown = toasts(&fx);
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0]["reminder"], true);
    assert!(shown[0]["title"].as_str().unwrap().contains("Backup HDD"), "{}", shown[0]);
    let state: Value = serde_json::from_str(&fs::read_to_string(fx.home().join("notify-state.json")).unwrap()).unwrap();
    assert!(state["keys"].as_object().unwrap().values().any(|k| k["notify_count"] == 1), "told is recorded only after delivery: {state}");
    assert_eq!(run("2026-10-27 13:30")["notify"]["toast"], 0, "an hour later it is not due");
    assert_eq!(toasts(&fx).len(), 1);
    assert_eq!(run("2026-10-27 16:45")["notify"]["toast"], 1, "four hours later it is due again");
    assert_eq!(toasts(&fx).len(), 2);
}

#[test]
fn a_tier_two_finding_goes_out_as_one_quiet_digest_that_is_remembered_so_the_day_gets_only_one() {
    let fx = Fx::new();
    warm(&fx);
    assert_eq!(fx.run(&["notify", "--register"]).0, 0);
    let (code, out) = watch_at(&fx, "2026-10-27 08:30", &["watch", "--scheduled"]);
    assert_eq!(code, 0, "{out}");
    assert!(!fx.path("toasts.jsonl").exists(), "before 09:00 a digest does not go out");
    let (code, out) = watch_at(&fx, "2026-10-27 09:30", &["watch", "--scheduled"]);
    assert_eq!(code, 0, "{out}");
    let shown = toasts(&fx);
    assert_eq!(shown.len(), 1, "{out}");
    assert_eq!((shown[0]["digest"].clone(), shown[0]["reminder"].clone()), (json!(true), json!(false)));
    assert!(heartbeat(&fx)["delivery"]["toast"].as_str().unwrap().starts_with("sent (1 finding(s), digest)"), "{}", heartbeat(&fx));
    let state: Value = serde_json::from_str(&fs::read_to_string(fx.home().join("notify-state.json")).unwrap()).unwrap();
    assert!(state["last_digest_epoch"].is_number(), "the digest is remembered: {state}");
}

#[test]
fn a_toast_that_could_not_be_delivered_is_reported_not_marked_and_tried_again() {
    let fx = Fx::new();
    assert_eq!(fx.run(&["expect", "L", "online"]).0, 0);
    assert_eq!(fx.run(&["notify", "--register"]).0, 0);
    assert_eq!(watch_at(&fx, "2026-10-27 12:00", &["watch", "--scheduled"]).0, 0);
    let (code, out) = {
        let o = fx.cmd().env("JBOD_NOW", "2026-10-27 12:30").env("JBOD_TOAST_FAIL", "1").args(["watch", "--scheduled"]).output().unwrap();
        (o.status.code().unwrap_or(-1), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
    };
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("the toast was not delivered"), "{out}");
    assert!(heartbeat(&fx)["delivery"]["toast"].as_str().unwrap().starts_with("failed:"), "{}", heartbeat(&fx));
    assert!(fx.home().join("attention.md").exists(), "the finding is still written where it can be read");
    let state: Value = serde_json::from_str(&fs::read_to_string(fx.home().join("notify-state.json")).unwrap()).unwrap();
    assert!(state["keys"].as_object().unwrap().values().all(|k| k["notify_count"] == 0), "not marked as told: {state}");
    let (code, out) = watch_at(&fx, "2026-10-27 13:00", &["watch", "--scheduled"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(toasts(&fx).len(), 1, "the next run told it");
}

#[test]
fn the_doctor_says_whether_toasts_can_appear() {
    let fx = Fx::new();
    let find = |fx: &Fx| -> Value {
        let (_, out) = fx.run(&["doctor", "--json"]);
        let checks: Value = serde_json::from_str(&out).unwrap();
        checks.as_array().unwrap().iter().find(|c| c["name"] == "Toast channel").cloned().expect("a Toast channel check")
    };
    assert_eq!(find(&fx)["state"], "warn");
    assert_eq!(fx.run(&["notify", "--register"]).0, 0);
    assert_eq!(find(&fx)["state"], "ok");
}

#[test]
fn watch_puts_what_it_held_back_in_the_attention_file_and_the_heartbeat() {
    let fx = Fx::new();
    warm(&fx);
    let id = id_of_code(&fx, "temperature-high");
    assert_eq!(fx.run(&["ack", &id]).0, 0);
    assert_eq!(fx.run(&["watch", "--scheduled"]).0, 0);
    let md = fs::read_to_string(fx.home().join("attention.md")).unwrap();
    assert!(
        md.contains("1 acknowledged (listed, still in the verdict, reminders stopped):") && md.contains(&format!("[{id}] Library: Temperature: 61 C")),
        "{md}"
    );
    assert!(md.contains("nothing to interrupt for"), "{md}");
    let h = heartbeat(&fx);
    assert_eq!((h["notify"]["acknowledged"].as_u64(), h["issues"].as_u64()), (Some(1), Some(0)));
    assert_eq!(h["verdict"], "ATTENTION", "the heartbeat's verdict is the account's, not the watch list's");
}

#[test]
fn a_rise_past_the_acknowledged_value_reopens_it_and_the_lapsed_acknowledgement_is_removed() {
    let fx = Fx::new();
    let mut e = entry("S1", "Library", "R: Library", "SATA SSD", true);
    e["SmartSummary"] = json!("realloc 0, CRC 9, hours 1,000");
    e["PrevSmartSummary"] = json!("realloc 0, CRC 7, hours 900");
    e["PrevSmartDate"] = json!("2026-10-22 18:05");
    fx.put("inv.json", &json!([e.clone(), entry("S2", "Backup HDD", "L: Backup HDD", "HDD", false)]));
    let id = id_of_code(&fx, "counter-rose");
    assert_eq!(fx.run(&["ack", &id]).0, 0);
    assert_eq!(fx.run(&["watch", "--scheduled"]).0, 0);
    assert_eq!(heartbeat(&fx)["notify"]["acknowledged"], 1);
    // the counter climbs
    e["SmartSummary"] = json!("realloc 0, CRC 12, hours 1,010");
    e["SmartDate"] = json!("2026-10-27 11:00");
    fx.put("inv.json", &json!([e, entry("S2", "Backup HDD", "L: Backup HDD", "HDD", false)]));
    let (code, out) = fx.run(&["watch"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("Interface CRC errors: 7 to 12"), "{out}");
    let h = heartbeat(&fx);
    assert_eq!((h["notify"]["reopened"].as_u64(), h["notify"]["toast"].as_u64(), h["notify"]["acknowledged"].as_u64()), (Some(1), Some(1), Some(0)));
    assert_eq!(acks_file(&fx)["acks"], json!([]), "the lapsed acknowledgement is removed so it does not reopen on every run");
}

#[test]
fn a_dry_run_leaves_the_planner_state_alone() {
    let fx = Fx::new();
    warm(&fx);
    assert_eq!(fx.run(&["watch", "--dry-run"]).0, 1);
    assert!(!fx.home().join("notify-state.json").exists());
}

#[test]
fn explain_and_history_say_when_the_inventory_could_not_be_read() {
    let fx = Fx::new();
    fs::remove_file(fx.path("inv.json")).unwrap();
    let (code, out) = fx.run(&["history", "R"]);
    assert_eq!(code, 4, "a live volume can still be named, but the view says the inventory is missing and exits 4: {out}");
    assert!(out.contains("Note: inventory could not be read"), "{out}");
    let fx = Fx::new();
    let (code, out) = fx.run(&["explain", "R"]);
    assert_eq!(code, 0, "{out}");
    fs::remove_file(fx.path("live.json")).unwrap();
    let (code, out) = fx.run(&["explain", "R"]);
    assert_eq!(code, 4, "{out}");
    assert!(out.contains("Note: live could not be read"), "{out}");
}

// ------------------------------------------------------------------------------------------------------------------ review 3: what the fixes pin

fn offline_left_on_config(fx: &Fx) {
    // a limit below zero makes a drive that is expected offline and switched on an issue at once (the clock the real run uses cannot be moved by a test)
    fs::create_dir_all(fx.home()).unwrap();
    fs::write(fx.home().join("config.json"), r#"{"offlineMaxHours": -1, "drives": {"S1": {"expected": "offline"}}}"#).unwrap();
}

fn watch_id(out: &str, needle: &str) -> String {
    let line = out.lines().find(|l| l.contains(needle)).unwrap_or_else(|| panic!("no `{needle}` in {out}"));
    line.split(['[', ']']).nth(1).unwrap().to_string()
}

#[test]
fn something_only_watch_lists_can_be_acknowledged_by_the_id_watch_printed() {
    let fx = Fx::new();
    offline_left_on_config(&fx);
    let (code, out) = fx.run(&["watch", "--dry-run"]);
    assert_eq!(code, 1, "{out}");
    let id = watch_id(&out, "Switched on for");
    let (code, out) = fx.run(&["ack", &id]);
    assert_eq!(code, 0, "the id watch printed is accepted: {out}");
    let (code, out) = fx.run(&["watch", "--dry-run"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("1 acknowledged"), "{out}");
}

#[test]
fn the_heartbeat_and_the_attention_file_are_never_more_cheerful_than_watch() {
    let fx = Fx::new();
    offline_left_on_config(&fx);
    assert_eq!(fx.run(&["watch", "--scheduled"]).0, 0);
    let h = heartbeat(&fx);
    assert_eq!(
        (h["verdict"].as_str(), h["issues"].as_u64()),
        (Some("ATTENTION"), Some(1)),
        "a drive left on is an issue watch found, so the heartbeat cannot say OK: {h}"
    );
    let md = fs::read_to_string(fx.home().join("attention.md")).unwrap();
    assert!(md.contains("the verdict above does not count"), "{md}");
}

#[test]
fn watch_never_says_nothing_needs_attention_beside_a_verdict_that_is_not_ok() {
    let fx = Fx::new();
    warm(&fx);
    let id = id_of_code(&fx, "temperature-high");
    assert_eq!(fx.run(&["ack", &id]).0, 0);
    let (code, out) = fx.run(&["watch", "--dry-run", "--quiet"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("nothing new needs attention. Verdict: ATTENTION.") && out.contains("1 acknowledged"),
        "even --quiet says what the account still says: {out}"
    );
    assert!(!out.contains("nothing needs attention."), "{out}");
    // an input that cannot be read, snoozed for maintenance
    let fx = Fx::new();
    fs::remove_file(fx.path("ev.json")).unwrap();
    assert_eq!(fx.run(&["snooze", "--all", "--for", "2h"]).0, 0);
    let (code, out) = fx.run(&["watch", "--dry-run"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Verdict: ATTENTION.") && out.contains("not read (events)") && out.contains("1 snoozed"), "{out}");
    let (code, out) = fx.run(&["watch", "--scheduled", "--dry-run"]);
    assert_eq!(code, 4, "{out}");
}

#[test]
fn an_ack_is_refused_for_the_config_file_and_a_new_problem_under_the_same_id_is_not_covered() {
    let fx = Fx::new();
    fs::create_dir_all(fx.home()).unwrap();
    fs::write(fx.home().join("config.json"), "{broken").unwrap();
    let id = id_of_code(&fx, "config-damaged");
    let (code, out) = fx.run(&["ack", &id]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("cannot be acknowledged"), "{out}");
    // a finding with no number is acknowledged for what it said: when it says something else the acknowledgement no longer covers it
    let fx = Fx::new();
    fx.put("g.json", &json!([{"name": "Docs", "tier": 1, "status": "NEEDS COPY", "haveSound": 1, "wanted": 2}]));
    let id = id_of_code(&fx, "protection-short");
    assert_eq!(fx.run(&["ack", &id]).0, 0);
    assert_eq!(fx.run(&["watch", "--dry-run"]).0, 0, "covered while it says the same");
    fx.put("g.json", &json!([{"name": "Docs", "tier": 1, "status": "NEEDS COPY", "haveSound": 0, "wanted": 2}, {"name": "Taxes", "tier": 1, "status": "NEEDS COPY", "haveSound": 0, "wanted": 2}]));
    let (code, out) = fx.run(&["watch", "--dry-run"]);
    assert_eq!(code, 1, "three sets short instead of one is not what was acknowledged: {out}");
}

#[test]
fn watch_reports_windows_returning_no_volumes() {
    let fx = Fx::new();
    fx.put("live.json", &json!([]));
    let (code, out) = fx.run(&["watch", "--dry-run"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("Windows returned no volumes"), "{out}");
}

#[test]
fn a_scheduled_run_that_could_not_write_what_it_found_does_not_exit_zero() {
    let fx = Fx::new();
    fs::create_dir_all(fx.home().join("attention.md")).unwrap(); // a directory where the file belongs
    let (code, out) = fx.run(&["watch", "--scheduled"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("attention.md was not written"), "{out}");
    let fx = Fx::new();
    fs::create_dir_all(fx.home().join("notify-state.json")).unwrap();
    let (code, out) = fx.run(&["watch", "--scheduled"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("notify-state.json"), "{out}");
}

#[test]
fn a_snooze_by_drive_letter_is_stored_as_the_drive_and_a_snooze_of_nothing_is_refused() {
    let fx = Fx::new();
    warm(&fx);
    assert_eq!(fx.run(&["snooze", "--drive", "R"]).0, 0);
    assert_eq!(acks_file(&fx)["snoozes"][0]["drive"], "Library");
    assert_eq!(fx.run(&["watch", "--dry-run"]).0, 0, "the letter reached the drive");
    let (code, out) = fx.run(&["snooze", "--drive", "nobody"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("does not name exactly one drive"), "{out}");
}

#[test]
fn a_second_acknowledgement_replaces_the_first_and_an_expired_one_is_neither_listed_nor_counted() {
    let fx = Fx::new();
    warm(&fx);
    let id = id_of_code(&fx, "temperature-high");
    assert_eq!(fx.run(&["ack", &id, "--for", "1d"]).0, 0);
    assert_eq!(fx.run(&["ack", &id, "--for", "2d"]).0, 0);
    assert_eq!(acks_file(&fx)["acks"].as_array().unwrap().len(), 1, "one acknowledgement per finding");
    // an acknowledgement that has run out
    let mut f = acks_file(&fx);
    f["acks"][0]["expires_at_epoch"] = json!(1);
    fs::write(fx.home().join("acks.json"), f.to_string()).unwrap();
    assert!(fx.run(&["ack", "--list"]).1.contains("No acknowledgements or snoozes in force."));
    assert_eq!(json_of(&fx, &["status", "--json"])["acknowledged"], json!([]));
    assert_eq!(fx.run(&["watch", "--dry-run"]).0, 1, "and it no longer holds anything back");
}

#[test]
fn the_heartbeat_keeps_the_keys_it_does_not_know_and_counts_what_the_planner_decided() {
    let fx = Fx::new();
    fs::create_dir_all(fx.home()).unwrap();
    fs::write(fx.home().join("heartbeat.json"), r#"{"v":1,"future":{"keep":"me"}}"#).unwrap();
    assert_eq!(fx.run(&["watch", "--scheduled"]).0, 0);
    let h = heartbeat(&fx);
    assert_eq!(h["future"]["keep"], "me");
    for k in ["toast", "digest", "acknowledged", "snoozed", "resolved", "reopened"] {
        assert!(h["notify"][k].is_u64(), "{k} is counted: {h}");
    }
}

#[test]
fn history_lists_readings_by_their_date_whatever_order_the_file_holds_them_in() {
    let fx = Fx::new();
    fs::create_dir_all(fx.home()).unwrap();
    let rec =
        |date: &str| json!({"t": "x", "serial": "S1", "name": "Library", "smartDate": date, "health": "PASSED", "summary": "realloc 0, hours 900"}).to_string();
    fs::write(fx.home().join("history.jsonl"), format!("{}\n{}\n{}\n", rec("2026-10-27 08:00"), rec("2026-10-20 08:00"), rec("2026-10-24 08:00"))).unwrap();
    let (_, out) = fx.run(&["history", "R"]);
    assert!(out.contains("from 2026-10-20 08:00 to 2026-10-27 08:00, spanning 7 d"), "{out}");
    let dates: Vec<&str> = out.lines().filter(|l| l.starts_with("  2026")).map(|l| &l[2..18]).collect();
    assert_eq!(dates, ["2026-10-20 08:00", "2026-10-24 08:00", "2026-10-27 08:00"]);
}

#[test]
fn the_registry_says_who_may_run_each_command_and_ack_is_not_for_an_agent() {
    let docs = registry(&Fx::new());
    let by = |n: &str| docs.iter().find(|c| c["name"] == n).unwrap().clone();
    for n in ["ack", "snooze", "unack", "expect", "bays", "backup-day"] {
        assert_eq!(by(n)["runBy"], "user-only", "{n}");
    }
    for n in ["status", "explain", "health", "watch", "record"] {
        assert_eq!(by(n)["runBy"], "agent-ok", "{n}");
    }
    assert_eq!(by("ack")["effect"], "silences-reminders");
    assert!(by("watch")["writes"].as_str().unwrap().contains("notify-state.json"));
    let agent = fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("docs").join("agent-commands.md")).unwrap();
    assert!(agent.contains("state the person's decision: do not run them unasked"), "the agent file says so");
}

// ------------------------------------------------------------------------------------------------------------------ slice 8: doctor and schedule

const TASK_OK: &str = "TaskName: \\JBOD Watch\nNext Run Time: 10/27/2026 4:00:00 PM\nStatus: Ready\nLast Run Time: 10/27/2026 12:00:03 PM\nLast Result: 0\nScheduled Task State: Enabled\n";

/// Run `doctor` with the scheduler's answer and smartctl replaced by fixtures. `task` None leaves the file out (not scheduled); `smartctl` false leaves it out (not installed).
fn doctor_at(fx: &Fx, task: Option<&str>, smartctl: bool, args: &[&str]) -> (i32, String) {
    let task_file = fx.path("schtasks.txt");
    let _ = fs::remove_file(&task_file);
    if let Some(t) = task {
        fs::write(&task_file, t).unwrap();
    }
    let smart = fx.path("smartctl.exe");
    let _ = fs::remove_file(&smart);
    if smartctl {
        fs::write(&smart, "x").unwrap();
    }
    let out = fx.cmd().env("JBOD_SCHTASKS_FILE", &task_file).env("JBOD_SMARTCTL", &smart).arg("doctor").args(args).output().unwrap();
    (out.status.code().unwrap_or(-1), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[test]
fn doctor_with_everything_in_place_says_ok_thirteen_times() {
    let fx = Fx::new();
    assert_eq!(fx.run(&["notify", "--register"]).0, 0);
    assert_eq!(fx.run(&["watch", "--scheduled"]).0, 0); // a heartbeat to find
    let two =
        format!("{}\n{}", TASK_OK.replace("\\JBOD Watch\n", "\\JBOD Watch (every 4 hours)\n"), TASK_OK.replace("\\JBOD Watch\n", "\\JBOD Watch (at logon)\n"));
    let (code, out) = doctor_at(&fx, Some(&two), true, &[]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("13 ok, 0 warn, 0 unknown, 0 fail."), "{out}");
    assert!(out.contains("State folder writable:") && out.contains("Scheduled task: `JBOD Watch (every 4 hours)`: last result 0"), "{out}");
    assert!(!fx.home().join("doctor.probe").exists(), "the probe file is removed");
}

#[test]
fn doctor_warns_about_what_is_missing_without_failing_the_run() {
    let fx = Fx::new();
    let (code, out) = doctor_at(&fx, None, false, &[]);
    assert_eq!(code, 0, "warnings are printed and do not fail the run: {out}");
    for needle in [
        "warn    smartctl:",
        "warn    Scheduled task: `JBOD Watch (every 4 hours)` is not scheduled",
        "warn    Scheduled task: `JBOD Watch (at logon)` is not scheduled",
        "warn    Last scheduled check: none yet",
    ] {
        assert!(out.contains(needle), "{needle}: {out}");
    }
}

#[test]
fn doctor_fails_on_a_damaged_file_a_failed_task_and_an_unreadable_event_log() {
    let fx = Fx::new();
    fs::create_dir_all(fx.home()).unwrap();
    fs::write(fx.home().join("config.json"), "{broken").unwrap();
    let (code, out) = doctor_at(&fx, Some(TASK_OK), true, &[]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("FAIL    config.json:"), "{out}");
    let fx = Fx::new();
    let (code, out) = doctor_at(&fx, Some(&TASK_OK.replace("Last Result: 0", "Last Result: 1")), true, &[]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("FAIL    Scheduled task:") && out.contains("last result 1 (0x1)"), "{out}");
    let fx = Fx::new();
    fs::remove_file(fx.path("ev.json")).unwrap();
    let (code, out) = doctor_at(&fx, Some(TASK_OK), true, &[]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("FAIL    Event log query:"), "{out}");
}

#[test]
fn doctor_says_unknown_and_exits_4_when_the_scheduler_cannot_be_read() {
    let fx = Fx::new();
    assert_eq!(fx.run(&["watch", "--scheduled"]).0, 0);
    let (code, out) = doctor_at(&fx, Some("Nom de la tache : JBOD\nEtat : Pret\n"), true, &[]);
    assert_eq!(code, 4, "a check that could not be made is not ok: {out}");
    assert!(out.contains("unknown Scheduled task:") && out.contains("could not ask the scheduler") && out.contains("never as ok"), "{out}");
}

#[test]
fn doctor_json_lists_every_check_with_its_state() {
    let fx = Fx::new();
    let (code, out) = doctor_at(&fx, None, false, &["--json"]);
    assert_eq!(code, 0, "{out}");
    let checks: Vec<Value> = serde_json::from_str(&out).unwrap();
    assert_eq!(checks.len(), 13);
    assert!(checks.iter().any(|c| c["name"] == "smartctl" && c["state"] == "warn"));
    assert!(checks.iter().all(|c| ["ok", "warn", "unknown", "fail"].contains(&c["state"].as_str().unwrap())));
}

#[test]
fn doctor_reports_a_damaged_heartbeat_and_skipped_history_lines() {
    let fx = Fx::new();
    fs::create_dir_all(fx.home()).unwrap();
    fs::write(fx.home().join("heartbeat.json"), "{broken").unwrap();
    fs::write(fx.home().join("history.jsonl"), "{torn").unwrap();
    let (code, out) = doctor_at(&fx, Some(TASK_OK), true, &[]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("FAIL    heartbeat.json:") && out.contains("warn    history.jsonl: 1 line(s) of history.jsonl could not be read"), "{out}");
}

#[test]
fn schedule_prints_two_commands_that_run_as_the_person_and_creates_nothing() {
    let fx = Fx::new();
    let exe = r"C:\Program Files\jbod suite\jbod.exe";
    let (code, out) = fx.run(&["schedule", "--exe", exe]);
    assert_eq!(code, 0, "{out}");
    let commands: Vec<&str> = out.lines().map(str::trim).filter(|l| l.starts_with("schtasks /create /tn \"JBOD Watch (")).collect();
    assert_eq!(commands.len(), 2, "{out}");
    assert!(commands[0].contains("/sc HOURLY /mo 4") && commands[1].contains("/sc ONLOGON /delay 0001:00"), "{commands:?}");
    for c in &commands {
        assert!(c.contains("/rl LIMITED /it"), "{c}");
        let start = c.find("/tr ").unwrap() + 4;
        let end = c.find(" /rl").unwrap();
        let arg = &c[start..end];
        assert_eq!(
            arg[1..arg.len() - 1].replace("\\\"", "\""),
            format!("\"{exe}\" watch --scheduled"),
            "the /tr argument parses back to the program and its arguments"
        );
    }
    let low = out.to_lowercase();
    assert!(!low.contains("highest") && !low.contains("/ru"), "{out}");
    assert!(out.contains("not elevated") && out.contains("creates nothing itself"), "{out}");
    assert!(fx.home_is_untouched(), "schedule writes nothing, not even the state folder");
}

#[test]
fn schedule_xml_is_the_task_file_with_catch_up_and_nothing_elevated() {
    let fx = Fx::new();
    let (code, out) = fx.run(&["schedule", "--xml", "--exe", r"C:\R&D\jbod.exe"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.starts_with("<?xml"), "only the file is printed: {out}");
    assert!(out.contains("<StartWhenAvailable>true</StartWhenAvailable>") && out.contains("<RunLevel>LeastPrivilege</RunLevel>"), "{out}");
    assert!(out.contains(r"<Command>C:\R&amp;D\jbod.exe</Command>"), "{out}");
    assert!(!out.to_lowercase().contains("system"), "{out}");
    let (_, default) = fx.run(&["schedule"]);
    assert!(default.contains("jbod.exe\\\" watch --scheduled"), "without --exe it names this program: {default}");
}

#[test]
fn doctor_checks_the_one_task_of_the_task_file_when_that_is_what_exists() {
    let fx = Fx::new();
    assert_eq!(fx.run(&["notify", "--register"]).0, 0);
    assert_eq!(fx.run(&["watch", "--scheduled"]).0, 0);
    let (code, out) = doctor_at(&fx, Some(TASK_OK), true, &[]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("12 ok, 0 warn, 0 unknown, 0 fail.") && out.contains("Scheduled task: `JBOD Watch`: last result 0"), "{out}");
    assert!(!out.contains("(every 4 hours)"), "the two-command layout is not also reported as missing: {out}");
    // one of the two-command tasks present and the other not
    let only_logon = TASK_OK.replace("\\JBOD Watch\n", "\\JBOD Watch (at logon)\n");
    let (code, out) = doctor_at(&fx, Some(&only_logon), true, &[]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("warn    Scheduled task: `JBOD Watch (every 4 hours)` is not scheduled")
            && out.contains("ok      Scheduled task: `JBOD Watch (at logon)`: last result 0"),
        "{out}"
    );
}

// ------------------------------------------------------------------------------------------------------------------ the window

struct Window {
    child: std::process::Child,
    port: u16,
    /// kept open: a pipe closed early would make the program's later output fail
    _stdout: std::io::BufReader<std::process::ChildStdout>,
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn open_window(fx: &Fx) -> Window {
    use std::io::{BufRead, BufReader};
    let mut c = std::process::Command::new(assert_cmd::cargo::cargo_bin("jbod"));
    c.args(["ui", "--port", "0", "--no-open"]).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).env_clear();
    for (k, v) in [
        ("JBOD_HOME", fx.home()),
        ("JBOD_INVENTORY", fx.path("inv.json")),
        ("JBOD_LIVE_FILE", fx.path("live.json")),
        ("JBOD_EVENTS_FILE", fx.path("ev.json")),
        ("JBOD_GUARD_FILE", fx.path("g.json")),
        ("JBOD_DROPS_FILE", fx.path("drops-events.json")),
    ] {
        c.env(k, v);
    }
    c.env("JBOD_NOW", "2026-10-27 12:00");
    // sockets need the system folder on Windows; nothing else of the environment is passed on
    if let Some(root) = std::env::var_os("SystemRoot") {
        c.env("SystemRoot", root);
    }
    let mut child = c.spawn().unwrap();
    let mut first = String::new();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    stdout.read_line(&mut first).unwrap();
    let port: u16 = first.trim().rsplit(':').next().unwrap().trim_end_matches('/').parse().unwrap_or_else(|_| panic!("no address in {first:?}"));
    Window { child, port, _stdout: stdout }
}

fn window_get(w: &Window, path: &str) -> (u16, String) {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect(("127.0.0.1", w.port)).unwrap();
    s.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
    write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n", w.port).unwrap();
    let mut text = String::new();
    let _ = s.read_to_string(&mut text);
    let status = text.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    (status, text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default())
}

#[test]
fn ui_serves_the_same_picture_as_status_and_runs_nothing() {
    let fx = Fx::new();
    let w = open_window(&fx);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let env = loop {
        let (code, body) = window_get(&w, "/api/status");
        assert_eq!(code, 200, "{body}");
        let v: Value = serde_json::from_str(&body).unwrap();
        if !v["status"].is_null() {
            break v;
        }
        assert!(std::time::Instant::now() < until, "the first picture never came: {body}");
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    let (_, out) = fx.run(&["status", "--json"]);
    let cli: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(env["status"]["verdict"], cli["verdict"]);
    assert_eq!(env["status"]["drives"].as_array().unwrap().len(), cli["drives"].as_array().unwrap().len());
    assert!(env["error"].is_null(), "{env}");

    let (code, body) = window_get(&w, "/api/explain?drive=Library");
    assert_eq!(code, 200, "{body}");
    let explained: Value = serde_json::from_str(&body).unwrap();
    assert!(!explained["rules"].as_array().unwrap().is_empty(), "{body}");
    let (code, body) = window_get(&w, "/api/explain?drive=Nobody");
    assert_eq!(code, 502, "{body}");
    let (code, body) = window_get(&w, "/api/history?drive=Library");
    assert_eq!(code, 200, "{body}");
    let (code, body) = window_get(&w, "/api/doctor");
    assert_eq!(code, 200, "{body}");
    assert!(body.contains("State folder"), "{body}");

    let (code, page) = window_get(&w, "/");
    assert_eq!(code, 200);
    assert!(page.contains("<title>Drives</title>"));
    // looking at the window wrote nothing about the drives
    let names: Vec<String> = fs::read_dir(fx.home()).map(|d| d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    assert!(
        !names.iter().any(|n| n == "history.jsonl" || n == "acks.json" || n == "watch-state.json" || n == "heartbeat.json" || n == "attention.md"),
        "{names:?}"
    );
}

fn folder_snapshot(dir: &std::path::Path) -> Vec<(String, u64)> {
    let mut v: Vec<(String, u64)> =
        fs::read_dir(dir).unwrap().map(|e| e.unwrap()).map(|e| (e.file_name().to_string_lossy().into_owned(), e.metadata().unwrap().len())).collect();
    v.sort();
    v
}

fn percent(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

#[test]
fn ui_writes_and_copies_nothing_even_with_damaged_files_and_double_clicks() {
    let fx = Fx::new();
    fs::create_dir_all(fx.home()).unwrap();
    for f in ["acks.json", "heartbeat.json", "watch-state.json", "notify-state.json"] {
        fs::write(fx.home().join(f), "{nope").unwrap();
    }
    let before = folder_snapshot(&fx.home());
    let w = std::sync::Arc::new(open_window(&fx));
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while window_get(&w, "/api/status").1.contains("\"status\":null") {
        assert!(std::time::Instant::now() < until, "no picture");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let doctors: Vec<_> = (0..4)
        .map(|_| {
            let w = w.clone();
            std::thread::spawn(move || window_get(&w, "/api/doctor"))
        })
        .collect();
    for d in doctors {
        let (code, body) = d.join().unwrap();
        assert_eq!(code, 200, "{body}");
        let checks: Value = serde_json::from_str(&body).unwrap();
        let folder = checks.as_array().unwrap().iter().find(|c| c["name"] == "State folder").expect("the state folder check");
        assert_ne!(folder["state"], "fail", "two requests at once do not break each other: {body}");
    }
    window_get(&w, "/api/status?refresh=1");
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert_eq!(folder_snapshot(&fx.home()), before, "the folder is exactly as it was: no .damaged copy, no probe file, nothing rewritten");
}

#[test]
fn ui_explains_a_drive_by_its_identity_so_a_shared_letter_or_serial_cannot_confuse_it() {
    let fx = Fx::new();
    let w = open_window(&fx);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let status = loop {
        let v: Value = serde_json::from_str(&window_get(&w, "/api/status").1).unwrap();
        if !v["status"].is_null() {
            break v;
        }
        assert!(std::time::Instant::now() < until, "no picture");
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    for d in status["status"]["drives"].as_array().unwrap() {
        let id = d["id"].as_str().unwrap();
        let (code, body) = window_get(&w, &format!("/api/explain?drive={}", percent(id)));
        assert_eq!(code, 200, "{id}: {body}");
        let e: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(e["verdict"].as_str().unwrap().to_uppercase(), d["verdict"].as_str().unwrap().to_uppercase(), "{id}");
    }
    assert!(status["status"]["storageTrouble"].as_array().is_some_and(|a| a.iter().any(|k| k == "disk 7")), "the window is told which event keys count");
    // the lookout: the scheduled check's proof of life, judged by doctor's own rule; with no heartbeat in the fixture it has not run
    let lookout = &status["status"]["lookout"];
    assert_eq!(lookout["ran"], false, "{lookout}");
    assert_eq!(lookout["state"], "warn", "never run is a warning, not ok: {lookout}");
    assert!(lookout["detail"].as_str().is_some_and(|d| d.contains("none yet")), "{lookout}");
    // the rat crew: one rat per drive, joined by identity, with the fact behind its mood
    let drives = status["status"]["drives"].as_array().unwrap();
    let crew = status["status"]["crew"].as_array().expect("the window is sent the crew");
    assert_eq!(crew.len(), drives.len());
    for d in drives {
        let r = crew.iter().find(|r| r["id"] == d["id"]).unwrap_or_else(|| panic!("no rat for {}", d["id"]));
        assert!(!r["why"].as_str().unwrap().is_empty() && !r["nickname"].as_str().unwrap().is_empty());
        if d["connected"] == false {
            assert!(r["mood"] == "missing" || r["mood"] == "away", "a drive that is not connected is not calm: {r}");
        }
        if d["verdict"] != "OK" {
            assert_ne!(r["mood"], "calm", "{r}");
        }
    }
}

#[test]
fn ui_says_when_the_port_is_taken() {
    let fx = Fx::new();
    let held = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = held.local_addr().unwrap().port().to_string();
    let (code, out) = fx.run(&["ui", "--port", &port, "--no-open"]);
    assert_ne!(code, 0, "{out}");
    assert!(out.contains("could not listen on 127.0.0.1"), "{out}");
}

fn window_picture(w: &Window) -> Value {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let v: Value = serde_json::from_str(&window_get(w, "/api/status").1).unwrap();
        if !v["status"].is_null() {
            return v;
        }
        assert!(std::time::Instant::now() < until, "no picture");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

#[test]
fn the_window_says_how_much_room_what_is_held_back_and_how_long_a_backup_has_been_on() {
    let fx = Fx::new();
    offline_left_on_config(&fx);
    assert_eq!(fx.run(&["watch", "--scheduled"]).0, 0);
    assert_eq!(fx.run(&["snooze", "--drive", "Library", "--for", "4h", "--note", "swapping a cable"]).0, 0);
    let w = open_window(&fx);
    let st = window_picture(&w)["status"].clone();
    let ids: Vec<String> = st["drives"].as_array().unwrap().iter().map(|d| d["id"].as_str().unwrap().to_string()).collect();
    let cap = st["capacity"].as_array().expect("the window is sent the room for space");
    assert!(!cap.is_empty() && cap.iter().all(|r| ids.contains(&r["id"].as_str().unwrap().to_string())), "each row is joined to a drive by identity: {cap:?}");
    let snoozes = st["snoozes"].as_array().expect("the window is sent the snoozes");
    assert_eq!(snoozes.len(), 1, "{snoozes:?}");
    assert_eq!(snoozes[0]["note"], "swapping a cable");
    let stays = &st["offlineStays"];
    assert_eq!(stays["maxHours"].as_f64(), Some(-1.0), "{stays}");
    let list = stays["stays"].as_array().unwrap();
    assert_eq!(list.len(), 1, "a drive expected offline and switched on is listed once the scheduled check has seen it: {stays}");
    assert!(ids.contains(&list[0]["id"].as_str().unwrap().to_string()) && list[0]["hours"].as_f64().unwrap() >= 0.0, "{stays}");
}

#[test]
fn the_window_never_turns_a_file_it_cannot_read_into_nothing_and_writes_nothing_beside_it() {
    let fx = Fx::new();
    fs::create_dir_all(fx.home()).unwrap();
    fs::write(fx.home().join("acks.json"), "{broken").unwrap();
    fs::write(fx.home().join("watch-state.json"), "{\"onSince\": {").unwrap();
    let w = open_window(&fx);
    let st = window_picture(&w)["status"].clone();
    assert!(st["snoozes"].is_null(), "an unreadable acknowledgement file is not 'no snoozes': {}", st["snoozes"]);
    assert!(st["offlineStays"].is_null(), "an unreadable watch record is not 'no stays': {}", st["offlineStays"]);
    assert!(
        !fx.home().join("acks.json.damaged").exists() && !fx.home().join("watch-state.json.damaged").exists(),
        "the window keeps no copy and writes no file"
    );
}

#[test]
fn the_window_lists_only_the_snoozes_still_running() {
    let fx = Fx::new();
    fs::create_dir_all(fx.home()).unwrap();
    // JBOD_NOW is 2026-10-27 12:00 local, 1793102400 on the notifier's clock
    let snooze = |note: &str, until: i64| json!({"scope": "all", "drive": "", "kind": "", "made_at": "x", "until": "x", "until_epoch": until, "note": note});
    fs::write(
        fx.home().join("acks.json"),
        json!({"acks": [], "snoozes": [snooze("ended", 1_793_102_400 - 3600), snooze("running", 1_793_102_400 + 3600), snooze("ends now", 1_793_102_400)]})
            .to_string(),
    )
    .unwrap();
    let w = open_window(&fx);
    let st = window_picture(&w)["status"].clone();
    let notes: Vec<&str> = st["snoozes"].as_array().unwrap().iter().map(|s| s["note"].as_str().unwrap()).collect();
    assert_eq!(notes, vec!["running"], "a snooze that has ended, or ends this second, is not listed");
}

// ------------------------------------------------------------------------------------------------------------------------------------------- the drop ledger

/// One event as the capture's test hook reads it: a record id, the provider, the id, the local time and the event's data values.
fn ev(rid: i64, provider: &str, id: i64, time: &str, data: &[&str]) -> Value {
    json!({"Chan": "System", "Rid": rid, "Provider": provider, "Id": id, "Time": time, "Data": data})
}

fn pnp(rid: i64, time: &str, device: &str) -> Value {
    json!({"Chan": "Microsoft-Windows-Kernel-PnP/Device Management", "Rid": rid, "Provider": "Microsoft-Windows-Kernel-PnP", "Id": 1010, "Time": time, "Data": [device]})
}

const HUB: &str = r"USB\VID_05E3&PID_0625\9&01000001&0&1";
const MFT: &str = r"R:\$Mft";

/// Two minutes before the fixed "now": R (disk 3) reset sixteen seconds apart.
fn a_burst_on_g() -> Value {
    json!([
        ev(10, "UASPStor", 129, "2026-10-27T11:58:00", &[r"\Device\RaidPort3"]),
        ev(11, "disk", 153, "2026-10-27T11:58:01", &[r"\Device\Harddisk3\DR3"]),
        ev(12, "UASPStor", 129, "2026-10-27T11:58:16", &[r"\Device\RaidPort3"]),
        ev(13, "disk", 153, "2026-10-27T11:58:17", &[r"\Device\Harddisk3\DR3"]),
    ])
}

#[test]
fn drops_starts_the_ledger_lists_the_incident_and_a_second_run_adds_nothing() {
    let fx = Fx::new();
    fx.no_ledger();
    fx.put("drops-events.json", &a_burst_on_g());
    let (code, out) = fx.run(&["drops"]);
    assert_eq!(code, 1, "a drop in the last 24 hours needs attention: {out}");
    assert!(out.contains("Kept 4 new event(s) in the ledger (4 in all)."), "{out}");
    assert!(out.contains("one drive") && out.contains("Library (serial S1): by disk 3, confirmed"), "{out}");
    assert!(fx.home().join("drops.jsonl").exists() && fx.home().join("drops-state.json").exists());
    let lines = fs::read_to_string(fx.home().join("drops.jsonl")).unwrap();
    assert_eq!(lines.lines().count(), 4);
    let first: Value = serde_json::from_str(lines.lines().next().unwrap()).unwrap();
    assert_eq!(first["who"], json!([]), "a UASPStor reset names a port, not a drive: {first}");
    let second: Value = serde_json::from_str(lines.lines().nth(1).unwrap()).unwrap();
    assert_eq!(second["who"][0]["name"], "Library", "the tie to the drive is stored when the event is kept: {second}");
    let (_, again) = fx.run(&["drops"]);
    assert!(again.contains("Kept 0 new event(s) in the ledger (4 in all)."), "a record id is kept once: {again}");
    assert_eq!(fs::read_to_string(fx.home().join("drops.jsonl")).unwrap().lines().count(), 4);
}

#[test]
fn an_event_read_soon_after_it_happened_is_confirmed_and_one_read_later_is_not() {
    let fx = Fx::new();
    fx.no_ledger();
    fx.put("drops-events.json", &a_burst_on_g());
    let v = json_of(&fx, &["drops", "--json"]);
    assert_eq!(v["incidents"][0]["scope"], "single-drive");
    assert_eq!(v["incidents"][0]["drives"][0]["confirmed"], true, "{v}");
    // the same kind of event read three hours after it happened
    fx.put("drops-events.json", &json!([ev(20, "disk", 153, "2026-10-27T09:00:00", &[r"\Device\Harddisk3\DR3"])]));
    let v = json_of(&fx, &["drops", "--json"]);
    let late = v["incidents"].as_array().unwrap().iter().find(|i| i["start"] == "2026-10-27T09:00:00").unwrap();
    assert_eq!(late["drives"][0]["confirmed"], false, "{late}");
}

#[test]
fn drops_without_capture_writes_nothing_and_says_the_history_is_not_kept() {
    let fx = Fx::new();
    fx.no_ledger();
    fx.put("drops-events.json", &a_burst_on_g());
    let (code, out) = fx.run(&["drops", "--no-capture"]);
    assert_eq!(code, 4, "{out}");
    assert!(out.contains("Drop history: UNAVAILABLE") && out.contains("Nothing was added to the ledger"), "{out}");
    assert!(out.contains("In what the Windows log holds now: 1 storage drop(s)"), "the log's own events are still shown: {out}");
    assert_eq!(fs::read_dir(fx.home()).map(|d| d.count()).unwrap_or(0), 0, "no state was written");
}

#[test]
fn a_ledger_that_was_never_kept_is_unavailable_in_status_and_never_no_drops() {
    let fx = Fx::new();
    fx.no_ledger();
    let (code, out) = fx.run(&["status"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Drop history: UNAVAILABLE"), "{out}");
    assert!(!out.contains("No storage incident"), "an absent ledger must not read as a quiet one: {out}");
    assert!(out.contains("Verdict: UNKNOWN"), "{out}");
    let (code, _) = fx.run(&["status", "--strict"]);
    assert_eq!(code, 4);
    let f = json_of(&fx, &["status", "--json"]);
    assert_eq!(f["drops"]["state"], "not-kept");
    assert!(f["unknowns"].as_array().unwrap().iter().any(|i| i["code"] == "drop-history-unavailable"), "{f}");
    let brief = fx.run(&["status", "--brief"]).1;
    assert!(brief.contains("Drop history: UNAVAILABLE"), "{brief}");
}

#[test]
fn a_kept_ledger_with_nothing_in_it_says_since_when() {
    let fx = Fx::new();
    let (_, out) = fx.run(&["status"]);
    assert!(out.contains("ledger kept since 2026-10-07 12:00"), "where the history begins is said: {out}");
    assert!(out.contains("No storage incident in the last 14 days."), "{out}");
    assert!(out.contains("Verdict: OK"), "{out}");
}

#[test]
fn a_drop_older_than_14_days_is_never_reported_as_none_since_the_ledger_began() {
    let fx = Fx::new();
    fx.no_ledger();
    // a drop on G 20 days before the fixed "now", kept in the ledger by a capture at the time (the log still holds it, so nothing is read again)
    fx.put("drops-events.json", &json!([ev(11, "disk", 153, "2026-10-07T12:30:00", &[r"\Device\Harddisk3\DR3"])]));
    let (code, out) = watch_at(&fx, "2026-10-07 12:31", &["drops"]);
    assert_eq!(code, 1, "{out}");
    assert_eq!(fs::read_to_string(fx.home().join("drops.jsonl")).unwrap().lines().count(), 1);
    let (_, out) = fx.run(&["status"]);
    assert!(!out.contains("in the ledger since"), "the counts cover 14 days, not the ledger: {out}");
    assert!(out.contains("No storage incident in the last 14 days."), "{out}");
}

#[test]
fn a_drop_history_with_a_hole_is_never_called_quiet_in_status_or_brief() {
    let fx = Fx::new();
    // the Windows log now begins after the ledger's last update: a gap
    let o = fx.cmd().env("JBOD_LOG_OLDEST", "2026-10-27 11:30").args(["status", "--brief"]).output().unwrap();
    let brief = String::from_utf8_lossy(&o.stdout).to_string();
    assert!(brief.contains("Drop history:"), "{brief}");
    assert!(!brief.contains("No storage incident in the last 14 days."), "a history with a hole is not a quiet one: {brief}");
    assert!(brief.contains("it has holes"), "{brief}");
}

#[test]
fn a_read_only_view_merges_what_the_log_holds_now_without_writing_it() {
    let fx = Fx::new();
    fx.put("drops-events.json", &a_burst_on_g());
    let (code, out) = fx.run(&["status", "--strict"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("Storage drops in the last 24 h: 1"), "{out}");
    assert!(out.contains("Last 24 h: 1; last 14 days: 1 storage drop(s)"), "{out}");
    assert!(fx.home_is_untouched(), "status keeps nothing: only watch and drops write the ledger");
}

#[test]
fn watch_keeps_the_new_events_and_a_dry_run_does_not() {
    let fx = Fx::new();
    fx.put("drops-events.json", &a_burst_on_g());
    let (code, out) = fx.run(&["watch", "--dry-run"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("Storage drops in the last 24 h"), "watch reports the drop: {out}");
    assert!(fx.home_is_untouched(), "a dry run leaves the ledger alone");
    let (code, out) = fx.run(&["watch", "--scheduled"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(fs::read_to_string(fx.home().join("drops.jsonl")).unwrap().lines().count(), 4);
    let beat: Value = serde_json::from_str(&fs::read_to_string(fx.home().join("heartbeat.json")).unwrap()).unwrap();
    assert_eq!(beat["delivery"]["drops"], "kept 4 new event(s) in drops.jsonl");
    assert_eq!(beat["sources"]["drops"]["state"], "read");
    let md = fs::read_to_string(fx.home().join("attention.md")).unwrap();
    assert!(md.contains("Storage drops in the last 24 h") && md.contains("## Drop history"), "{md}");
}

#[test]
fn the_first_watch_builds_the_ledger_and_says_so_instead_of_calling_it_missing() {
    let fx = Fx::new();
    fx.no_ledger();
    let (code, out) = fx.run(&["watch", "--scheduled"]);
    assert_eq!(code, 0, "{out}");
    let f = json_of(&fx, &["status", "--json"]);
    assert_eq!(f["drops"]["state"], "kept", "{f}");
}

#[test]
fn the_dock_being_removed_is_a_whole_dock_drop_and_repeated_ones_are_a_pattern() {
    let fx = Fx::new();
    fx.put(
        "drops-events.json",
        &json!([pnp(30, "2026-10-24T10:00:00", HUB), pnp(31, "2026-10-25T18:00:00", HUB), pnp(32, "2026-10-27T08:00:00", r"USB\VID_046D&PID_0AB7\mouse")]),
    );
    let without = json_of(&fx, &["drops", "--json", "--no-capture"]);
    assert_eq!(without["wholeEnclosure14d"], 0, "no dock is named until config.json names one: {without}");
    fx.put("home/config.json", &json!({"dockDevices": ["VID_05E3&PID_0625"], "dockDataDevices": ["VID_05E3&PID_0625"]}));
    let f = json_of(&fx, &["drops", "--json", "--no-capture"]);
    assert_eq!(f["wholeEnclosure14d"], 2, "the mouse receiver is not the dock: {f}");
    assert_eq!(f["incidents"].as_array().unwrap().len(), 2);
    let codes: Vec<&str> = f["findings"].as_array().unwrap().iter().map(|x| x["code"].as_str().unwrap()).collect();
    assert!(codes.contains(&"dock-drops-repeated"), "{codes:?}");
    assert!(!codes.contains(&"drop-recent"), "both are older than a day: {codes:?}");
}

#[test]
fn failed_writes_stay_until_an_acknowledgement_and_a_worse_count_reopens_them() {
    let fx = Fx::new();
    fx.put("drops-events.json", &json!([ev(40, "Ntfs", 50, "2026-10-26T20:00:00", &[MFT])]));
    let f = json_of(&fx, &["status", "--json"]);
    let item = f["needsAttention"].as_array().unwrap().iter().find(|i| i["code"] == "failed-writes").expect("a failed write is listed").clone();
    assert!(item["text"].as_str().unwrap().contains("may be incomplete; copies on this volume need re-verifying"), "{item}");
    let id = item["id"].as_str().unwrap().to_string();
    let (code, out) = fx.run(&["ack", &id]);
    assert_eq!(code, 0, "{out}");
    let f = json_of(&fx, &["status", "--json"]);
    assert!(!f["needsAttention"].as_array().unwrap().iter().any(|i| i["code"] == "failed-writes"), "an acknowledgement clears it: {f}");
    assert!(f["acknowledged"].as_array().unwrap().iter().any(|a| a["id"] == id.as_str()), "and it is listed as acknowledged");
    assert_eq!(f["drops"]["acknowledged"].as_array().unwrap().len(), 1);
    // another failed write is a worse number: the acknowledgement no longer covers it
    fx.put("drops-events.json", &json!([ev(40, "Ntfs", 50, "2026-10-26T20:00:00", &[MFT]), ev(41, "Ntfs", 50, "2026-10-27T10:00:00", &[MFT])]));
    let f = json_of(&fx, &["status", "--json"]);
    assert!(f["needsAttention"].as_array().unwrap().iter().any(|i| i["code"] == "failed-writes"), "reopened: {f}");
}

#[test]
fn a_copy_guardian_rehash_after_the_failed_write_clears_it_and_a_plain_scan_does_not() {
    let fx = Fx::new();
    // the failed write is 16 h before now
    fx.put("drops-events.json", &json!([ev(40, "Ntfs", 50, "2026-10-26T20:00:00", &[MFT])]));
    let set = |age_days: f64, rehash_started: Value| {
        let done = if rehash_started.is_null() { Value::Null } else { json!(rehash_started.as_f64().unwrap() + 600.0) };
        json!([{"name": "Docs", "tier": 1, "status": "OK", "haveSound": 2, "wanted": 2,
                "copies": [{"drive": {"letter": "R"}, "ageDays": age_days, "rehashStartedAt": rehash_started, "rehashedAt": done, "good": true}]}])
    };
    let listed = |fx: &Fx| json_of(fx, &["status", "--json"])["needsAttention"].as_array().unwrap().iter().any(|i| i["code"] == "failed-writes");
    // scanned 3 days ago: before the failed write
    fx.put("g.json", &set(3.0, Value::Null));
    assert!(listed(&fx), "a scan from before the failed write proves nothing");
    // a plain scan 2 hours ago reuses unchanged files' hashes without reading them: still listed
    fx.put("g.json", &set(0.08, Value::Null));
    assert!(listed(&fx), "a plain scan after the failed write does not clear it");
    // a full rehash that began before the failed write does not count either
    fx.put("g.json", &set(0.08, json!((NOW_EPOCH - 3 * 86_400) as f64)));
    assert!(listed(&fx), "a rehash that began before the failed write does not clear it");
    // a full rehash that began 2 hours ago, after it: cleared
    fx.put("g.json", &set(0.08, json!((NOW_EPOCH - 7_200) as f64)));
    assert!(!listed(&fx), "a full rehash after the failed write clears it");
}

#[test]
fn a_log_channel_that_cannot_be_read_is_named_and_the_verdict_cannot_be_ok() {
    let fx = Fx::new();
    let o = fx.cmd().env("JBOD_DROPS_BLIND", "Microsoft-Windows-Kernel-PnP/Device Management").args(["status", "--strict"]).output().unwrap();
    let (code, out) = (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).to_string());
    assert_eq!(code, 4, "{out}");
    assert!(out.contains("Microsoft-Windows-Kernel-PnP/Device Management could not be read here (access was refused (test))"), "{out}");
    assert!(out.contains("Verdict: UNKNOWN"), "{out}");
}

#[test]
fn a_log_that_cannot_be_read_now_is_said_and_the_ledger_is_not_touched() {
    let fx = Fx::new();
    fs::write(fx.path("drops-events.json"), "{not json").unwrap();
    let (code, out) = fx.run(&["status"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Windows log could not be read now") && out.contains("drops since the ledger's last update are not known"), "{out}");
    assert!(out.contains("Verdict: UNKNOWN"), "{out}");
    // a scheduled run reports whether it RAN: a ledger it could not bring up to date is an input it did not read (4)
    let (code, out) = fx.run(&["watch", "--scheduled"]);
    assert_eq!(code, 4, "a ledger that could not be brought up to date is not a quiet run: {out}");
    assert!(out.contains("the drop ledger was not updated"), "{out}");
    // by hand it is a failed command (1), never a clean one
    let (code, out) = fx.run(&["watch"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("the drop ledger was not updated"), "{out}");
}

#[test]
fn a_cleared_log_is_reported_once_and_read_from_where_its_new_life_was_read_through() {
    let fx = Fx::new();
    fx.no_ledger();
    let old: Vec<Value> = (100..=110).map(|r| ev(r, "disk", 153, &format!("2026-10-27T10:00:{:02}", r - 100), &[r"\Device\Harddisk3\DR3"])).collect();
    fx.put("drops-events.json", &Value::Array(old));
    let (_, out) = watch_at(&fx, "2026-10-27 10:01", &["drops"]);
    assert!(out.contains("Kept 11 new event(s)"), "{out}");
    // the log is cleared and starts over at record 1
    fx.put(
        "drops-events.json",
        &json!([
            ev(1, "disk", 153, "2026-10-27T11:00:00", &[r"\Device\Harddisk3\DR3"]),
            ev(2, "disk", 153, "2026-10-27T11:00:01", &[r"\Device\Harddisk3\DR3"])
        ]),
    );
    let (_, out) = watch_at(&fx, "2026-10-27 11:30", &["drops"]);
    assert!(out.contains("Kept 2 new event(s)"), "{out}");
    let resets = |fx: &Fx| {
        let s: Value = serde_json::from_str(&fs::read_to_string(fx.home().join("drops-state.json")).unwrap()).unwrap();
        s["gaps"].as_array().unwrap().iter().filter(|g| g["kind"] == "reset").count()
    };
    assert_eq!(resets(&fx), 1, "the clear is reported");
    // later runs read on from record 2 of the new log: no new reset, nothing read again
    for now in ["2026-10-27 11:45", "2026-10-27 12:00"] {
        let (_, out) = watch_at(&fx, now, &["drops"]);
        assert!(out.contains("Kept 0 new event(s)"), "{now}: {out}");
        assert_eq!(resets(&fx), 1, "{now}: a cleared log is reported once, not on every run");
    }
}

#[test]
fn unreadable_ledger_lines_make_the_history_partial_and_never_clean() {
    let fx = Fx::new();
    fx.put("drops-events.json", &a_burst_on_g());
    assert_eq!(watch_at(&fx, "2026-10-27 12:00", &["watch", "--scheduled"]).0, 0);
    assert_eq!(heartbeat(&fx)["lastOkAt"], "2026-10-27T12:00:00");
    // every line of the ledger damaged; the Windows log still holds the burst, so nothing is read again
    let p = fx.home().join("drops.jsonl");
    let lines = fs::read_to_string(&p).unwrap();
    assert_eq!(lines.lines().count(), 4);
    let garbled: String = lines.lines().map(|l| format!("{},\n", l.trim_end().trim_end_matches('}'))).collect();
    fs::write(&p, garbled).unwrap();
    let (code, out) = fx.run(&["drops", "--no-capture"]);
    assert_eq!(code, 4, "a history read in part is could not determine: {out}");
    assert!(out.contains("Drop history: partial. 4 line(s) of drops.jsonl could not be read"), "{out}");
    assert!(!out.contains("No storage incident in the last 14 days."), "{out}");
    let f = json_of(&fx, &["status", "--json"]);
    assert_eq!(f["canStateOk"], false, "{f}");
    assert!(f["unknowns"].as_array().unwrap().iter().any(|i| i["code"] == "drop-history-unavailable"), "{f}");
    let (code, out) = watch_at(&fx, "2026-10-27 13:00", &["watch", "--scheduled"]);
    assert_eq!(code, 4, "a scheduled run that read the history in part did not read everything: {out}");
    let h = heartbeat(&fx);
    assert_eq!(h["lastOkAt"], "2026-10-27T12:00:00", "the last full read stays where it was");
    assert_eq!(h["sources"]["drops"]["state"], "unreadable", "{h}");
}

#[test]
fn a_damaged_ledger_is_unavailable_kept_aside_and_never_written_over() {
    let fx = Fx::new();
    fx.put("drops-events.json", &a_burst_on_g());
    fs::write(fx.home().join("drops-state.json"), "{broken").unwrap();
    let f = json_of(&fx, &["status", "--json"]);
    assert_eq!(f["drops"]["state"], "unreadable", "{f}");
    let (code, out) = fx.run(&["watch", "--scheduled"]);
    assert_eq!(code, 4, "an unreadable ledger is an input that was not read: {out}");
    assert!(out.contains("the drop ledger could not be read, so nothing was added to it"), "{out}");
    assert_eq!(fs::read_to_string(fx.home().join("drops-state.json")).unwrap(), "{broken", "the damaged file is not replaced");
    assert!(fx.home().join("drops-state.json.damaged").exists(), "a copy is kept aside");
    assert_eq!(fs::read_to_string(fx.home().join("drops.jsonl")).unwrap(), "", "nothing was added");
}

#[test]
fn the_read_only_views_of_a_damaged_ledger_write_nothing() {
    let fx = Fx::new();
    fs::write(fx.home().join("drops-state.json"), "{broken").unwrap();
    for args in [&["status"][..], &["status", "--json"], &["explain", "G"], &["drops", "--no-capture"], &["doctor"]] {
        let (_, out) = fx.run(args);
        assert!(!fx.home().join("drops-state.json.damaged").exists(), "{args:?} kept a copy aside: {out}");
    }
    let (_, out) = fx.run(&["status"]);
    assert!(out.contains("`jbod drops --repair` sets it aside"), "the way out is said: {out}");
}

#[test]
fn drops_repair_sets_a_damaged_state_aside_starts_a_new_one_and_says_what_was_lost() {
    let fx = Fx::new();
    fx.no_ledger();
    fx.put("drops-events.json", &a_burst_on_g());
    assert_eq!(fx.run(&["drops"]).0, 1);
    fs::write(fx.home().join("drops-state.json"), "{broken").unwrap();
    assert_eq!(fx.run(&["watch", "--scheduled"]).0, 4, "stuck while the state is damaged");
    let (_, out) = fx.run(&["drops", "--repair"]);
    assert!(out.contains("drops-state.json could not be read: set aside as drops-state.damaged.json"), "{out}");
    assert_eq!(fs::read_to_string(fx.home().join("drops-state.damaged.json")).unwrap(), "{broken", "the damaged file is kept as it was");
    let f = json_of(&fx, &["drops", "--json", "--no-capture"]);
    assert_eq!(f["state"], "kept", "{f}");
    assert!(
        f["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["code"] == "drop-history-unavailable" && x["text"].as_str().unwrap().contains("set aside as drops-state.damaged.json")),
        "what the damaged state held (where each log was read through, the holes it recorded) is not claimed: {f}"
    );
    assert_eq!(f["incidents"].as_array().unwrap().len(), 1, "the ledger's events are all still there: {f}");
    assert_ne!(fx.run(&["watch", "--scheduled"]).0, 4, "no longer stuck on the damaged file");
}

#[test]
fn lines_of_the_ledger_that_cannot_be_read_are_counted() {
    let fx = Fx::new();
    fs::write(fx.home().join("drops.jsonl"), "not json\n{\"chan\":\"System\"}\n").unwrap();
    let (_, out) = fx.run(&["status"]);
    assert!(out.contains("2 line(s) of drops.jsonl could not be read and were skipped"), "{out}");
}

#[test]
fn doctor_says_whether_the_ledger_is_kept_and_how_old_it_is() {
    let fx = Fx::new();
    let (_, out) = fx.run(&["doctor"]);
    assert!(out.contains("ok      Drop ledger: last updated 1 h ago"), "{out}");
    fx.no_ledger();
    let (_, out) = fx.run(&["doctor"]);
    assert!(out.contains("warn    Drop ledger: no ledger yet"), "{out}");
    let state = json!({"v": 1, "firstCaptureEpoch": NOW_EPOCH - 86_400 * 3, "lastCaptureEpoch": NOW_EPOCH - 30 * 3600, "lastCaptureAt": "2026-10-26T06:00:00", "coveredFromAt": "2026-10-07T12:00:00"});
    fs::create_dir_all(fx.home()).unwrap();
    fs::write(fx.home().join("drops.jsonl"), "").unwrap();
    fs::write(fx.home().join("drops-state.json"), state.to_string()).unwrap();
    let (_, out) = fx.run(&["doctor"]);
    assert!(out.contains("warn    Drop ledger: last updated 30 h ago"), "{out}");
}

#[test]
fn doctor_says_when_this_is_a_debug_build() {
    let fx = Fx::new();
    let o = fx.cmd().env("JBOD_PROGRAM", r"C:\Dev\jbod-suite-rs\target\debug\jbod.exe").arg("doctor").output().unwrap();
    let out = String::from_utf8_lossy(&o.stdout).to_string();
    assert!(out.contains("Program build: this is a debug build"), "{out}");
}

#[test]
fn explain_lists_what_the_ledger_says_about_the_drive() {
    let fx = Fx::new();
    fx.put("drops-events.json", &a_burst_on_g());
    let (_, out) = fx.run(&["explain", "R"]);
    assert!(out.contains("Drop history for this drive:") && out.contains("one drive") && out.contains("by disk 3, confirmed"), "{out}");
    let v = json_of(&fx, &["explain", "R", "--json"]);
    assert_eq!(v["drops"]["incidents"][0]["scope"], "single-drive", "{v}");
    fx.no_ledger();
    let (_, out) = fx.run(&["explain", "R"]);
    assert!(out.contains("UNAVAILABLE"), "a drive's page must not say no drops when the ledger is missing: {out}");
}

#[test]
fn no_live_does_not_read_the_log_and_does_not_make_a_fresh_ledger_unavailable() {
    let fx = Fx::new();
    let (code, out) = fx.run(&["status", "--no-live", "--no-guard", "--strict"]);
    assert!(!out.contains("could not be read now"), "a skipped log is the caller's choice: {out}");
    assert!(!out.contains("drop-history-unavailable"), "{out}");
    assert_eq!(code, 4, "the skipped inputs themselves are still 'could not tell': {out}");
}

#[test]
fn the_window_carries_the_drop_history_and_leaves_the_ledger_alone() {
    let fx = Fx::new();
    fx.put("drops-events.json", &a_burst_on_g());
    let w = open_window(&fx);
    let st = window_picture(&w)["status"].clone();
    assert_eq!(st["drops"]["state"], "kept");
    assert_eq!(st["drops"]["incidents24h"], 1);
    assert!(fx.home_is_untouched(), "the window reads the log and writes nothing");
}

#[test]
fn a_drop_reaches_the_toast_channel_as_one_reminder_and_the_attention_file() {
    let fx = Fx::new();
    assert_eq!(fx.run(&["notify", "--register"]).0, 0);
    fx.put("drops-events.json", &a_burst_on_g());
    let (code, out) = fx.run(&["watch", "--scheduled"]);
    assert_eq!(code, 0, "{out}");
    let shown = toasts(&fx);
    assert_eq!(shown.len(), 1, "one toast per run: {shown:?}");
    assert_eq!(shown[0]["reminder"], true, "storage drops are tier 1: data at risk");
    let keys = shown[0]["keys"].to_string();
    assert!(keys.contains("|drop-recent|") || keys.contains("|drive-resets-repeated|"), "{keys}");
    let md = fs::read_to_string(fx.home().join("attention.md")).unwrap();
    assert!(md.contains("Storage drops in the last 24 h") && md.contains("jbod drops --no-capture"), "the attention file names the drop and the command: {md}");
}
