//! The words of findings, in one place. A line states the subject, the number, the comparison and where it came from, in that order. It never tells the reader what to do and never guesses a
//! cause: commands are offered as `nextSteps`, and what a counter means belongs to the explain view. `tests` pins every string and bans the words of coaching.

/// A counter's display name; a key this table does not know is shown with its underscores as spaces.
pub fn counter_name(key: &str) -> String {
    match key {
        "realloc" => "Reallocated sectors".to_string(),
        "pending" => "Pending sectors".to_string(),
        "uncorrectable" => "Uncorrectable sectors".to_string(),
        "runtime_bad_blocks" => "Runtime bad blocks".to_string(),
        "media_errors" => "Media errors".to_string(),
        "crc" => "Interface CRC errors".to_string(),
        "reserve_used" => "Reserve blocks used".to_string(),
        "spare" => "Available spare".to_string(),
        "used" => "Rated life used".to_string(),
        "temp" => "Temperature".to_string(),
        "hours" => "Power-on hours".to_string(),
        "cmd_resets" => "Resets between command acceptance and completion".to_string(),
        "hw_resets" => "Hardware resets".to_string(),
        "power_cycles" => "Power cycles".to_string(),
        other => {
            let spaced = other.replace('_', " ");
            let mut chars = spaced.chars();
            chars.next().map(|c| c.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
        }
    }
}

/// An age as the person reads it: hours under two days, days after that.
pub fn age(hours: f64) -> String {
    if hours < 48.0 { format!("{hours:.0} h") } else { format!("{:.0} d", hours / 24.0) }
}

/// The label of an input in a line about it.
pub fn source_label(name: &str) -> &'static str {
    match name {
        "inventory" => "The drive inventory",
        "live" => "Windows volume query",
        "events" => "Windows event log",
        "guard" => "Copy Guardian",
        "history" => "history.jsonl",
        _ => "an input",
    }
}

/// What an input that was not read leaves unchecked.
fn source_leaves(name: &str, event_hours: u32) -> String {
    match name {
        "inventory" => "No drive is known.".to_string(),
        "live" => "Which drives are connected is unknown.".to_string(),
        "events" => format!("Storage trouble in the last {event_hours} h is unknown."),
        "guard" => "Backup status is unknown.".to_string(),
        "history" => "No earlier readings are available for trends.".to_string(),
        _ => String::new(),
    }
}

pub fn source_unreadable(name: &str, detail: &str, event_hours: u32) -> String {
    let leaves = source_leaves(name, event_hours);
    let tail = if leaves.is_empty() { String::new() } else { format!(" {leaves}") };
    format!("{}: not read ({detail}).{tail}", source_label(name))
}

pub fn source_skipped(name: &str, detail: &str) -> String {
    format!("{}: {detail}.", source_label(name))
}

pub fn source_warning(name: &str, warning: &str) -> String {
    format!("{}: {warning}", source_label(name))
}

pub fn smart_health(health: &str, read_at: &str) -> String {
    let read_at = if read_at.is_empty() { "an undated reading" } else { read_at };
    format!("SMART overall health: {health} (drive self-assessment, read {read_at}).")
}

pub fn smart_unrecognised(summary: &str) -> String {
    format!("SMART counters not checked: summary not recognised ({summary:?}).")
}

pub fn smart_date_unusable(date: &str) -> String {
    format!("SMART read date missing or unreadable (value {date:?}); age unknown.")
}

pub fn over_guardrail(used_percent: f64, used_gb: Option<f64>, total_gb: f64, free_gb: Option<f64>, limit: f64) -> String {
    let mut parts = Vec::new();
    if let Some(u) = used_gb {
        parts.push(format!("{u:.0} of {total_gb:.0} GB"));
    }
    if let Some(f) = free_gb {
        parts.push(format!("{f:.0} GB free"));
    }
    parts.push(format!("guardrail {limit:.0}%"));
    format!("Space used: {used_percent:.0}% ({}).", parts.join("; "))
}

pub fn windows_health(letter: &str, health: &str) -> String {
    format!("Windows volume health: {}: is {health} (read now).", letter.to_uppercase())
}

pub fn expected_online_missing(last_smart: &str) -> String {
    if last_smart.is_empty() {
        "Expected online. Not connected.".to_string()
    } else {
        format!("Expected online. Not connected; last SMART reading {last_smart}.")
    }
}

pub fn different_disk(at: &str, why: &str) -> String {
    format!("{at} belongs to another disk ({why}). This drive is counted as not connected.")
}

pub fn duplicate_claim(letter: &str, entries: usize) -> String {
    format!("{letter}: is claimed by {entries} inventory entries.")
}

pub fn storage_trouble(hours: u32, list: &str) -> String {
    format!("Windows storage events, last {hours} h: {list}.")
}

pub fn protection_short(n: usize, names: &str) -> String {
    format!("Copy Guardian: {n} {} below target: {names}.", if n == 1 { "set" } else { "sets" })
}

pub fn smart_missing() -> String {
    "SMART: never read for this drive.".to_string()
}

