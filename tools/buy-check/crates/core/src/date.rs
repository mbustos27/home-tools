//! Calendar dates as plain `YYYY-MM-DD` strings, without a date crate.

use std::time::{SystemTime, UNIX_EPOCH};

/// Today's date as `YYYY-MM-DD`: local time on Windows, UTC elsewhere (the offset
/// isn't available there without a date crate).
pub fn today() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (y, m, d) = civil_from_days((secs + local_offset_secs()).div_euclid(86_400));
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(windows)]
fn local_offset_secs() -> i64 {
    #[repr(C)]
    struct SystemTime16 {
        _w: [u16; 8],
    }
    #[repr(C)]
    struct TimeZoneInformation {
        bias: i32,
        _standard_name: [u16; 32],
        _standard_date: SystemTime16,
        standard_bias: i32,
        _daylight_name: [u16; 32],
        _daylight_date: SystemTime16,
        daylight_bias: i32,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetTimeZoneInformation(tz: *mut TimeZoneInformation) -> u32;
    }
    let mut tz = TimeZoneInformation {
        bias: 0,
        _standard_name: [0; 32],
        _standard_date: SystemTime16 { _w: [0; 8] },
        standard_bias: 0,
        _daylight_name: [0; 32],
        _daylight_date: SystemTime16 { _w: [0; 8] },
        daylight_bias: 0,
    };
    // SAFETY: the struct matches TIME_ZONE_INFORMATION's layout and outlives the call.
    let mode = unsafe { GetTimeZoneInformation(&mut tz) };
    let extra = match mode {
        1 => tz.standard_bias,
        2 => tz.daylight_bias,
        u32::MAX => return 0, // the call failed
        _ => 0,
    };
    // Bias is the minutes to add to local time to get UTC.
    -i64::from(tz.bias + extra) * 60
}

#[cfg(not(windows))]
fn local_offset_secs() -> i64 {
    0
}

/// Checks the shape and the day-of-month range (Feb 29 only in leap years).
pub fn is_valid(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    if parts.len() != 3 || parts[0].len() != 4 || parts[1].len() != 2 || parts[2].len() != 2 {
        return false;
    }
    if !parts.iter().all(|p| p.bytes().all(|b| b.is_ascii_digit())) {
        return false;
    }
    let y: i64 = parts[0].parse().unwrap_or(0);
    let m: u32 = parts[1].parse().unwrap_or(0);
    let d: u32 = parts[2].parse().unwrap_or(0);
    (1..=12).contains(&m) && d >= 1 && d <= days_in_month(y, m)
}

fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        _ => 28,
    }
}

/// Howard Hinnant's days-to-civil algorithm.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    (y, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_days() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(11_016), (2000, 2, 29));
        assert_eq!(civil_from_days(11_017), (2000, 3, 1));
        assert_eq!(civil_from_days(20_750), (2026, 10, 24));
    }

    #[test]
    fn validation() {
        assert!(is_valid("2026-10-24"));
        assert!(is_valid("2028-02-29"));
        assert!(!is_valid("2026-02-29"));
        assert!(!is_valid("2026-13-01"));
        assert!(!is_valid("2026-1-01"));
        assert!(!is_valid("tomorrow"));
        assert!(is_valid(&today()));
    }
}
