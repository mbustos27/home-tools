//! Time entry. Accepts what people type: `8:30 pm`, `8:30pm`, `830p`, `8p`, `8 PM`, `20:30`, `0830`, `noon`, `midnight`.
//! A time with no AM/PM and an hour from 1 to 12 is ambiguous; the caller decides (`Clock::Ambiguous`).
use jiff::civil::{Date, Time};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Parsed {
    /// A definite time of day.
    Exact(Time),
    /// `8:30` with no AM/PM: either the morning or the evening time.
    Ambiguous { am: Time, pm: Time },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TimeError {
    #[error("Enter a time like 8:30 PM.")]
    Empty,
    #[error("\"{0}\" is not a time. Enter a time like 8:30 PM.")]
    NotATime(String),
    #[error("\"{0}\" has no AM or PM. Add AM or PM.")]
    NeedsMeridiem(String),
    #[error("\"{0}\" is not a date. Enter a date like 12/14, 2026-12-14 or yesterday.")]
    NotADate(String),
    #[error("{0} has not happened yet.")]
    FutureDate(String),
}

fn t(h: i8, m: i8) -> Time {
    Time::new(h, m, 0, 0).expect("checked range")
}

pub fn parse(input: &str) -> Result<Parsed, TimeError> {
    let raw = input.trim();
    if raw.is_empty() {
        return Err(TimeError::Empty);
    }
    let bad = || TimeError::NotATime(raw.to_string());
    let lower: String = raw.to_ascii_lowercase().chars().filter(|c| !c.is_whitespace() && *c != '.').collect();
    match lower.as_str() {
        "noon" => return Ok(Parsed::Exact(t(12, 0))),
        "midnight" => return Ok(Parsed::Exact(t(0, 0))),
        _ => {}
    }
    let (body, meridiem) = if let Some(b) = lower.strip_suffix("am").or_else(|| lower.strip_suffix('a')) {
        (b, Some(false))
    } else if let Some(b) = lower.strip_suffix("pm").or_else(|| lower.strip_suffix('p')) {
        (b, Some(true))
    } else {
        (lower.as_str(), None)
    };
    if body.is_empty() || !body.chars().all(|c| c.is_ascii_digit() || c == ':') {
        return Err(bad());
    }
    let (h, m): (u32, u32) = if let Some((h, m)) = body.split_once(':') {
        if h.is_empty() || h.len() > 2 || m.len() != 2 || m.contains(':') {
            return Err(bad());
        }
        (h.parse().map_err(|_| bad())?, m.parse().map_err(|_| bad())?)
    } else {
        match body.len() {
            1 | 2 => (body.parse().map_err(|_| bad())?, 0),
            3 => (body[..1].parse().map_err(|_| bad())?, body[1..].parse().map_err(|_| bad())?),
            4 => (body[..2].parse().map_err(|_| bad())?, body[2..].parse().map_err(|_| bad())?),
            _ => return Err(bad()),
        }
    };
    if m > 59 {
        return Err(bad());
    }
    let (h, m) = (h as i8, m as i8);
    match meridiem {
        Some(pm) => {
            if !(1..=12).contains(&h) {
                return Err(bad());
            }
            let h24 = match (h, pm) {
                (12, false) => 0,
                (12, true) => 12,
                (h, false) => h,
                (h, true) => h + 12,
            };
            Ok(Parsed::Exact(t(h24, m)))
        }
        None => {
            if h > 23 {
                return Err(bad());
            }
            if h == 0 || h > 12 || body.len() == 4 && body.starts_with('0') {
                // 24-hour forms: 0:15, 13:00, 0830
                return Ok(Parsed::Exact(t(h, m)));
            }
            let am = if h == 12 { t(0, m) } else { t(h, m) };
            let pm = if h == 12 { t(12, m) } else { t(h + 12, m) };
            Ok(Parsed::Ambiguous { am, pm })
        }
    }
}

/// For a schedule: AM/PM must be given (or a 24-hour form).
pub fn parse_exact(input: &str) -> Result<Time, TimeError> {
    match parse(input)? {
        Parsed::Exact(t) => Ok(t),
        Parsed::Ambiguous { .. } => Err(TimeError::NeedsMeridiem(input.trim().to_string())),
    }
}

/// The day of a past dose: `today`, `yesterday`, `2026-12-14`, `12/14/2026`, or `12/14` (the last one that is not after today).
pub fn parse_past_date(input: &str, today: Date) -> Result<Date, TimeError> {
    let raw = input.trim();
    let bad = || TimeError::NotADate(raw.to_string());
    let num = |s: &str| if !s.is_empty() && s.len() <= 4 && s.bytes().all(|b| b.is_ascii_digit()) { s.parse::<i16>().map_err(|_| bad()) } else { Err(bad()) };
    let date = |y: i16, m: i16, d: i16| Date::new(y, i8::try_from(m).map_err(|_| bad())?, i8::try_from(d).map_err(|_| bad())?).map_err(|_| bad());
    let lower = raw.to_ascii_lowercase();
    let day = match lower.as_str() {
        "today" => today,
        "yesterday" => today.yesterday().map_err(|_| bad())?,
        _ => match (raw.split('-').collect::<Vec<_>>().as_slice(), raw.split('/').collect::<Vec<_>>().as_slice()) {
            ([y, m, d], _) if y.len() == 4 => date(num(y)?, num(m)?, num(d)?)?,
            (_, [m, d, y]) => {
                let y = num(y)?;
                date(if y < 100 { 2000 + y } else { y }, num(m)?, num(d)?)?
            }
            (_, [m, d]) => {
                let (m, d) = (num(m)?, num(d)?);
                // the last one: this year's, or an earlier year's (Feb 29 can be up to eight years back)
                (0..=8).filter_map(|back| date(today.year() - back, m, d).ok()).find(|x| *x <= today).ok_or_else(bad)?
            }
            _ => return Err(bad()),
        },
    };
    if day > today {
        return Err(TimeError::FutureDate(raw.to_string()));
    }
    if day.year() < 2000 {
        return Err(bad());
    }
    Ok(day)
}

/// `8:05 AM`, `12:00 PM`.
pub fn fmt_time(t: Time) -> String {
    let h = t.hour();
    let (h12, mer) = match h {
        0 => (12, "AM"),
        1..=11 => (h, "AM"),
        12 => (12, "PM"),
        _ => (h - 12, "PM"),
    };
    format!("{h12}:{:02} {mer}", t.minute())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exact(s: &str) -> String {
        match parse(s).unwrap() {
            Parsed::Exact(t) => fmt_time(t),
            other => panic!("{s}: {other:?}"),
        }
    }

    #[test]
    fn the_forms_people_type_all_land_on_the_same_time() {
        for s in ["8:30 pm", "8:30pm", "8:30 PM", "830p", "830 P.M.", "20:30", "8:30p"] {
            assert_eq!(exact(s), "8:30 PM", "{s}");
        }
        for s in ["8a", "8 am", "8:00 AM", "0800"] {
            assert_eq!(exact(s), "8:00 AM", "{s}");
        }
        assert_eq!(exact("12am"), "12:00 AM");
        assert_eq!(exact("12:15 pm"), "12:15 PM");
        assert_eq!(exact("noon"), "12:00 PM");
        assert_eq!(exact("midnight"), "12:00 AM");
        assert_eq!(exact("0:05"), "12:05 AM");
    }

    #[test]
    fn a_bare_hour_is_ambiguous_and_a_schedule_asks_for_am_or_pm() {
        assert_eq!(parse("8:30"), Ok(Parsed::Ambiguous { am: t(8, 30), pm: t(20, 30) }));
        assert_eq!(parse("12"), Ok(Parsed::Ambiguous { am: t(0, 0), pm: t(12, 0) }));
        assert_eq!(parse_exact("8:30").unwrap_err().to_string(), "\"8:30\" has no AM or PM. Add AM or PM.");
    }

    #[test]
    fn a_past_date_is_never_in_the_future() {
        let today = jiff::civil::date(2026, 12, 16);
        for (s, want) in [
            ("today", (2026, 12, 16)),
            ("Yesterday", (2026, 12, 15)),
            ("12/14", (2026, 12, 14)),
            ("12/16", (2026, 12, 16)),
            ("12/17", (2025, 12, 17)),
            ("2/29", (2024, 2, 29)),
            ("2026-12-14", (2026, 12, 14)),
            ("12/14/2026", (2026, 12, 14)),
            ("12/14/26", (2026, 12, 14)),
        ] {
            assert_eq!(parse_past_date(s, today), Ok(jiff::civil::date(want.0, want.1, want.2)), "{s}");
        }
        for s in ["2026-12-17", "12/17/2026", "9999-01-01"] {
            assert_eq!(parse_past_date(s, today), Err(TimeError::FutureDate(s.into())), "{s}");
        }
        for s in ["", "tomorrow", "13/40", "2/30", "12-14", "0012-12-14", "-5/3", "abc", "1/2/3/4", "300/1"] {
            assert_eq!(parse_past_date(s, today), Err(TimeError::NotADate(s.into())), "{s}");
        }
    }

    #[test]
    fn nonsense_is_refused_with_the_text_it_got() {
        for s in ["13pm", "8:61", "25:00", "abc", "8:3", "12345", "8::30", ":30", "pm"] {
            let e = parse(s).unwrap_err();
            assert!(matches!(e, TimeError::NotATime(_)), "{s}: {e:?}");
        }
        assert_eq!(parse("   "), Err(TimeError::Empty));
    }
}
