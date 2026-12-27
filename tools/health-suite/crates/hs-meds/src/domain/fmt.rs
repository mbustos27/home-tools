//! How times and spans read on screen and in toasts: 12-hour clock, the day named only when it is not today.
use super::timeparse::fmt_time;
use super::{DAY, Schedule, local_date};
use jiff::Timestamp;
use jiff::tz::TimeZone;

/// `8:00 AM`, `Yesterday 8:00 AM`, `Tomorrow 8:00 AM`, `Mon Dec 14, 8:00 AM`.
pub fn when(t: Timestamp, now: Timestamp, tz: &TimeZone) -> String {
    let dt = tz.to_datetime(t);
    let clock = fmt_time(dt.time());
    let (d, today) = (dt.date(), local_date(tz, now));
    if d == today {
        clock
    } else if today.yesterday().ok() == Some(d) {
        format!("Yesterday {clock}")
    } else if today.tomorrow().ok() == Some(d) {
        format!("Tomorrow {clock}")
    } else {
        format!("{}, {clock}", day(d, today))
    }
}

/// `Today`, `Yesterday`, `Tomorrow`, or `Mon Dec 14`.
pub fn day(d: jiff::civil::Date, today: jiff::civil::Date) -> String {
    const WD: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    const MO: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    if d == today {
        "Today".into()
    } else if today.yesterday().ok() == Some(d) {
        "Yesterday".into()
    } else if today.tomorrow().ok() == Some(d) {
        "Tomorrow".into()
    } else {
        format!("{} {} {}", WD[d.weekday().to_monday_zero_offset() as usize], MO[(d.month() - 1) as usize], d.day())
    }
}

/// A span of seconds as `1 h 05 min`, `12 min`, `45 s`.
pub fn span(secs: i64) -> String {
    let s = secs.abs();
    if s < 60 {
        format!("{s} s")
    } else if s < 3600 {
        format!("{} min", s / 60)
    } else if s < DAY {
        format!("{} h {:02} min", s / 3600, (s % 3600) / 60)
    } else {
        let d = s / DAY;
        format!("{d} {} {} h", if d == 1 { "day" } else { "days" }, (s % DAY) / 3600)
    }
}

/// `in 1 h 05 min` or `12 min ago`.
pub fn relative(t: Timestamp, now: Timestamp) -> String {
    let d = t.as_second() - now.as_second();
    if d >= 0 { format!("in {}", span(d)) } else { format!("{} ago", span(d)) }
}

/// `every 8 h`, `every 90 min`.
pub fn every(minutes: u32) -> String {
    if minutes.is_multiple_of(60) {
        format!("every {} h", minutes / 60)
    } else if minutes > 60 {
        format!("every {} h {:02} min", minutes / 60, minutes % 60)
    } else {
        format!("every {minutes} min")
    }
}

/// One line describing the schedule: `8:00 AM, 8:00 PM`, `Every 8 h from the last dose`, `As needed, 4 h apart, up to 4 in 24 h`.
pub fn schedule(s: &Schedule) -> String {
    match s {
        Schedule::Times(times) => times.iter().map(|t| fmt_time(*t)).collect::<Vec<_>>().join(", "),
        Schedule::Every { minutes } => {
            let e = every(*minutes);
            format!("{}{} from the last dose", e[..1].to_uppercase(), &e[1..])
        }
        Schedule::AsNeeded { min_gap_minutes, max_per_24h } => {
            let mut parts = vec!["As needed".to_string()];
            if *min_gap_minutes > 0 {
                parts.push(format!("{} apart", every(*min_gap_minutes).trim_start_matches("every ")));
            }
            if *max_per_24h > 0 {
                parts.push(format!("up to {max_per_24h} in 24 h"));
            }
            parts.join(", ")
        }
    }
}

/// Days of supply at or under which the supply line is marked.
pub const LOW_SUPPLY_DAYS: i64 = 7;

/// `24 on hand · about 12 days at this schedule, to Thu Jan 7`, and whether it is marked as running low.
pub fn supply(l: &super::SupplyLeft, now: Timestamp, tz: &TimeZone) -> (String, bool) {
    if l.left <= 0.0 {
        return ("None on hand by your count".into(), true);
    }
    let mut s = format!("{} on hand", super::drugs::amount_text(l.left));
    let Some(days) = l.days() else { return (s, false) };
    match days {
        0 => s.push_str(" · less than a day at this schedule"),
        1 => s.push_str(" · about 1 day at this schedule"),
        d => {
            let end = local_date(tz, super::add_secs(now, d * DAY));
            s.push_str(&format!(" · about {d} days at this schedule, to {}", day(end, local_date(tz, now))));
        }
    }
    (s, days <= LOW_SUPPLY_DAYS)
}
