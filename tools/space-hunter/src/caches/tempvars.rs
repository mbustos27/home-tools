//! The user's TEMP and TMP variables (HKCU\Environment). The temp folder is always in use, so it
//! is moved by pointing these at a new folder instead of by a junction: programs started after the
//! change use the new folder, and the old one empties as nothing writes to it.
//!
//! Tests set CACHE_MOVER_ENV_FILE to a text file of `NAME=value` lines, used in place of the registry.

use std::process::Command;

pub const NAMES: [&str; 2] = ["TEMP", "TMP"];

fn fake() -> Option<std::path::PathBuf> {
    std::env::var_os("CACHE_MOVER_ENV_FILE").filter(|v| !v.is_empty()).map(Into::into)
}

/// The stored (unexpanded) value, e.g. `%USERPROFILE%\AppData\Local\Temp`. None if not set.
pub fn get(name: &str) -> Option<String> {
    if let Some(f) = fake() {
        let text = std::fs::read_to_string(f).ok()?;
        return text.lines().find_map(|l| {
            l.split_once('=')
                .filter(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.to_string())
        });
    }
    let out = Command::new("reg").args(["query", r"HKCU\Environment", "/v", name]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    parse_query(&String::from_utf8_lossy(&out.stdout), name)
}

fn parse_query(text: &str, name: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let t = l.trim_start();
        let rest = t.strip_prefix(name).or_else(|| {
            t.get(..name.len())
                .filter(|h| h.eq_ignore_ascii_case(name))
                .map(|_| &t[name.len()..])
        })?;
        let rest = rest.trim_start();
        let rest = rest.strip_prefix("REG_EXPAND_SZ").or_else(|| rest.strip_prefix("REG_SZ"))?;
        Some(rest.trim().to_string())
    })
}

/// Sets the value (as REG_EXPAND_SZ, as Windows stores it). Programs started after this see it.
pub fn set(name: &str, value: &str) -> Result<(), String> {
    if let Some(f) = fake() {
        let text = std::fs::read_to_string(&f).unwrap_or_default();
        let mut lines: Vec<String> = text
            .lines()
            .filter(|l| !l.split_once('=').is_some_and(|(k, _)| k.eq_ignore_ascii_case(name)))
            .map(str::to_string)
            .collect();
        lines.push(format!("{name}={value}"));
        return std::fs::write(&f, lines.join("\n") + "\n").map_err(|e| e.to_string());
    }
    let out = Command::new("reg")
        .args(["add", r"HKCU\Environment", "/v", name, "/t", "REG_EXPAND_SZ", "/d", value, "/f"])
        .output()
        .map_err(|e| format!("Could not run reg: {e}"))?;
    if !out.status.success() {
        return Err(format!("reg add {name} failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(())
}

/// After `set`: tells running programs. Skipped in tests.
pub fn announce() {
    if fake().is_none() {
        crate::caches::win::announce_environment();
    }
}

/// "TEMP=a|TMP=b" for the ledger, and back.
pub fn pack(pairs: &[(String, String)]) -> String {
    pairs.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("|")
}

pub fn unpack(s: &str) -> Vec<(String, String)> {
    s.split('|')
        .filter_map(|p| p.split_once('=').map(|(k, v)| (k.to_string(), v.to_string())))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_reg_query_output() {
        let t = "\r\nHKEY_CURRENT_USER\\Environment\r\n    TEMP    REG_EXPAND_SZ    %USERPROFILE%\\AppData\\Local\\Temp\r\n\r\n";
        assert_eq!(parse_query(t, "TEMP").as_deref(), Some(r"%USERPROFILE%\AppData\Local\Temp"));
        assert_eq!(parse_query(t, "TMP"), None);
        let p = vec![("TEMP".to_string(), r"D:\t".to_string()), ("TMP".to_string(), r"%X%\t".to_string())];
        assert_eq!(unpack(&pack(&p)), p);
    }
}
