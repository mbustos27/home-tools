//! Calendar dates (`YYYY-MM-DD`, the user's local calendar) and Unix-millisecond helpers.
//!
//! Deadlines are about days, not instants, so the model stores dates as strings. Everything here
//! parses strictly (exactly `YYYY-MM-DD`, a real day, year 1900..=9999), never panics, and uses
//! the `time` crate for the calendar maths and for the Windows local UTC offset (DST included).

use std::fmt;
use std::str::FromStr;

use time::{Month, OffsetDateTime, UtcOffset};

use crate::error::{invalid, Error, Result};
use crate::model::Ms;

/// Milliseconds in a second.
pub const MS_PER_SECOND: Ms = 1_000;
/// Milliseconds in a minute.
pub const MS_PER_MINUTE: Ms = 60 * MS_PER_SECOND;
/// Milliseconds in an hour.
pub const MS_PER_HOUR: Ms = 60 * MS_PER_MINUTE;
/// Milliseconds in a (24-hour) day.
pub const MS_PER_DAY: Ms = 24 * MS_PER_HOUR;

/// Earliest year accepted. Keeps every date a four-digit year that sorts as text.
pub const MIN_YEAR: i32 = 1900;
/// Latest year accepted.
pub const MAX_YEAR: i32 = 9999;

/// Largest day offset `add_days` accepts (about 11,000 years): anything bigger is a bug upstream.
const MAX_DAY_SHIFT: i64 = 4_000_000;

const MONTH_ABBR: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// A validated calendar date. Orders chronologically; displays as `YYYY-MM-DD`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Ymd {
    year: i32,
    month: u8,
    day: u8,
}

impl Ymd {
    /// A date from its parts, if it is a real day in the accepted year range.
    pub fn new(year: i32, month: u8, day: u8) -> Result<Ymd> {
        if !(MIN_YEAR..=MAX_YEAR).contains(&year) {
            return invalid(format!("year {year} is outside {MIN_YEAR}..={MAX_YEAR}"));
        }
        if !(1..=12).contains(&month) {
            return invalid(format!("month {month} is not 1..=12"));
        }
        let dim = days_in_month(year, month);
        if day == 0 || day > dim {
            return invalid(format!("{year:04}-{month:02} has no day {day}"));
        }
        Ok(Ymd { year, month, day })
    }

