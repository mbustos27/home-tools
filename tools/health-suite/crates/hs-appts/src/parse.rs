//! Date and time entry. Times: `3:30 PM`, `330p`, `15:30`, `noon`. A time like `3:30` with no AM/PM is refused rather than guessed.
//! Dates: `2026-12-20`, `12/20/2026`, `12/20` (the next Dec 20 from today), `today`, `tomorrow`.
use jiff::civil::{Date, Time};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParseError {
    #[error("\"{0}\" is not a time. Enter a time like 3:30 PM.")]
    NotATime(String),
    #[error("\"{0}\" has no AM or PM. Add AM or PM.")]
    NeedsMeridiem(String),
    #[error("\"{0}\" is not a date. Enter a date like 12/20 or 2026-12-20.")]
    NotADate(String),
}

pub fn parse_time(input: &str) -> Result<Time, ParseError> {
    let raw = input.trim();
    let bad = || ParseError::NotATime(raw.to_string());
    let lower: String = raw.to_ascii_lowercase().chars().filter(|c| !c.is_whitespace() && *c != '.').collect();
    match lower.as_str() {
        "noon" => return Ok(Time::constant(12, 0, 0, 0)),
        "midnight" => return Ok(Time::constant(0, 0, 0, 0)),
        "" => return Err(bad()),
        _ => {}
    }
    let (body, pm) = if let Some(b) = lower.strip_suffix("am").or_else(|| lower.strip_suffix('a')) {
        (b, Some(false))
    } else if let Some(b) = lower.strip_suffix("pm").or_else(|| lower.strip_suffix('p')) {
        (b, Some(true))
    } else {
        (lower.as_str(), None)
    };
    if body.is_empty() || !body.chars().all(|c| c.is_ascii_digit() || c == ':') {
        return Err(bad());
    }
    let (h, m): (i8, i8) = if let Some((h, m)) = body.split_once(':') {
        if h.is_empty() || h.len() > 2 || m.len() != 2 {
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
    let h24 = match pm {
        Some(pm) => {
            if !(1..=12).contains(&h) {
                return Err(bad());
            }
            match (h, pm) {
                (12, false) => 0,
                (12, true) => 12,
                (h, false) => h,
                (h, true) => h + 12,
            }
        }
        None if h > 23 => return Err(bad()),
        // 24-hour forms: 0:15, 13:00, 0830
        None if h == 0 || h > 12 || body.len() == 4 && body.starts_with('0') => h,
        None => return Err(ParseError::NeedsMeridiem(raw.to_string())),
    };
    Ok(Time::new(h24, m, 0, 0).expect("checked range"))
}

pub fn parse_date(input: &str, today: Date) -> Result<Date, ParseError> {
    let raw = input.trim();
    let bad = || ParseError::NotADate(raw.to_string());
    match raw.to_ascii_lowercase().as_str() {
        "today" => return Ok(today),
        "tomorrow" => return today.tomorrow().map_err(|_| bad()),
        _ => {}
    }
    if let Ok(d) = raw.parse::<Date>() {
        return Ok(d);
    }
    let parts: Vec<&str> = raw.split(['/', '-']).collect();
    let num = |s: &str| s.trim().parse::<i16>().map_err(|_| bad());
    match parts.as_slice() {
        [m, d] => {
            let (m, d) = (num(m)?, num(d)?);
            let this = Date::new(today.year(), m as i8, d as i8).map_err(|_| bad())?;
            if this >= today { Ok(this) } else { Date::new(today.year() + 1, m as i8, d as i8).map_err(|_| bad()) }
        }
        [m, d, y] => {
            let y = num(y)?;
            let y = if y < 100 { 2000 + y } else { y };
            Date::new(y, num(m)? as i8, num(d)? as i8).map_err(|_| bad())
        }
        _ => Err(bad()),
    }
}

/// `3:05 PM`, `12:00 PM`.
pub fn fmt_time(t: Time) -> String {
    let (h12, mer) = match t.hour() {
        0 => (12, "AM"),
        h @ 1..=11 => (h, "AM"),
        12 => (12, "PM"),
        h => (h - 12, "PM"),
    };
    format!("{h12}:{:02} {mer}", t.minute())
}
