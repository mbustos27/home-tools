//! Number, date and quoting helpers shared by the text report and the window.

/// GB the way Explorer counts them (1 GB = 1024^3 bytes), one decimal.
pub fn gb(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / 1_073_741_824.0)
}

/// GB with two decimals, for small items in a list.
pub fn gb2(bytes: u64) -> String {
    format!("{:.2}", bytes as f64 / 1_073_741_824.0)
}

/// Thousands separators: 1234567 -> "1,234,567".
pub fn count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A Unix time as a UTC calendar date, "2026-12-16". 0 means no file had a date.
pub fn date(secs: u64) -> String {
    if secs == 0 {
        return "-".into();
    }
    // Howard Hinnant's civil_from_days.
    let z = (secs / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// A path as a PowerShell single-quoted literal.
pub fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Text made safe to place inside HTML.
pub fn html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// "7:42 PM" from a 24-hour clock.
pub fn clock12(hour: u16, minute: u16) -> String {
    let h = match hour % 12 {
        0 => 12,
        h => h,
    };
    format!("{h}:{minute:02} {}", if hour < 12 { "AM" } else { "PM" })
}

/// The local date and time now, "2026-12-16 7:42 PM".
pub fn local_stamp() -> String {
    local_stamp_at(now())
}

/// A Unix time as local date and time, "2026-12-16 7:42 PM" (the UTC date if Windows can't convert it).
#[cfg(windows)]
pub fn local_stamp_at(secs: u64) -> String {
    #[repr(C)]
    #[derive(Default)]
    struct SystemTime {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        ms: u16,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn FileTimeToSystemTime(ft: *const u64, st: *mut SystemTime) -> i32;
        fn SystemTimeToTzSpecificLocalTime(tz: *const u8, utc: *const SystemTime, local: *mut SystemTime) -> i32;
    }
    // FILETIME: 100 ns steps since 1601-01-01 UTC.
    let ft: u64 = (secs + 11_644_473_600) * 10_000_000;
    let (mut utc, mut t) = (SystemTime::default(), SystemTime::default());
    // SAFETY: both structs are SYSTEMTIME-shaped; a null zone means the current time zone.
    let ok = unsafe { FileTimeToSystemTime(&ft, &mut utc) != 0 && SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut t) != 0 };
    if !ok {
        return date(secs);
    }
    format!("{:04}-{:02}-{:02} {}", t.year, t.month, t.day, clock12(t.hour, t.minute))
}

#[cfg(not(windows))]
pub fn local_stamp_at(secs: u64) -> String {
    date(secs)
}

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_numbers() {
        assert_eq!(date(0), "-");
        assert_eq!(date(1_797_379_200), "2026-12-16");
        assert_eq!(date(951_782_400), "2000-02-29");
        assert_eq!(count(1_234_567), "1,234,567");
        assert_eq!(count(12), "12");
        assert_eq!(gb(1_073_741_824 * 3 / 2), "1.5");
        assert_eq!(clock12(0, 5), "12:05 AM");
        assert_eq!(clock12(12, 0), "12:00 PM");
        assert_eq!(clock12(19, 42), "7:42 PM");
    }

    #[test]
    fn quoting() {
        assert_eq!(ps_quote(r"C:\it's"), r"'C:\it''s'");
        assert_eq!(html("<a href='x'>&"), "&lt;a href=&#39;x&#39;&gt;&amp;");
    }
}