    /// Parses exactly `YYYY-MM-DD` (no spaces, no time part, no other separators).
    pub fn parse(s: &str) -> Result<Ymd> {
        let b = s.as_bytes();
        let shape_ok = b.len() == 10
            && b[4] == b'-'
            && b[7] == b'-'
            && b.iter().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit());
        if !shape_ok {
            return invalid(format!("{:?} is not a date in YYYY-MM-DD form", truncate(s, 40)));
        }
        let num = |r: std::ops::Range<usize>| -> u32 { b[r].iter().fold(0u32, |n, c| n * 10 + u32::from(c - b'0')) };
        // The digit checks above make these conversions infallible; fall back to an error anyway.
        let year = i32::try_from(num(0..4)).map_err(|_| Error::Invalid(format!("{s}: bad year")))?;
        let month = u8::try_from(num(5..7)).map_err(|_| Error::Invalid(format!("{s}: bad month")))?;
        let day = u8::try_from(num(8..10)).map_err(|_| Error::Invalid(format!("{s}: bad day")))?;
        Ymd::new(year, month, day).map_err(|e| Error::Invalid(format!("{s} is not a real date: {}", e.message())))
    }

    /// The year.
    pub fn year(self) -> i32 {
        self.year
    }
    /// The month, 1..=12.
    pub fn month(self) -> u8 {
        self.month
    }
    /// The day of the month, 1..=31.
    pub fn day(self) -> u8 {
        self.day
    }

    fn to_time(self) -> Result<time::Date> {
        let month = Month::try_from(self.month).map_err(|e| Error::Invalid(e.to_string()))?;
        time::Date::from_calendar_date(self.year, month, self.day).map_err(|e| Error::Invalid(e.to_string()))
    }

    fn from_time(d: time::Date) -> Result<Ymd> {
        Ymd::new(d.year(), u8::from(d.month()), d.day())
    }

    /// This date plus `days` (negative goes back). Errors outside the year range.
    pub fn add_days(self, days: i64) -> Result<Ymd> {
        if !(-MAX_DAY_SHIFT..=MAX_DAY_SHIFT).contains(&days) {
            return invalid(format!("cannot move a date by {days} days"));
        }
        let jd = i64::from(self.to_time()?.to_julian_day()) + days;
        let jd = i32::try_from(jd).map_err(|_| Error::Invalid("date out of range".into()))?;
        let d = time::Date::from_julian_day(jd).map_err(|e| Error::Invalid(e.to_string()))?;
        Ymd::from_time(d)
    }

    /// This date plus whole calendar months. The day is clamped to the end of a shorter month
    /// (Jan 31 + 1 month = Feb 28, or Feb 29 in a leap year).
    pub fn add_months(self, months: i64) -> Result<Ymd> {
        let index = i64::from(self.year)
            .checked_mul(12)
            .and_then(|n| n.checked_add(i64::from(self.month) - 1))
            .and_then(|n| n.checked_add(months))
            .ok_or_else(|| Error::Invalid(format!("cannot move a date by {months} months")))?;
        let year = i32::try_from(index.div_euclid(12)).map_err(|_| Error::Invalid("date out of range".into()))?;
        let month = u8::try_from(index.rem_euclid(12) + 1).map_err(|_| Error::Invalid("bad month".into()))?;
        if !(MIN_YEAR..=MAX_YEAR).contains(&year) {
            return invalid(format!("year {year} is outside {MIN_YEAR}..={MAX_YEAR}"));
        }
        let day = self.day.min(days_in_month(year, month));
        Ymd::new(year, month, day)
    }

    /// Whole days from `self` to `other` (positive when `other` is later).
    pub fn days_until(self, other: Ymd) -> Result<i64> {
        Ok(i64::from(other.to_time()?.to_julian_day()) - i64::from(self.to_time()?.to_julian_day()))
    }

    /// A short human form: `Nov 30, 2026`.
    pub fn pretty(self) -> String {
        let m = MONTH_ABBR.get(usize::from(self.month).saturating_sub(1)).copied().unwrap_or("?");
        format!("{m} {}, {}", self.day, self.year)
    }
}

impl fmt::Display for Ymd {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

impl FromStr for Ymd {
    type Err = Error;
    fn from_str(s: &str) -> Result<Ymd> {
        Ymd::parse(s)
    }
}

/// True for leap years in the Gregorian calendar.
pub fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// Days in a month (0 for a month outside 1..=12).
pub fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Parses a `YYYY-MM-DD` string.
pub fn parse(s: &str) -> Result<Ymd> {
    Ymd::parse(s)
}

/// Checks a `YYYY-MM-DD` string, naming the field in the error.
pub fn validate(field: &str, s: &str) -> Result<()> {
    Ymd::parse(s).map(|_| ()).map_err(|e| Error::Invalid(format!("{field}: {}", e.message())))
}

/// True when `s` is a real `YYYY-MM-DD` date.
pub fn is_valid(s: &str) -> bool {
    Ymd::parse(s).is_ok()
}

/// `date + days`, as a string.
pub fn add_days(date: &str, days: i64) -> Result<String> {
    Ok(Ymd::parse(date)?.add_days(days)?.to_string())
}

/// `date + months` (clamped to month end), as a string.
pub fn add_months(date: &str, months: i64) -> Result<String> {
    Ok(Ymd::parse(date)?.add_months(months)?.to_string())
}

/// Whole days from `from` to `to` (positive when `to` is later).
pub fn days_between(from: &str, to: &str) -> Result<i64> {
    Ymd::parse(from)?.days_until(Ymd::parse(to)?)
}

/// `Nov 30, 2026` for a valid date; the input unchanged otherwise.
pub fn pretty(date: &str) -> String {
    Ymd::parse(date).map(Ymd::pretty).unwrap_or_else(|_| date.to_string())
}

/// Now, in Unix milliseconds. A clock before 1970 reads as 0.
pub fn now_ms() -> Ms {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| Ms::try_from(d.as_millis()).unwrap_or(Ms::MAX))
        .unwrap_or(0)
}

/// Hours as milliseconds.
pub fn hours_ms(hours: u32) -> Ms {
    Ms::from(hours) * MS_PER_HOUR
}

/// Days as milliseconds (saturating).
pub fn days_ms(days: i64) -> Ms {
    days.saturating_mul(MS_PER_DAY)
}

