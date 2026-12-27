//! Windows' facts about the disks (system/boot flags, letters, volume paths) and BitLocker, read through PowerShell. The scripts only read. Parsing is pure and
//! lenient about PowerShell 5.1's JSON shapes (a one-item list may come out as a bare value), but strict about missing facts: a disk without a number is dropped
//! and a query that failed is an error, never an empty list.
use std::time::Duration;

use serde_json::Value;

use super::proc::powershell;
use crate::safety::{BitLockerVolume, DiskFacts};

pub const DISKS_SCRIPT: &str = r#"$ErrorActionPreference='Stop'
$parts = @(Get-Partition)
$out = foreach ($d in @(Get-Disk)) {
  $p = @($parts | Where-Object { $_.DiskNumber -eq $d.Number })
  [pscustomobject]@{
    Number = [int]$d.Number; IsSystem = [bool]$d.IsSystem; IsBoot = [bool]$d.IsBoot; Size = [uint64]$d.Size
    IsOffline = [bool]$d.IsOffline; IsReadOnly = [bool]$d.IsReadOnly
    FriendlyName = [string]$d.FriendlyName; BusType = [string]$d.BusType
    Letters = [string[]]@($p | Where-Object { $_.DriveLetter -and [int][char]$_.DriveLetter -ne 0 } | ForEach-Object { [string]$_.DriveLetter })
    AccessPaths = [string[]]@($p | ForEach-Object { $_.AccessPaths } | Where-Object { $_ })
  }
}
ConvertTo-Json -InputObject @($out) -Depth 4 -Compress"#;

pub const BITLOCKER_SCRIPT: &str = r#"$ErrorActionPreference='Stop'
$v = @(Get-BitLockerVolume | ForEach-Object { [pscustomobject]@{ MountPoint = [string]$_.MountPoint; VolumeStatus = [string]$_.VolumeStatus } })
ConvertTo-Json -InputObject $v -Compress"#;

fn strings(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::String(s)) => vec![s.clone()],
        Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
        Some(Value::Object(o)) => strings(o.get("value")),
        _ => vec![],
    }
}

fn items(text: &str) -> Result<Vec<Value>, String> {
    let t = text.trim().trim_start_matches('\u{feff}');
    if t.is_empty() {
        return Err("PowerShell printed nothing".into());
    }
    match serde_json::from_str::<Value>(t).map_err(|e| format!("PowerShell output is not JSON: {e}"))? {
        Value::Array(a) => Ok(a),
        Value::Object(o) if o.contains_key("value") => Ok(o.get("value").and_then(Value::as_array).cloned().unwrap_or_default()),
        v @ Value::Object(_) => Ok(vec![v]),
        _ => Err("PowerShell output is not a list".into()),
    }
}

pub fn parse_disks(text: &str) -> Result<Vec<DiskFacts>, String> {
    let list = items(text)?;
    let disks: Vec<DiskFacts> = list
        .iter()
        .filter_map(|d| {
            Some(DiskFacts {
                number: u32::try_from(d.get("Number")?.as_u64()?).ok()?,
                is_system: d.get("IsSystem").and_then(Value::as_bool).unwrap_or(true),
                is_boot: d.get("IsBoot").and_then(Value::as_bool).unwrap_or(true),
                is_offline: d.get("IsOffline").and_then(Value::as_bool).unwrap_or(true),
                is_read_only: d.get("IsReadOnly").and_then(Value::as_bool).unwrap_or(true),
                letters: strings(d.get("Letters"))
                    .iter()
                    .filter_map(|l| l.trim().chars().next())
                    .filter(char::is_ascii_alphabetic)
                    .map(|c| c.to_ascii_uppercase())
                    .collect(),
                access_paths: strings(d.get("AccessPaths")),
                size_bytes: d.get("Size").and_then(Value::as_u64).unwrap_or(0),
            })
        })
        .collect();
    if disks.is_empty() {
        return Err("Windows listed no disks".into());
    }
    Ok(disks)
}

