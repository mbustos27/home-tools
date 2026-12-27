//! Time without a clock. The inventory holds naive local stamps ("2026-10-27 08:00"); the core treats a stamp as "seconds since 1970-01-01T00:00:00 on the local wall clock"
//! and `now` arrives the same way (the caller reads the real clock). That ignores a daylight-saving change between a stamp and now: an age can be an hour off across one.
//! That is a recorded difference from the Python suite, which asked the operating system (docs/MIGRATION.md).

const SECS_PER_DAY: i64 = 86_400;

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 {
                29
            } else {
                28
            }
        }
    }
}

/// Days since 1970-01-01 for a proleptic Gregorian date (Howard Hinnant's algorithm).
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn num(s: &str, min_len: usize, max_len: usize) -> Option<i64> {
    if s.len() < min_len || s.len() > max_len || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// "YYYY-MM-DD HH:MM", "YYYY-MM-DD HH:MM:SS" or "YYYY-MM-DDTHH:MM:SS" (the three shapes the Python suite accepted) to local seconds. Impossible dates are refused.
pub fn parse_local(s: &str) -> Option<i64> {
    let s = s.trim();
    let (date, time, t_form) = match (s.split_once(' '), s.split_once('T')) {
        (Some((d, t)), _) => (d, t, false),
        (None, Some((d, t))) => (d, t, true),
        _ => return None,
    };
    let mut dp = date.split('-');
    let (y, m, d) = (num(dp.next()?, 4, 4)?, num(dp.next()?, 1, 2)?, num(dp.next()?, 1, 2)?);
    if dp.next().is_some() || !(1..=12).contains(&m) || d < 1 || d > days_in_month(y, m) {
        return None;
    }
    let parts: Vec<&str> = time.split(':').collect();
    let want_seconds = t_form || parts.len() == 3;
    if (t_form && parts.len() != 3) || !(parts.len() == 2 || parts.len() == 3) {
        return None;
    }
    let (hh, mm) = (num(parts[0], 1, 2)?, num(parts[1], 1, 2)?);
    let ss = if want_seconds { num(parts[2], 1, 2)? } else { 0 };
    if hh > 23 || mm > 59 || ss > 59 {
        return None;
    }
    Some(days_from_civil(y, m, d) * SECS_PER_DAY + hh * 3600 + mm * 60 + ss)
}

/// Local seconds back to "YYYY-MM-DDTHH:MM:SS" (the stamp format the suite writes).
pub fn format_local(secs: i64) -> String {
    let days = secs.div_euclid(SECS_PER_DAY);
    let rem = secs.rem_euclid(SECS_PER_DAY);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}", rem / 3600, (rem % 3600) / 60, rem % 60)
}

/// One decimal place, halves away from zero. (Python's round() goes to the even digit on exact ties; recorded in docs/MIGRATION.md.)
pub fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

/// Hours between a stamp and `now`, to one decimal; None for a stamp that does not parse.
pub fn age_hours(stamp: &str, now: i64) -> Option<f64> {
    parse_local(stamp).map(|t| round1((now - t) as f64 / 3600.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_dates_match_the_unix_epoch_arithmetic() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(days_from_civil(2026, 1, 1), 20_454, "56 years from 1970 with 14 leap days");
        assert_eq!(days_from_civil(2026, 10, 27), 20_753);
        assert_eq!(parse_local("2026-10-27 12:00"), Some(20_753 * 86_400 + 12 * 3600));
    }

    #[test]
    fn format_and_parse_round_trip_across_years_and_leap_days() {
        for stamp in ["1969-12-31T23:59:59", "2000-02-29T00:00:00", "2024-02-29T12:34:56", "2026-10-27T08:00:00", "2100-03-01T00:00:01"] {
            assert_eq!(format_local(parse_local(stamp).unwrap()), stamp);
        }
    }

    #[test]
    fn the_three_accepted_shapes_and_nothing_else() {
        let a = parse_local("2026-10-27 08:00").unwrap();
        assert_eq!(parse_local("2026-10-27 08:00:00"), Some(a));
        assert_eq!(parse_local("2026-10-27T08:00:00"), Some(a));
        assert_eq!(parse_local("2026-10-27T08:00"), None, "the T form needs seconds, as in the Python suite");
        for bad in [
            "",
            "not a date",
            "2026-10-27",
            "2026-13-01 00:00",
            "2026-02-30 00:00",
            "2025-02-29 00:00",
            "2026-10-27 24:00",
            "2026-10-27 08:60",
            "2026-10-27 08",
            "26-10-27 08:00",
            "2026-10-27 08:00:00:00",
        ] {
            assert_eq!(parse_local(bad), None, "{bad:?}");
        }
        assert_eq!(parse_local("  2026-10-27 08:00  "), Some(a), "surrounding spaces are ignored");
    }

    #[test]
    fn century_years_are_leap_years_only_every_four_hundred() {
        assert!(parse_local("2000-02-29 00:00").is_some(), "2000 was a leap year");
        assert!(parse_local("2400-02-29 00:00").is_some());
        assert!(parse_local("2100-02-29 00:00").is_none(), "2100 is not");
        assert!(parse_local("2200-02-29 00:00").is_none());
        assert_eq!(parse_local("2100-03-01 00:00").unwrap() - parse_local("2100-02-28 00:00").unwrap(), 86_400, "so Feb 28 is followed by Mar 1");
    }

    #[test]
    fn ages_are_hours_to_one_decimal() {
        let now = parse_local("2026-10-27 12:00").unwrap();
        assert_eq!(age_hours("2026-10-27 08:00", now), Some(4.0));
        assert_eq!(age_hours("2026-10-27 11:30", now), Some(0.5));
        assert_eq!(age_hours("2026-10-26 12:00", now), Some(24.0));
        assert_eq!(age_hours("garbage", now), None);
        assert_eq!(age_hours("2026-10-27 13:00", now), Some(-1.0), "a stamp in the future is a negative age, not a crash");
    }

    #[test]
    fn round1_goes_half_away_from_zero() {
        assert_eq!(round1(0.25), 0.3);
        assert_eq!(round1(-0.25), -0.3);
        assert_eq!(round1(100.04), 100.0);
        assert_eq!(round1(2.0), 2.0);
    }
}