fn instant(ms: Ms) -> Result<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000)
        .map_err(|e| Error::Invalid(format!("instant {ms} ms is out of range: {e}")))
}

/// The UTC calendar date of an instant.
pub fn utc_date_of(ms: Ms) -> Result<Ymd> {
    Ymd::from_time(instant(ms)?.date())
}

/// The local UTC offset at an instant, in seconds (DST-aware on Windows). 0 when the system
/// cannot say (some Unix setups), so dates fall back to UTC rather than failing.
pub fn local_offset_seconds_at(ms: Ms) -> i32 {
    instant(ms)
        .ok()
        .and_then(|t| UtcOffset::local_offset_at(t).ok())
        .map(UtcOffset::whole_seconds)
        .unwrap_or(0)
}

/// The calendar date of an instant with a fixed offset (seconds east of UTC).
pub fn date_at_offset(ms: Ms, offset_seconds: i32) -> Result<Ymd> {
    let offset = UtcOffset::from_whole_seconds(offset_seconds)
        .map_err(|e| Error::Invalid(format!("offset {offset_seconds} s: {e}")))?;
    let t = instant(ms)?
        .checked_to_offset(offset)
        .ok_or_else(|| Error::Invalid(format!("instant {ms} ms is out of range")))?;
    Ymd::from_time(t.date())
}

/// The user's local calendar date of an instant.
pub fn local_date_of(ms: Ms) -> Result<Ymd> {
    date_at_offset(ms, local_offset_seconds_at(ms))
}

/// Today in the user's local calendar, as `YYYY-MM-DD`.
pub fn today_local() -> String {
    let now = now_ms();
    local_date_of(now)
        .or_else(|_| utc_date_of(now))
        .map(|d| d.to_string())
        // Only reachable with a clock outside 1900..=9999.
        .unwrap_or_else(|_| "1970-01-01".to_string())
}