pub fn smart_stale(read_at: &str, age_hours: f64, limit_days: f64) -> String {
    format!("SMART last read {read_at} ({} ago; limit {limit_days:.0} d).", age(age_hours))
}

pub fn bad_blocks(key: &str, n: i64) -> String {
    format!("{}: {n}.", counter_name(key))
}

pub fn counter_rose(key: &str, was: i64, now: i64, since: &str) -> String {
    let since = if since.is_empty() { "the last reading" } else { since };
    format!("{}: {was} to {now} since {since}.", counter_name(key))
}

pub fn spare_low(spare: i64) -> String {
    format!("Available spare: {spare}% (failing below 10%).")
}

pub fn life_used(life: i64) -> String {
    format!("Rated life used: {life}% (warn at 90%, failing at 100%).")
}

pub fn temperature(t: i64, read_at: &str, limit: f64) -> String {
    let read_at = if read_at.is_empty() { "an undated reading" } else { read_at };
    format!("Temperature: {t} C (reading of {read_at}; warn at {limit:.0} C).")
}

pub fn expected_offline_present() -> String {
    "Expected offline between backups. Connected now.".to_string()
}

pub fn no_trend(previous_date: &str, hours_now: Option<i64>) -> String {
    let when = if previous_date.is_empty() { "undated" } else { previous_date };
    let now = hours_now.map(|h| format!(" ({h} h)")).unwrap_or_default();
    format!("No trend: the previous reading ({when}) has power-on hours that do not fit this drive{now}. Ignored.")
}

pub fn unknown_drive(name: &str, letter: &str, size_gb: Option<f64>, bus: &str) -> String {
    let mut parts = vec![format!("{letter}:")];
    if let Some(s) = size_gb {
        parts.push(format!("{s:.0} GB"));
    }
    if !bus.is_empty() {
        parts.push(bus.to_string());
    }
    format!("Not in the drive inventory: {name} ({}).", parts.join(", "))
}

pub fn protection_empty() -> String {
    "Copy Guardian: 0 protected sets registered; nothing is being checked.".to_string()
}