pub fn parse_bitlocker(text: &str) -> Result<Vec<BitLockerVolume>, String> {
    // an empty list is a real answer (no volumes BitLocker knows of), so `[]` is fine here; nothing printed at all is not
    let list = items(text)?;
    Ok(list
        .iter()
        .map(|v| BitLockerVolume {
            mount_point: v.get("MountPoint").and_then(Value::as_str).unwrap_or("").to_string(),
            // a missing status counts as BitLocker (fail closed)
            volume_status: v.get("VolumeStatus").and_then(Value::as_str).unwrap_or("Unknown").to_string(),
        })
        .collect())
}

fn run(script: &str, what: &str) -> Result<String, String> {
    let r = powershell(script, Duration::from_secs(60))?;
    if r.timed_out {
        return Err(format!("{what}: PowerShell did not answer within 60 s"));
    }
    if r.code != Some(0) {
        let said = r.stderr.lines().find(|l| !l.trim().is_empty()).unwrap_or("failed").trim().to_string();
        return Err(format!("{what}: {said}"));
    }
    Ok(r.stdout)
}

pub fn query_disks() -> Result<Vec<DiskFacts>, String> {
    parse_disks(&run(DISKS_SCRIPT, "Get-Disk")?)
}

/// Needs an admin terminal; without one this is an error and the wipe refuses.
pub fn query_bitlocker() -> Result<Vec<BitLockerVolume>, String> {
    parse_bitlocker(&run(BITLOCKER_SCRIPT, "Get-BitLockerVolume")?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disks_parse_with_powershell_51_shapes() {
        let text = r#"[{"Number":0,"IsSystem":true,"IsBoot":true,"IsOffline":false,"IsReadOnly":false,"Size":500107862016,"Letters":["C"],"AccessPaths":["C:\\","\\\\?\\Volume{a}\\"]},
                       {"Number":3,"IsSystem":false,"IsBoot":false,"IsOffline":false,"IsReadOnly":false,"Size":1000204886016,"Letters":"E","AccessPaths":{"value":["E:\\"],"Count":1}},
                       {"Number":4,"IsSystem":false,"IsBoot":false,"IsOffline":false,"IsReadOnly":false,"Size":1,"Letters":null,"AccessPaths":null},
                       {"IsSystem":false}]"#;
        let d = parse_disks(text).unwrap();
        assert_eq!(d.len(), 3, "a disk without a number is dropped");
        assert_eq!((d[0].is_system, d[0].letters.clone(), d[0].access_paths.len()), (true, vec!['C'], 2));
        assert_eq!((d[1].letters.clone(), d[1].access_paths.clone()), (vec!['E'], vec!["E:\\".to_string()]));
        assert!(d[2].letters.is_empty() && d[2].access_paths.is_empty());
    }

    #[test]
    fn a_disk_with_unknown_flags_is_treated_as_system() {
        let d = parse_disks(r#"{"Number":7}"#).unwrap();
        assert!(d[0].is_system && d[0].is_boot && d[0].is_offline && d[0].is_read_only, "missing flags fail closed");
    }

    #[test]
    fn nothing_printed_is_an_error_not_no_disks() {
        assert!(parse_disks("").is_err());
        assert!(parse_disks("[]").is_err());
        assert!(parse_bitlocker("").is_err());
        assert_eq!(parse_bitlocker("[]").unwrap(), vec![]);
    }

    #[test]
    fn bitlocker_volumes_parse_and_a_missing_status_fails_closed() {
        let v = parse_bitlocker(r#"[{"MountPoint":"C:","VolumeStatus":"FullyDecrypted"},{"MountPoint":"\\\\?\\Volume{b}\\"}]"#).unwrap();
        assert_eq!(v[0].volume_status, "FullyDecrypted");
        assert_eq!(v[1].volume_status, "Unknown");
        assert_eq!(parse_bitlocker(r#"{"MountPoint":"D:","VolumeStatus":"FullyEncrypted"}"#).unwrap().len(), 1);
    }
}