fn truncate(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Ymd {
        Ymd::parse(s).unwrap()
    }

    #[test]
    fn parses_and_formats_round_trip() {
        for s in ["1900-01-01", "2026-11-17", "2024-02-29", "9999-12-31", "2000-02-29"] {
            assert_eq!(d(s).to_string(), s);
            assert!(is_valid(s));
        }
        let x = d("2026-03-05");
        assert_eq!((x.year(), x.month(), x.day()), (2026, 3, 5));
    }

    #[test]
    fn rejects_bad_shapes_and_impossible_days() {
        for s in [
            "", "2026-1-05", "2026-01-5", "2026/01/05", " 2026-01-05", "2026-01-05 ", "2026-01-05T00:00",
            "20260105", "2026-13-01", "2026-00-10", "2026-01-00", "2026-01-32", "2026-04-31", "2025-02-29",
            "1900-02-29", "2100-02-29", "1899-12-31", "+026-01-01", "２０２６-01-01", "abcd-ef-gh",
        ] {
            assert!(Ymd::parse(s).is_err(), "{s:?} should be rejected");
        }
        let e = validate("ordered_on", "2026-02-30").unwrap_err();
        assert!(e.message().starts_with("ordered_on:"), "{e}");
    }

    #[test]
    fn leap_years() {
        assert!(is_leap_year(2024) && is_leap_year(2000) && is_leap_year(2400));
        assert!(!is_leap_year(2026) && !is_leap_year(1900) && !is_leap_year(2100));
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);
        assert_eq!(days_in_month(2026, 13), 0);
    }

    #[test]
    fn add_days_across_month_year_and_leap_boundaries() {
        assert_eq!(add_days("2026-01-31", 1).unwrap(), "2026-02-01");
        assert_eq!(add_days("2026-02-28", 1).unwrap(), "2026-03-01");
        assert_eq!(add_days("2024-02-28", 1).unwrap(), "2024-02-29");
        assert_eq!(add_days("2024-02-29", 1).unwrap(), "2024-03-01");
        assert_eq!(add_days("2026-12-31", 1).unwrap(), "2027-01-01");
        assert_eq!(add_days("2027-01-01", -1).unwrap(), "2026-12-31");
        assert_eq!(add_days("2026-11-10", 30).unwrap(), "2026-12-10");
        assert_eq!(add_days("2024-01-01", 366).unwrap(), "2025-01-01");
        assert_eq!(add_days("2026-11-17", 0).unwrap(), "2026-11-17");
        assert!(add_days("9999-12-31", 1).is_err());
        assert!(add_days("1900-01-01", -1).is_err());
        assert!(add_days("2026-01-01", i64::MAX).is_err());
        assert!(add_days("2026-01-01", i64::MIN).is_err());
    }

    #[test]
    fn add_months_clamps_to_month_end() {
        assert_eq!(add_months("2026-01-31", 1).unwrap(), "2026-02-28");
        assert_eq!(add_months("2024-01-31", 1).unwrap(), "2024-02-29");
        assert_eq!(add_months("2024-02-29", 12).unwrap(), "2025-02-28");
        assert_eq!(add_months("2024-02-29", 48).unwrap(), "2028-02-29");
        assert_eq!(add_months("2026-03-31", 1).unwrap(), "2026-04-30");
        assert_eq!(add_months("2026-11-17", 12).unwrap(), "2027-11-17");
        assert_eq!(add_months("2026-11-30", 3).unwrap(), "2027-02-28");
        assert_eq!(add_months("2026-12-15", 1).unwrap(), "2027-01-15");
        assert_eq!(add_months("2026-01-15", -1).unwrap(), "2025-12-15");
        assert_eq!(add_months("2026-03-31", -1).unwrap(), "2026-02-28");
        assert_eq!(add_months("2026-05-10", 0).unwrap(), "2026-05-10");
        assert!(add_months("9999-12-01", 1).is_err());
        assert!(add_months("2026-01-01", i64::MAX).is_err());
        assert!(add_months("2026-01-01", i64::MIN).is_err());
    }

    #[test]
    fn days_between_and_ordering() {
        assert_eq!(days_between("2026-11-17", "2026-11-24").unwrap(), 7);
        assert_eq!(days_between("2026-11-24", "2026-11-17").unwrap(), -7);
        assert_eq!(days_between("2024-02-01", "2024-03-01").unwrap(), 29);
        assert_eq!(days_between("2026-02-01", "2026-03-01").unwrap(), 28);
        assert!(d("2026-02-01") < d("2026-10-01"));
        assert!(days_between("2026-11-17", "nope").is_err());
    }

    #[test]
    fn add_days_matches_a_naive_day_counter() {
        // Walk day by day for ten years, including two leap days, and compare.
        let mut naive = (2023, 1u8, 1u8);
        let start = d("2023-01-01");
        for n in 0..3_700i64 {
            let expected = Ymd::new(naive.0, naive.1, naive.2).unwrap();
            assert_eq!(start.add_days(n).unwrap(), expected, "day {n}");
            assert_eq!(start.days_until(expected).unwrap(), n);
            naive.2 += 1;
            if naive.2 > days_in_month(naive.0, naive.1) {
                naive.2 = 1;
                naive.1 += 1;
                if naive.1 > 12 {
                    naive.1 = 1;
                    naive.0 += 1;
                }
            }
        }
    }

    #[test]
    fn instants_to_dates() {
        // 2026-11-17T12:00:00Z
        let noon = 1_794_916_800_000;
        assert_eq!(utc_date_of(noon).unwrap().to_string(), "2026-11-17");
        assert_eq!(date_at_offset(noon, 13 * 3600).unwrap().to_string(), "2026-11-18");
        assert_eq!(date_at_offset(noon, -13 * 3600).unwrap().to_string(), "2026-11-16");
        assert_eq!(utc_date_of(0).unwrap().to_string(), "1970-01-01");
        assert!(utc_date_of(Ms::MAX).is_err());
        assert!(date_at_offset(noon, 100 * 3600).is_err());
        // The local date is within a day of the UTC date, whatever this machine's zone is.
        let local = local_date_of(noon).unwrap();
        assert!(local.days_until(d("2026-11-17")).unwrap().abs() <= 1);
        assert!(is_valid(&today_local()));
    }

    #[test]
    fn ms_helpers_and_pretty() {
        assert_eq!(hours_ms(12), 43_200_000);
        assert_eq!(days_ms(2), 172_800_000);
        assert_eq!(days_ms(i64::MAX), i64::MAX);
        assert!(now_ms() > 1_700_000_000_000);
        assert_eq!(pretty("2026-11-30"), "Nov 30, 2026");
        assert_eq!(pretty("garbage"), "garbage");
        assert_eq!("2026-01-02".parse::<Ymd>().unwrap(), d("2026-01-02"));
    }
}