pub fn offline_left_on(hours: f64, limit_hours: f64) -> String {
    format!("Switched on for {hours:.0} h (limit {limit_hours:.0} h); expected offline between backups.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_string_is_pinned() {
        assert_eq!(smart_missing(), "SMART: never read for this drive.");
        assert_eq!(smart_stale("2026-10-15 09:12", 288.0, 7.0), "SMART last read 2026-10-15 09:12 (12 d ago; limit 7 d).");
        assert_eq!(bad_blocks("realloc", 8), "Reallocated sectors: 8.");
        assert_eq!(bad_blocks("runtime_bad_blocks", 2), "Runtime bad blocks: 2.");
        assert_eq!(counter_rose("realloc", 0, 8, "2026-10-20 09:12"), "Reallocated sectors: 0 to 8 since 2026-10-20 09:12.");
        assert_eq!(counter_rose("crc", 3, 41, ""), "Interface CRC errors: 3 to 41 since the last reading.");
        assert_eq!(spare_low(8), "Available spare: 8% (failing below 10%).");
        assert_eq!(life_used(93), "Rated life used: 93% (warn at 90%, failing at 100%).");
        assert_eq!(temperature(61, "2026-10-21 06:10", 55.0), "Temperature: 61 C (reading of 2026-10-21 06:10; warn at 55 C).");
        assert_eq!(temperature(61, "", 55.0), "Temperature: 61 C (reading of an undated reading; warn at 55 C).");
        assert_eq!(expected_offline_present(), "Expected offline between backups. Connected now.");
        assert_eq!(
            no_trend("2026-10-12 08:00", Some(16512)),
            "No trend: the previous reading (2026-10-12 08:00) has power-on hours that do not fit this drive (16512 h). Ignored."
        );
        assert_eq!(no_trend("", None), "No trend: the previous reading (undated) has power-on hours that do not fit this drive. Ignored.");
        assert_eq!(unknown_drive("Data", "H", Some(1863.0), "USB"), "Not in the drive inventory: Data (H:, 1863 GB, USB).");
        assert_eq!(unknown_drive("H:", "H", None, ""), "Not in the drive inventory: H: (H:).");
        assert_eq!(protection_empty(), "Copy Guardian: 0 protected sets registered; nothing is being checked.");
        assert_eq!(offline_left_on(30.0, 24.0), "Switched on for 30 h (limit 24 h); expected offline between backups.");
        assert_eq!(
            source_unreadable("events", "the log could not be queried", 24),
            "Windows event log: not read (the log could not be queried). Storage trouble in the last 24 h is unknown."
        );
        assert_eq!(source_unreadable("guard", "no sets.json", 24), "Copy Guardian: not read (no sets.json). Backup status is unknown.");
        assert_eq!(source_unreadable("inventory", "missing", 24), "The drive inventory: not read (missing). No drive is known.");
        assert_eq!(source_unreadable("live", "x", 24), "Windows volume query: not read (x). Which drives are connected is unknown.");
        assert_eq!(source_unreadable("history", "x", 24), "history.jsonl: not read (x). No earlier readings are available for trends.");
        assert_eq!(source_unreadable("other", "x", 24), "an input: not read (x).");
        assert_eq!(source_skipped("live", "skipped (--no-live)"), "Windows volume query: skipped (--no-live).");
        assert_eq!(source_warning("history", "1 line could not be read"), "history.jsonl: 1 line could not be read");
        assert_eq!(smart_health("FAILED", "2026-10-27 09:12"), "SMART overall health: FAILED (drive self-assessment, read 2026-10-27 09:12).");
        assert_eq!(smart_unrecognised("ID#5 0"), "SMART counters not checked: summary not recognised (\"ID#5 0\").");
        assert_eq!(smart_date_unusable("n/a"), "SMART read date missing or unreadable (value \"n/a\"); age unknown.");
        assert_eq!(over_guardrail(87.0, Some(812.0), 931.0, Some(119.0), 80.0), "Space used: 87% (812 of 931 GB; 119 GB free; guardrail 80%).");
        assert_eq!(over_guardrail(87.0, None, 0.0, None, 80.0), "Space used: 87% (guardrail 80%).");
        assert_eq!(windows_health("r", "Warning"), "Windows volume health: R: is Warning (read now).");
        assert_eq!(expected_online_missing("2026-10-26 22:40"), "Expected online. Not connected; last SMART reading 2026-10-26 22:40.");
        assert_eq!(expected_online_missing(""), "Expected online. Not connected.");
        assert_eq!(different_disk("L:/E:", "it is a X"), "L:/E: belongs to another disk (it is a X). This drive is counted as not connected.");
        assert_eq!(duplicate_claim("E", 2), "E: is claimed by 2 inventory entries.");
        assert_eq!(storage_trouble(24, "disk 153 x2, Ntfs 55 x1"), "Windows storage events, last 24 h: disk 153 x2, Ntfs 55 x1.");
        assert_eq!(protection_short(1, "Taxes"), "Copy Guardian: 1 set below target: Taxes.");
        assert_eq!(protection_short(2, "Taxes, Photos"), "Copy Guardian: 2 sets below target: Taxes, Photos.");
    }

    #[test]
    fn counter_names_are_display_names_and_an_unknown_key_is_spaced() {
        assert_eq!(counter_name("media_errors"), "Media errors");
        assert_eq!(
            (counter_name("temp"), counter_name("hours"), counter_name("spare"), counter_name("used")),
            ("Temperature".to_string(), "Power-on hours".to_string(), "Available spare".to_string(), "Rated life used".to_string())
        );
        assert_eq!(counter_name("some_new_counter"), "Some new counter");
        assert_eq!(counter_name(""), "");
    }

    #[test]
    fn ages_switch_to_days_after_two_days() {
        assert_eq!((age(4.0), age(47.9), age(48.0), age(300.0)), ("4 h".to_string(), "48 h".to_string(), "2 d".to_string(), "12 d".to_string()));
    }

    /// The words of coaching and guessing are banned in every line this module writes (the user dislikes being told what to do by a status line).
    #[test]
    fn no_line_coaches_or_guesses() {
        let lines = [
            smart_missing(),
            smart_stale("2026-10-15 09:12", 288.0, 7.0),
            bad_blocks("realloc", 8),
            counter_rose("crc", 3, 41, "2026-10-20"),
            spare_low(8),
            life_used(93),
            temperature(61, "2026-10-21 06:10", 55.0),
            expected_offline_present(),
            no_trend("2026-10-12", Some(5)),
            unknown_drive("Data", "H", Some(1863.0), "USB"),
            protection_empty(),
            offline_left_on(30.0, 24.0),
            source_unreadable("events", "the log could not be queried", 24),
            source_skipped("live", "skipped (--no-live)"),
            source_warning("history", "1 line could not be read"),
            smart_health("FAILED", "2026-10-27 09:12"),
            smart_unrecognised("ID#5 0"),
            smart_date_unusable("n/a"),
            over_guardrail(87.0, Some(812.0), 931.0, Some(119.0), 80.0),
            windows_health("r", "Warning"),
            expected_online_missing("2026-10-26 22:40"),
            different_disk("L:/E:", "it is a \"SanDisk Ultra\", not a \"ST2000DM\""),
            duplicate_claim("E", 2),
            storage_trouble(24, "disk 153 x2"),
            protection_short(2, "Taxes, Photos"),
        ];
        let banned = [
            "should",
            "please",
            "consider",
            "make sure",
            "you",
            "might",
            "maybe",
            "probably",
            "simply",
            "just",
            "back up",
            "replace",
            "run ",
            "eject",
            "switch it",
            "wearing out",
            "?",
        ];
        for line in &lines {
            let low = line.to_lowercase();
            for word in banned {
                assert!(!low.contains(word), "`{line}` contains `{word}`");
            }
        }
    }
}
