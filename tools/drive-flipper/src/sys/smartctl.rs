//! Calling smartctl (smartmontools 7.x). Read-only commands only, except `start_long_test`, which asks the drive to test itself (it reads, it does not write
//! user data) and is behind `--apply` in the program. Every call has a timeout: a failing drive can hang the dock.
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use serde_json::Value;

use super::proc::{Captured, run_capture};

pub const ENV: &str = "DRIVE_FLIPPER_SMARTCTL";

/// Where smartctl is: `DRIVE_FLIPPER_SMARTCTL`, then PATH, then the smartmontools install folder.
pub fn find() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os(ENV).filter(|p| !p.is_empty()) {
        let p = PathBuf::from(p);
        return p.is_file().then_some(p);
    }
    let on_path = std::env::var_os("PATH").into_iter().flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>());
    on_path
        .chain([PathBuf::from(r"C:\Program Files\smartmontools\bin")])
        .map(|d| d.join("smartctl.exe"))
        .find(|p| p.is_file())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanEntry {
    /// `/dev/sdc`
    pub name: String,
    /// `sat`, `nvme`, `ata`...
    pub dtype: String,
    pub disk_number: Option<u32>,
    pub open_error: Option<String>,
}

/// `/dev/sda` -> 0, `/dev/sdz` -> 25, `/dev/sdaa` -> 26 (smartctl's Windows names follow PhysicalDriveN), `/dev/pd7` -> 7.
pub fn disk_number(name: &str) -> Option<u32> {
    if let Some(n) = name.strip_prefix("/dev/pd") {
        return n.parse().ok();
    }
    let letters = name.strip_prefix("/dev/sd")?;
    if letters.is_empty() || letters.len() > 2 || !letters.bytes().all(|b| b.is_ascii_lowercase()) {
        return None;
    }
    let v: Vec<u32> = letters.bytes().map(|b| u32::from(b - b'a')).collect();
    Some(if v.len() == 1 { v[0] } else { (v[0] + 1) * 26 + v[1] })
}

pub fn parse_scan(text: &str) -> Result<Vec<ScanEntry>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("smartctl --scan-open did not give JSON: {e}"))?;
    let devices = v.get("devices").and_then(Value::as_array).ok_or("smartctl --scan-open listed no devices")?;
    Ok(devices
        .iter()
        .filter_map(|d| {
            let name = d.get("name")?.as_str()?.to_string();
            Some(ScanEntry {
                disk_number: disk_number(&name),
                dtype: d.get("type").and_then(Value::as_str).unwrap_or("auto").to_string(),
                open_error: d.get("open_error").and_then(Value::as_str).map(str::to_string),
                name,
            })
        })
        .collect())
}

fn call(exe: &PathBuf, args: &[&str], timeout: Duration) -> Result<Captured, String> {
    let mut c = Command::new(exe);
    c.args(args);
    let r = run_capture(c, timeout)?;
    if r.timed_out {
        return Err(format!("smartctl did not answer within {} s (the drive or dock may be hung)", timeout.as_secs()));
    }
    Ok(r)
}

pub fn scan(exe: &PathBuf) -> Result<Vec<ScanEntry>, String> {
    parse_scan(&call(exe, &["-j", "--scan-open"], Duration::from_secs(60))?.stdout)
}

/// The full read-only report for one device, as smartctl's JSON text.
pub fn read(exe: &PathBuf, name: &str, dtype: &str) -> Result<String, String> {
    let mut args = vec!["-j", "-x"];
    if !dtype.is_empty() && dtype != "auto" {
        args.extend(["-d", dtype]);
    }
    args.push(name);
    Ok(call(exe, &args, Duration::from_secs(90))?.stdout)
}

/// Ask the drive to run its extended (long) self-test. It runs inside the drive; read the result later with `read`.
pub fn start_long_test(exe: &PathBuf, name: &str, dtype: &str) -> Result<String, String> {
    let mut args = vec!["-t", "long"];
    if !dtype.is_empty() && dtype != "auto" {
        args.extend(["-d", dtype]);
    }
    args.push(name);
    let r = call(exe, &args, Duration::from_secs(60))?;
    let said = format!("{}{}", r.stdout, r.stderr);
    // smartctl's exit bits 0-2 are command, open and SMART-command failures
    if r.code.is_some_and(|c| c & 0b111 != 0) {
        return Err(said.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("smartctl failed").trim().to_string());
    }
    Ok(said)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_names_map_to_physical_drive_numbers() {
        assert_eq!(disk_number("/dev/sda"), Some(0));
        assert_eq!(disk_number("/dev/sdf"), Some(5));
        assert_eq!(disk_number("/dev/sdz"), Some(25));
        assert_eq!(disk_number("/dev/sdaa"), Some(26));
        assert_eq!(disk_number("/dev/pd12"), Some(12));
        assert_eq!(disk_number("/dev/csmi0,1"), None);
        assert_eq!(disk_number("/dev/sd"), None);
        assert_eq!(disk_number("/dev/sdA"), None);
    }

    #[test]
    fn the_scan_keeps_open_errors() {
        let text = r#"{"devices":[{"name":"/dev/sda","type":"ata","protocol":"ATA"},{"name":"/dev/sdc","info_name":"/dev/sdc [SAT]","type":"sat","protocol":"ATA","open_error":"\\\\.\\PhysicalDrive2: Open failed, Error=5"}]}"#;
        let s = parse_scan(text).unwrap();
        assert_eq!(s.len(), 2);
        assert_eq!((s[1].disk_number, s[1].dtype.as_str()), (Some(2), "sat"));
        assert!(s[1].open_error.as_deref().unwrap().contains("Error=5"));
        assert!(parse_scan("nope").is_err());
        assert!(parse_scan("{}").is_err());
    }
}
