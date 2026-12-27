//! Reading `smartctl -j -x` output into the few numbers a buyer cares about. Pure: text in, a report out. Nothing here talks to a drive.
//!
//! A field the drive did not report stays `None`, never 0: "no reallocated sectors" and "the drive did not say" are different answers, and the grade treats
//! a missing health field as a reason not to certify.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DriveKind {
    Hdd,
    SataSsd,
    Nvme,
    Unknown,
}

impl DriveKind {
    pub fn label(self) -> &'static str {
        match self {
            DriveKind::Hdd => "HDD",
            DriveKind::SataSsd => "SATA SSD",
            DriveKind::Nvme => "NVMe SSD",
            DriveKind::Unknown => "unknown type",
        }
    }
    pub fn is_ssd(self) -> bool {
        matches!(self, DriveKind::SataSsd | DriveKind::Nvme)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TestOutcome {
    Passed,
    Failed,
    /// Stopped by the host, a reset or a power cycle: says nothing about the drive.
    Aborted,
    Running,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelfTest {
    /// "Short", "Extended", "Conveyance"...
    pub kind: String,
    pub outcome: TestOutcome,
    /// smartctl's own words for the result.
    pub status: String,
    /// Power-on hours when the test ran.
    pub at_hours: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmartReport {
    pub model: String,
    pub serial: String,
    pub firmware: String,
    pub kind: DriveKind,
    pub capacity_bytes: Option<u64>,
    pub logical_block_size: u64,
    pub rotation_rpm: Option<u64>,
    /// smartctl's overall health check: true = PASSED.
    pub smart_passed: Option<bool>,
    pub power_on_hours: Option<u64>,
    pub reallocated: Option<u64>,
    pub pending: Option<u64>,
    pub uncorrectable: Option<u64>,
    /// Percent of rated life used (0 = new, 100 = rated life reached; NVMe may go past 100).
    pub wear_used_pct: Option<u64>,
    /// Data written over the drive's life, in decimal GB.
    pub written_gb: Option<u64>,
    pub temperature_c: Option<i64>,
    pub crc_errors: Option<u64>,
    pub media_errors: Option<u64>,
    pub critical_warning: Option<u64>,
    pub available_spare_pct: Option<u64>,
    pub available_spare_threshold_pct: Option<u64>,
    /// Newest first.
    pub self_tests: Vec<SelfTest>,
    /// Percent still to do when a self-test is running now.
    pub self_test_running_remaining_pct: Option<u64>,
    /// smartctl's error and warning messages.
    pub messages: Vec<String>,
    pub smartctl_exit: Option<u64>,
    /// smartctl's device type (`sat`, `nvme`, `ata`...), so later calls use the same one.
    pub device_type: String,
    /// ATA Security: does the drive offer it, and is it frozen (the BIOS or bridge locked it until a power cycle)?
    pub ata_security_supported: Option<bool>,
    pub ata_security_frozen: Option<bool>,
    /// NVMe: does the controller offer Format NVM?
    pub nvme_format_supported: Option<bool>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ParseError {
    NotJson(String),
    /// smartctl answered but could not identify the drive (no admin rights, a bridge it does not know, a drive that froze).
    NoIdentity(String),
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ParseError::NotJson(e) => write!(f, "smartctl output is not JSON: {e}"),
            ParseError::NoIdentity(why) => write!(f, "smartctl could not read the drive's model and serial: {why}"),
        }
    }
}

fn u(v: &Value, path: &[&str]) -> Option<u64> {
    let mut cur = v;
    for p in path {
        cur = cur.get(p)?;
    }
    cur.as_u64()
}

fn s(v: &Value, path: &[&str]) -> Option<String> {
    let mut cur = v;
    for p in path {
        cur = cur.get(p)?;
    }
    cur.as_str().map(|x| x.trim().to_string())
}

struct Attr {
    id: u64,
    name: String,
    normalized: Option<u64>,
    raw: Option<u64>,
}

fn attributes(v: &Value) -> Vec<Attr> {
    v.pointer("/ata_smart_attributes/table")
        .and_then(Value::as_array)
        .map(|t| {
            t.iter()
                .filter_map(|a| {
                    Some(Attr {
                        id: a.get("id")?.as_u64()?,
                        name: a.get("name").and_then(Value::as_str).unwrap_or("").to_string(),
                        normalized: a.get("value").and_then(Value::as_u64),
                        raw: a.pointer("/raw/value").and_then(Value::as_u64),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn device_stat(v: &Value, name: &str) -> Option<u64> {
    let pages = v.pointer("/ata_device_statistics/pages")?.as_array()?;
    pages
        .iter()
        .filter_map(|p| p.get("table").and_then(Value::as_array))
        .flatten()
        .find(|e| e.get("name").and_then(Value::as_str).is_some_and(|n| n.eq_ignore_ascii_case(name)))
        .and_then(|e| e.get("value").and_then(Value::as_u64))
}

/// ATA self-test status: the high nibble is the result (0 ok, 1 aborted by host, 2 interrupted by reset, 3 fatal, 4-8 failed parts, 15 running).
fn ata_outcome(status_value: Option<u64>, passed: Option<bool>) -> TestOutcome {
    match status_value.map(|v| (v >> 4) & 0xF) {
        Some(0) => TestOutcome::Passed,
        Some(1) | Some(2) => TestOutcome::Aborted,
        Some(3..=8) => TestOutcome::Failed,
        Some(15) => TestOutcome::Running,
        _ => match passed {
            Some(true) => TestOutcome::Passed,
            Some(false) => TestOutcome::Failed,
            None => TestOutcome::Unknown,
        },
    }
}

/// NVMe self-test result codes (NVMe base spec, Get Log Page 06h): 0 ok, 1-4 / 8 / 9 aborted, 5-7 failed.
fn nvme_outcome(code: Option<u64>) -> TestOutcome {
    match code {
        Some(0) => TestOutcome::Passed,
        Some(1..=4) | Some(8) | Some(9) => TestOutcome::Aborted,
        Some(5..=7) => TestOutcome::Failed,
        _ => TestOutcome::Unknown,
    }
}

fn self_tests(v: &Value) -> Vec<SelfTest> {
    let mut out = Vec::new();
    if let Some(t) =
        v.pointer("/ata_smart_self_test_log/extended/table").or_else(|| v.pointer("/ata_smart_self_test_log/standard/table")).and_then(Value::as_array)
    {
        for e in t {
            out.push(SelfTest {
                kind: s(e, &["type", "string"]).unwrap_or_else(|| "self-test".into()),
                outcome: ata_outcome(u(e, &["status", "value"]), e.pointer("/status/passed").and_then(Value::as_bool)),
                status: s(e, &["status", "string"]).unwrap_or_default(),
                at_hours: u(e, &["lifetime_hours"]),
            });
        }
    }
    if let Some(t) = v.pointer("/nvme_self_test_log/table").and_then(Value::as_array) {
        for e in t {
            out.push(SelfTest {
                kind: s(e, &["self_test_code", "string"]).unwrap_or_else(|| "self-test".into()),
                outcome: nvme_outcome(u(e, &["self_test_result", "value"])),
                status: s(e, &["self_test_result", "string"]).unwrap_or_default(),
                at_hours: u(e, &["power_on_hours"]),
            });
        }
    }
    out
}

fn running_remaining(v: &Value) -> Option<u64> {
    if let Some(st) = v.pointer("/ata_smart_data/self_test/status")
        && (u(st, &["value"]).unwrap_or(0) >> 4) == 15
    {
        return Some(u(st, &["remaining_percent"]).unwrap_or(100));
    }
    let op = v.pointer("/nvme_self_test_log/current_self_test_operation")?;
    if u(op, &["value"]).unwrap_or(0) != 0 {
        return Some(100u64.saturating_sub(u(op, &["completion_percent"]).unwrap_or(0)));
    }
    None
}

/// Wear from the ATA side: the device-statistics endurance figure when the drive has it, else the vendors' normalized "life left" attributes.
fn ata_wear(v: &Value, attrs: &[Attr]) -> Option<u64> {
    if let Some(p) = device_stat(v, "Percentage Used Endurance Indicator") {
        return Some(p);
    }
    // 177 Samsung Wear_Leveling_Count, 231 SSD_Life_Left, 233 Media_Wearout_Indicator (Intel), 202 Percent_Lifetime_Remain (Crucial/Micron): normalized value = life left.
    // the number alone is not enough: for drives smartctl does not know, 231 is Temperature_Celsius and 202 Data_Address_Mark_Errs
    attrs
        .iter()
        .filter(|a| matches!(a.id, 177 | 231 | 233 | 202))
        .filter(|a| {
            let n = a.name.to_ascii_lowercase();
            n.contains("wear") || n.contains("life") || n.contains("remain")
        })
        .filter_map(|a| a.normalized)
        .filter(|n| *n <= 100)
        .map(|left| 100 - left)
        .max()
}

fn ata_written_gb(v: &Value, attrs: &[Attr], block: u64) -> Option<u64> {
    if let Some(sectors) = device_stat(v, "Logical Sectors Written") {
        return Some(sectors.saturating_mul(block) / 1_000_000_000);
    }
    let a = attrs.iter().find(|a| a.id == 241)?;
    let raw = a.raw?;
    let name = a.name.to_ascii_lowercase();
    if name.contains("lba") {
        Some(raw.saturating_mul(block) / 1_000_000_000)
    } else if name.contains("gib") || name.contains("gb") {
        Some(raw.saturating_mul(1_073_741_824) / 1_000_000_000)
    } else if name.contains("32mib") {
        Some(raw.saturating_mul(32 * 1_048_576) / 1_000_000_000)
    } else {
        // the unit is not known: leave it out rather than print a wrong number on a certificate
        None
    }
}

pub fn parse(text: &str) -> Result<SmartReport, ParseError> {
    let v: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| ParseError::NotJson(e.to_string()))?;
    let messages: Vec<String> =
        v.pointer("/smartctl/messages").and_then(Value::as_array).map(|m| m.iter().filter_map(|x| s(x, &["string"])).collect()).unwrap_or_default();
    let model = s(&v, &["model_name"]).unwrap_or_default();
    let serial = s(&v, &["serial_number"]).unwrap_or_default();
    if serial.is_empty() || model.is_empty() {
        let why = if messages.is_empty() { "no model or serial in the output".to_string() } else { messages.join("; ") };
        return Err(ParseError::NoIdentity(why));
    }
    let protocol = s(&v, &["device", "protocol"]).unwrap_or_default();
    let rotation = u(&v, &["rotation_rate"]);
    let nvme = protocol.eq_ignore_ascii_case("nvme") || v.get("nvme_smart_health_information_log").is_some();
    let kind = if nvme {
        DriveKind::Nvme
    } else {
        match rotation {
            Some(0) => DriveKind::SataSsd,
            Some(_) => DriveKind::Hdd,
            None => DriveKind::Unknown,
        }
    };
    let block = u(&v, &["logical_block_size"]).filter(|b| *b > 0).unwrap_or(512);
    let attrs = attributes(&v);
    let raw = |id: u64| attrs.iter().find(|a| a.id == id).and_then(|a| a.raw);
    let n = |k: &str| v.pointer(&format!("/nvme_smart_health_information_log/{k}")).and_then(Value::as_u64);

    let (reallocated, pending, uncorrectable, wear, written, crc) = if nvme {
        (None, None, None, n("percentage_used"), n("data_units_written").map(|d| d.saturating_mul(512_000) / 1_000_000_000), None)
    } else {
        // 198 counts sectors that could not be read; 187 counts reads the drive could not correct. Either one above zero is data loss, so keep the larger.
        let unc = match (raw(198), raw(187)) {
            (None, None) => None,
            (a, b) => Some(a.unwrap_or(0).max(b.unwrap_or(0))),
        };
        // the low 32 bits only: some drives pack other counters into the high bytes of these raw values
        let low = |x: Option<u64>| x.map(|r| r & 0xFFFF_FFFF);
        let wear = if kind == DriveKind::SataSsd { ata_wear(&v, &attrs) } else { None };
        (low(raw(5)), low(raw(197)), low(unc), wear, ata_written_gb(&v, &attrs, block), low(raw(199)))
    };

    Ok(SmartReport {
        model,
        serial,
        firmware: s(&v, &["firmware_version"]).unwrap_or_default(),
        kind,
        capacity_bytes: u(&v, &["user_capacity", "bytes"]).or_else(|| u(&v, &["nvme_total_capacity"])),
        logical_block_size: block,
        rotation_rpm: rotation.filter(|r| *r > 0),
        smart_passed: v.pointer("/smart_status/passed").and_then(Value::as_bool),
        power_on_hours: u(&v, &["power_on_time", "hours"]).or_else(|| n("power_on_hours")).or_else(|| raw(9).map(|r| r & 0xFFFF_FFFF)),
        reallocated,
        pending,
        uncorrectable,
        wear_used_pct: wear,
        written_gb: written,
        temperature_c: v.pointer("/temperature/current").and_then(Value::as_i64).or_else(|| n("temperature").map(|t| t as i64)),
        crc_errors: crc,
        media_errors: n("media_errors"),
        critical_warning: n("critical_warning"),
        available_spare_pct: n("available_spare"),
        available_spare_threshold_pct: n("available_spare_threshold"),
        self_tests: self_tests(&v),
        self_test_running_remaining_pct: running_remaining(&v),
        messages,
        smartctl_exit: u(&v, &["smartctl", "exit_status"]),
        device_type: s(&v, &["device", "type"]).unwrap_or_default(),
        ata_security_supported: v.get("ata_security").map(|sec| sec.get("state").and_then(Value::as_u64).is_some_and(|st| st & 1 == 1)),
        ata_security_frozen: v.pointer("/ata_security/frozen").and_then(Value::as_bool),
        nvme_format_supported: v.pointer("/nvme_optional_admin_commands/format_nvm").and_then(Value::as_bool),
    })
}

impl SmartReport {
    /// The newest self-test that finished (passed or failed); aborted and running ones say nothing about the drive.
    pub fn last_finished_test(&self) -> Option<&SelfTest> {
        self.self_tests.iter().find(|t| matches!(t.outcome, TestOutcome::Passed | TestOutcome::Failed))
    }
    /// The newest finished Extended (long) test, if any.
    pub fn last_extended_test(&self) -> Option<&SelfTest> {
        self.self_tests
            .iter()
            .filter(|t| matches!(t.outcome, TestOutcome::Passed | TestOutcome::Failed))
            .find(|t| t.kind.to_ascii_lowercase().contains("extended"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    #[test]
    fn a_healthy_sata_ssd_reads_every_field() {
        let r = parse(&fixture("sata-ssd-healthy.json")).unwrap();
        assert_eq!((r.model.as_str(), r.serial.as_str(), r.kind), ("Samsung SSD 860 EVO 500GB", "S3Z1NB0TEST001A", DriveKind::SataSsd));
        assert_eq!((r.capacity_bytes, r.power_on_hours, r.smart_passed), (Some(500_107_862_016), Some(12034), Some(true)));
        assert_eq!(
            (r.reallocated, r.pending, r.uncorrectable, r.crc_errors),
            (Some(0), None, Some(0), Some(0)),
            "no 197 attribute means pending is unknown, not 0"
        );
        assert_eq!(r.wear_used_pct, Some(4), "Samsung 177 normalized 96 = 4% used");
        assert_eq!(r.written_gb, Some(20_000), "39,062,500,000 LBAs x 512 bytes = 20,000 GB");
        assert_eq!(r.temperature_c, Some(31));
        assert_eq!(r.self_tests.len(), 2);
        assert_eq!(r.last_extended_test().map(|t| (t.outcome, t.at_hours)), Some((TestOutcome::Passed, Some(12030))));
        assert_eq!(r.self_test_running_remaining_pct, None);
        assert_eq!(r.device_type, "sat");
    }

    #[test]
    fn an_hdd_with_pending_sectors_and_a_failed_long_test() {
        let r = parse(&fixture("hdd-pending.json")).unwrap();
        assert_eq!((r.kind, r.rotation_rpm), (DriveKind::Hdd, Some(7200)));
        assert_eq!((r.reallocated, r.pending, r.uncorrectable), (Some(8), Some(16), Some(16)));
        assert_eq!(r.last_finished_test().map(|t| t.outcome), Some(TestOutcome::Failed), "status 119 = 0x77: high nibble 7 = read failure");
        assert_eq!(r.wear_used_pct, None);
        assert_eq!(r.smartctl_exit, Some(192));
    }

    #[test]
    fn a_running_self_test_and_device_statistics_are_read() {
        let r = parse(&fixture("hdd-old-clean.json")).unwrap();
        assert_eq!(r.self_test_running_remaining_pct, Some(90));
        assert_eq!(r.written_gb, Some(1024), "2,000,000,000 sectors x 512 = 1,024 GB");
        assert_eq!(r.crc_errors, Some(3));
        assert!(r.self_tests.is_empty());
    }

    #[test]
    fn a_healthy_nvme_reads_the_health_log() {
        let r = parse(&fixture("nvme-healthy.json")).unwrap();
        assert_eq!(r.kind, DriveKind::Nvme);
        assert_eq!(
            (r.wear_used_pct, r.written_gb, r.media_errors, r.critical_warning),
            (Some(2), Some(15_360), Some(0), Some(0)),
            "30,000,000 units x 512,000 bytes"
        );
        assert_eq!((r.reallocated, r.pending), (None, None), "NVMe has no sector counters");
        assert_eq!((r.available_spare_pct, r.available_spare_threshold_pct), (Some(100), Some(10)));
        assert_eq!(r.last_extended_test().map(|t| t.outcome), Some(TestOutcome::Passed));
    }

    #[test]
    fn a_worn_nvme_shows_its_wear_errors_and_running_test() {
        let r = parse(&fixture("nvme-worn.json")).unwrap();
        assert_eq!((r.smart_passed, r.wear_used_pct, r.media_errors, r.critical_warning), (Some(false), Some(93), Some(3), Some(4)));
        assert_eq!(r.self_test_running_remaining_pct, Some(60));
        assert_eq!(r.last_finished_test().map(|t| t.outcome), Some(TestOutcome::Failed));
    }

    #[test]
    fn an_open_failure_is_a_typed_error_with_smartctls_words() {
        match parse(&fixture("open-failed.json")) {
            Err(ParseError::NoIdentity(why)) => assert!(why.contains("Unable to detect device type"), "{why}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn junk_is_not_json() {
        assert!(matches!(parse("smartctl: command not found"), Err(ParseError::NotJson(_))));
    }

    #[test]
    fn a_bom_is_accepted() {
        assert!(parse(&format!("\u{feff}{}", fixture("nvme-healthy.json"))).is_ok());
    }

    #[test]
    fn ata_status_nibbles_map_to_outcomes() {
        assert_eq!(ata_outcome(Some(0x00), None), TestOutcome::Passed);
        assert_eq!(ata_outcome(Some(0x10), None), TestOutcome::Aborted);
        assert_eq!(ata_outcome(Some(0x21), None), TestOutcome::Aborted);
        assert_eq!(ata_outcome(Some(0x73), None), TestOutcome::Failed);
        assert_eq!(ata_outcome(Some(0xF9), None), TestOutcome::Running);
        assert_eq!(ata_outcome(None, Some(false)), TestOutcome::Failed);
        assert_eq!(nvme_outcome(Some(9)), TestOutcome::Aborted);
        assert_eq!(nvme_outcome(Some(6)), TestOutcome::Failed);
    }

    #[test]
    fn a_written_counter_with_an_unknown_unit_is_left_out() {
        let text = r#"{"model_name":"X","serial_number":"Y","rotation_rate":0,"ata_smart_attributes":{"table":[{"id":241,"name":"Unknown_Attribute","value":100,"raw":{"value":5}}]}}"#;
        assert_eq!(parse(text).unwrap().written_gb, None);
        let gib = r#"{"model_name":"X","serial_number":"Y","rotation_rate":0,"ata_smart_attributes":{"table":[{"id":241,"name":"Lifetime_Writes_GiB","value":100,"raw":{"value":1000}}]}}"#;
        assert_eq!(parse(gib).unwrap().written_gb, Some(1073));
    }

    #[test]
    fn wear_comes_only_from_ssd_life_attributes_named_as_such() {
        let hdd = r#"{"model_name":"X","serial_number":"Y","rotation_rate":7200,"ata_smart_attributes":{"table":[{"id":231,"name":"Temperature_Celsius","value":35,"raw":{"value":35}}]}}"#;
        assert_eq!(parse(hdd).unwrap().wear_used_pct, None, "an HDD has no wear figure");
        let unknown = r#"{"model_name":"X","serial_number":"Y","rotation_rate":0,"ata_smart_attributes":{"table":[{"id":231,"name":"Temperature_Celsius","value":35,"raw":{"value":35}},{"id":202,"name":"Data_Address_Mark_Errs","value":90,"raw":{"value":0}}]}}"#;
        assert_eq!(parse(unknown).unwrap().wear_used_pct, None, "231 named as a temperature is not life left");
        let life = r#"{"model_name":"X","serial_number":"Y","rotation_rate":0,"ata_smart_attributes":{"table":[{"id":231,"name":"SSD_Life_Left","value":88,"raw":{"value":0}}]}}"#;
        assert_eq!(parse(life).unwrap().wear_used_pct, Some(12));
    }

    #[test]
    fn packed_high_bytes_in_a_raw_counter_are_ignored() {
        let text = r#"{"model_name":"X","serial_number":"Y","rotation_rate":7200,"ata_smart_attributes":{"table":[{"id":5,"name":"Reallocated_Sector_Ct","value":100,"raw":{"value":4294967298}}]}}"#;
        assert_eq!(parse(text).unwrap().reallocated, Some(2));
    }
}
