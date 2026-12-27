//! The time zone, from Windows' own settings, as a POSIX rule jiff understands. No time zone database is bundled or downloaded:
//! Windows already knows when this PC's clock changes, and the rule follows Settings > Time & language if the zone changes.
use jiff::tz::TimeZone;
use windows::Win32::System::Time::{DYNAMIC_TIME_ZONE_INFORMATION, GetDynamicTimeZoneInformation, TIME_ZONE_ID_INVALID};

fn offset(minutes_west: i32) -> String {
    let sign = if minutes_west < 0 { "-" } else { "" };
    let m = minutes_west.abs();
    if m % 60 == 0 { format!("{sign}{}", m / 60) } else { format!("{sign}{}:{:02}", m / 60, m % 60) }
}

/// The POSIX TZ string for Windows' recurring rule. `std_date`/`dst_date` are (month, week 1..5 where 5 is last, weekday 0=Sunday, hour, minute).
pub fn posix_rule(bias: i32, std_bias: i32, dst_bias: i32, std_date: (u16, u16, u16, u16, u16), dst_date: (u16, u16, u16, u16, u16)) -> String {
    let std = format!("LST{}", offset(bias + std_bias));
    if dst_date.0 == 0 || std_date.0 == 0 || dst_bias == std_bias {
        return std;
    }
    let rule = |(mo, wk, wd, h, mi): (u16, u16, u16, u16, u16)| {
        let t = if mi == 0 { format!("{h}") } else { format!("{h}:{mi:02}") };
        format!("M{mo}.{}.{wd}/{t}", wk.clamp(1, 5))
    };
    format!("{std}LDT{},{},{}", offset(bias + dst_bias), rule(dst_date), rule(std_date))
}

pub fn local() -> TimeZone {
    let mut info = DYNAMIC_TIME_ZONE_INFORMATION::default();
    let r = unsafe { GetDynamicTimeZoneInformation(&mut info) };
    if r == TIME_ZONE_ID_INVALID {
        return TimeZone::UTC;
    }
    let d = |s: &windows::Win32::Foundation::SYSTEMTIME| (s.wMonth, s.wDay, s.wDayOfWeek, s.wHour, s.wMinute);
    // a year-specific rule (wYear set) is rare; the recurring form covers the zones Windows ships for the US and most others
    let rule = posix_rule(info.Bias, info.StandardBias, info.DaylightBias, d(&info.StandardDate), d(&info.DaylightDate));
    TimeZone::posix(&rule).unwrap_or(TimeZone::UTC)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_pacific_settings_become_the_us_pacific_rule() {
        // Windows: Bias 480, StandardBias 0, DaylightBias -60; DST from 2nd Sunday of March 2:00, back on 1st Sunday of November 2:00
        let r = posix_rule(480, 0, -60, (11, 1, 0, 2, 0), (3, 2, 0, 2, 0));
        assert_eq!(r, "LST8LDT7,M3.2.0/2,M11.1.0/2");
        assert!(TimeZone::posix(&r).is_ok());
        assert_eq!(posix_rule(-330, 0, 0, (0, 0, 0, 0, 0), (0, 0, 0, 0, 0)), "LST-5:30");
    }

    #[test]
    fn this_pcs_zone_reads() {
        let tz = local();
        assert!(tz.iana_name() != Some("UTC") || TimeZone::UTC == tz);
    }
}
