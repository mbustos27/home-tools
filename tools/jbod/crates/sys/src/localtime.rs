//! The only place the real clock is read. The core treats time as naive local seconds; this converts the Windows local wall clock into that.
use jbod_core::clock::{days_from_civil, parse_local};
use windows::Win32::System::SystemInformation::GetLocalTime;

use crate::hooks;

/// Now, as naive local seconds. `JBOD_NOW` ("2026-10-27 12:00") overrides it for tests.
pub fn now_local() -> i64 {
    if let Ok(fixed) = std::env::var(hooks::NOW)
        && let Some(t) = parse_local(&fixed)
    {
        return t;
    }
    let t = unsafe { GetLocalTime() };
    days_from_civil(t.wYear as i64, t.wMonth as i64, t.wDay as i64) * 86_400 + t.wHour as i64 * 3600 + t.wMinute as i64 * 60 + t.wSecond as i64
}

/// Real seconds since the Unix epoch, for durations that must survive a clock change in the state files (watch's "switched on since").
pub fn now_epoch() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// Whole seconds since the Unix epoch, for the `generatedAtEpoch` a consumer compares across machines. Under `JBOD_NOW` the fixed local time is used as if it were UTC, so a test sees the same number every run.
pub fn now_utc_epoch() -> i64 {
    if let Ok(fixed) = std::env::var(hooks::NOW)
        && let Some(t) = parse_local(&fixed)
    {
        return t;
    }
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}
