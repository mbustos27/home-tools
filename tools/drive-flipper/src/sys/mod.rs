//! Everything that touches Windows or a disk. Kept thin: each function gathers facts or moves bytes, and the decisions are made by the pure modules.
pub mod disks;
pub mod proc;
#[cfg(windows)]
pub mod rawdisk;
pub mod smartctl;

/// Windows error codes that mean the drive is gone (unplugged, the dock reset), as opposed to one bad spot: the pass stops instead of retrying.
pub fn drive_gone(code: Option<i32>) -> bool {
    // 2 file not found, 15 drive not found, 21 not ready, 55 network/device gone, 433 no such device, 1167 device not connected, 483 device hardware error (bridge reset)
    // 31 device not functioning (common on a USB pull). These are hints only: the runner asks for sector 0 before believing the drive is gone.
    matches!(code, Some(2 | 15 | 21 | 31 | 55 | 433 | 483 | 1167))
}

/// The drive letters holding this program and its records (rule 5: never wipe them).
pub fn tool_letters(paths: &[std::path::PathBuf]) -> Vec<char> {
    let mut out: Vec<char> = paths
        .iter()
        .filter_map(|p| {
            let s = p.to_string_lossy();
            let s = s.trim_start_matches(r"\\?\");
            let mut c = s.chars();
            match (c.next(), c.next()) {
                (Some(l), Some(':')) if l.is_ascii_alphabetic() => Some(l.to_ascii_uppercase()),
                _ => None,
            }
        })
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn gone_is_told_apart_from_a_bad_spot() {
        assert!(drive_gone(Some(1167)) && drive_gone(Some(21)));
        assert!(!drive_gone(Some(23)), "CRC error = a bad spot");
        assert!(!drive_gone(Some(1117)), "I/O device error = a bad spot");
        assert!(!drive_gone(None));
    }

    #[test]
    fn letters_come_from_plain_and_verbatim_paths() {
        let p = [PathBuf::from(r"C:\Users\x\drive-flipper.exe"), PathBuf::from(r"\\?\d:\state"), PathBuf::from(r"\\server\share")];
        assert_eq!(tool_letters(&p), vec!['C', 'D']);
    }
}
