//! iCalendar export (RFC 5545). Times are written as floating local time (no zone), so a 3:30 PM visit opens at 3:30 PM in whatever
//! calendar app reads it on this PC. Each event carries a reminder 1 hour before.
use crate::{Appt, end};
use jiff::civil::DateTime;

fn dt(d: DateTime) -> String {
    d.strftime("%Y%m%dT%H%M%S").to_string()
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace(';', "\\;").replace(',', "\\,").replace("\r\n", "\\n").replace('\n', "\\n")
}

/// Lines longer than 75 bytes continue on the next line after a space, split on character boundaries.
fn fold(line: &str, out: &mut String) {
    let mut width = 0;
    for c in line.chars() {
        if width + c.len_utf8() > 75 {
            out.push_str("\r\n ");
            width = 1;
        }
        out.push(c);
        width += c.len_utf8();
    }
    out.push_str("\r\n");
}

/// `now_utc` is the export time (DTSTAMP), as `YYYYMMDDTHHMMSSZ`.
pub fn export(appts: &[Appt], now_utc: &str) -> String {
    let mut out = String::new();
    for l in ["BEGIN:VCALENDAR", "VERSION:2.0", "PRODID:-//health-suite//hs-appts 0.1//EN", "CALSCALE:GREGORIAN"] {
        fold(l, &mut out);
    }
    for a in appts {
        let d = &a.details;
        let mut lines = vec![
            "BEGIN:VEVENT".to_string(),
            format!("UID:hs-appt-{}@health-suite.local", a.id),
            format!("DTSTAMP:{now_utc}"),
            format!("DTSTART:{}", dt(a.start)),
            format!("DTEND:{}", dt(end(a))),
            format!("SUMMARY:{}", escape(&d.what)),
        ];
        if !d.place.is_empty() {
            lines.push(format!("LOCATION:{}", escape(&d.place)));
        }
        if !d.notes.is_empty() {
            lines.push(format!("DESCRIPTION:{}", escape(&d.notes)));
        }
        lines.extend(["BEGIN:VALARM".into(), "ACTION:DISPLAY".into(), format!("DESCRIPTION:{}", escape(&d.what)), "TRIGGER:-PT1H".into()]);
        lines.extend(["END:VALARM".into(), "END:VEVENT".into()]);
        for l in &lines {
            fold(l, &mut out);
        }
    }
    fold("END:VCALENDAR", &mut out);
    out
}
