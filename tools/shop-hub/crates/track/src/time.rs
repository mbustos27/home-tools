//! Date helpers: carrier timestamps to `YYYY-MM-DD` dates and Unix milliseconds.
//!
//! Local to this crate on purpose (no date library): the formats carriers send are few and fixed.

/// One carrier timestamp: the calendar day as the carrier wrote it (the local day at the scan,
/// which is what deadlines care about) and the instant in Unix milliseconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stamp {
    pub date: String,
    pub ms: i64,
}

/// Parses `YYYY-MM-DD`, optionally followed by `THH:MM[:SS[.fff]]` and `Z` / `±HH:MM` / `±HHMM`.
/// Without an offset the time is taken as UTC: carriers then send the local time of the scan, and
/// the instant only orders events, while the date is kept exactly as written.
pub(crate) fn parse_iso(s: &str) -> Option<Stamp> {
    let s = s.trim();
    if !s.is_ascii() || s.len() < 10 {
        return None;
    }
    let b = s.as_bytes();
    if b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let y: i64 = num(&s[0..4])?;
    let m: u32 = num(&s[5..7])?;
    let d: u32 = num(&s[8..10])?;
    if !valid_ymd(y, m, d) {
        return None;
    }
    let mut secs = 0i64;
    let mut rest = &s[10..];
    if let Some(r) = rest.strip_prefix('T').or_else(|| rest.strip_prefix(' ')) {
        let rb = r.as_bytes();
        if rb.len() < 5 || rb[2] != b':' {
            return None;
        }
        let hh: i64 = num(&r[0..2])?;
        let mm: i64 = num(&r[3..5])?;
        let mut ss = 0i64;
        let mut idx = 5;
        if rb.len() >= 8 && rb[5] == b':' {
            ss = num(&r[6..8])?;
            idx = 8;
            if rb.get(8) == Some(&b'.') {
                idx = 9;
                while idx < rb.len() && rb[idx].is_ascii_digit() {
                    idx += 1;
                }
            }
        }
        if hh > 23 || mm > 59 || ss > 60 {
            return None;
        }
        secs = hh * 3600 + mm * 60 + ss;
        rest = &r[idx..];
    }
    let offset = parse_offset(rest)?;
    Some(Stamp { date: s[0..10].to_string(), ms: (days_from_civil(y, m, d) * 86_400 + secs - offset) * 1000 })
}

/// UPS style: `YYYYMMDD`, optional `HHMMSS` (leading zeros may be missing), optional `±HH:MM`.
pub(crate) fn parse_compact(date: &str, time: Option<&str>, offset: Option<&str>) -> Option<Stamp> {
    let date = date.trim();
    if date.len() != 8 || !date.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let (y, m, d): (i64, u32, u32) = (num(&date[0..4])?, num(&date[4..6])?, num(&date[6..8])?);
    if !valid_ymd(y, m, d) {
        return None;
    }
    let mut secs = 0i64;
    if let Some(t) = time.map(str::trim).filter(|t| !t.is_empty()) {
        if t.len() > 6 || !t.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let t = format!("{t:0>6}");
        let (hh, mm, ss): (i64, i64, i64) = (num(&t[0..2])?, num(&t[2..4])?, num(&t[4..6])?);
        if hh > 23 || mm > 59 || ss > 60 {
            return None;
        }
        secs = hh * 3600 + mm * 60 + ss;
    }
    let offset = match offset.map(str::trim).filter(|o| !o.is_empty()) {
        Some(o) => parse_offset(o)?,
        None => 0,
    };
    Some(Stamp {
        date: format!("{y:04}-{m:02}-{d:02}"),
        ms: (days_from_civil(y, m, d) * 86_400 + secs - offset) * 1000,
    })
}

/// The UTC calendar day of an instant, `YYYY-MM-DD`.
pub(crate) fn utc_date(ms: i64) -> String {
    let (y, m, d) = civil_from_days(ms.div_euclid(86_400_000));
    format!("{y:04}-{m:02}-{d:02}")
}

/// The UTC calendar month of an instant, `YYYY-MM`.
pub(crate) fn utc_month(ms: i64) -> String {
    utc_date(ms)[0..7].to_string()
}

fn parse_offset(s: &str) -> Option<i64> {
    if s.is_empty() || s == "Z" || s == "z" {
        return Some(0);
    }
    let sign = match s.as_bytes()[0] {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let r = s[1..].replace(':', "");
    let (h, m): (i64, i64) = match r.len() {
        2 => (num(&r)?, 0),
        4 => (num(&r[0..2])?, num(&r[2..4])?),
        _ => return None,
    };
    if h > 14 || m > 59 {
        return None;
    }
    Some(sign * (h * 3600 + m * 60))
}

fn num<T: std::str::FromStr>(s: &str) -> Option<T> {
    if s.is_empty() || !s.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

fn valid_ymd(y: i64, m: u32, d: u32) -> bool {
    if !(1970..=9999).contains(&y) || !(1..=12).contains(&m) || d == 0 {
        return false;
    }
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let days = match m {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    d <= days
}

/// Days since 1970-01-01 (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (i64::from(m) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_forms() {
        let s = parse_iso("2021-03-04T17:12:57").unwrap();
        assert_eq!(s.date, "2021-03-04");
        assert_eq!(s.ms, 1_614_877_977_000);
        assert_eq!(parse_iso("2021-03-04T10:12:57.000Z").unwrap().ms, 1_614_852_777_000);
        // The date stays the carrier's local day even when the offset moves the instant.
        let s = parse_iso("2021-03-04T23:30:00-05:00").unwrap();
        assert_eq!(s.date, "2021-03-04");
        assert_eq!(utc_date(s.ms), "2021-03-05");
        assert_eq!(parse_iso("2021-03-04T10:12:57+0200").unwrap().ms, parse_iso("2021-03-04T08:12:57Z").unwrap().ms);
        assert_eq!(parse_iso("2021-03-04").unwrap().ms, 1_614_816_000_000);
        assert_eq!(parse_iso("2026-11-10T00:00:00.0Z").unwrap().date, "2026-11-10");
        assert_eq!(parse_iso("2018-08-03 14:00").unwrap().date, "2018-08-03");
    }

    #[test]
    fn iso_rejects_nonsense() {
        for bad in ["", "2021-13-01", "2021-02-30", "21-03-04", "2021/03/04", "2021-03-04T25:00", "2021-03-04Tnoon", "2021-03-04T10:00+99:00", "２０２１-03-04"] {
            assert!(parse_iso(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn compact_forms() {
        let s = parse_compact("20230105", Some("143000"), Some("-05:00")).unwrap();
        assert_eq!(s.date, "2023-01-05");
        assert_eq!(s.ms, parse_iso("2023-01-05T19:30:00Z").unwrap().ms);
        assert_eq!(parse_compact("20210210", Some("74700"), None).unwrap().ms, parse_iso("2021-02-10T07:47:00Z").unwrap().ms);
        assert_eq!(parse_compact("20210210", None, None).unwrap().date, "2021-02-10");
        assert!(parse_compact("2021021", None, None).is_none());
        assert!(parse_compact("20210230", None, None).is_none());
        assert!(parse_compact("20210210", Some("1234567"), None).is_none());
    }

    #[test]
    fn utc_calendar_round_trip() {
        for day in [0i64, 59, 60, 365, 10_957, 19_000, 20_774, 2_932_896] {
            let (y, m, d) = civil_from_days(day);
            assert_eq!(days_from_civil(y, m, d), day);
        }
        assert_eq!(utc_date(0), "1970-01-01");
        assert_eq!(utc_month(1_794_960_000_000), "2026-11");
    }
}
