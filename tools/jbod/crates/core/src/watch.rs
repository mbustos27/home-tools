//! watch: the quiet check meant for a schedule. It raises what is worth interrupting for: a missing expected-online drive, trouble Windows logged, a rising counter, a protected set
//! that needs attention, a stale SMART reading, a source that cannot be read, a Windows health warning, a high temperature, and an offline-expected drive left switched on too long.
//! A connected inventory drive whose reading could not be checked (an unknown SMART format, no reading yet) and a letter taken by a different disk are issues too: "could not check" must reach the
//! scheduled check (finding 3). Standing conditions (a drive over its guardrail, a small old bad-block count) stay in `status` so watch does not exit 1 every day. That list is the contract (finding 10).
use std::collections::BTreeMap;

use serde::Serialize;

use crate::attention::Severity;
use crate::types::{Alert, Code, Config, Drive, Fleet};

/// What watch remembers between runs: when each offline-expected drive was first seen switched on (seconds on any consistent clock).
pub type OnSince = BTreeMap<String, f64>;

/// How long a drive expected offline has been switched on, from the first scheduled run that saw it so.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct OfflineStay {
    pub id: String,
    pub hours: f64,
    #[serde(rename = "maxHours")]
    pub max_hours: f64,
}

/// The stays `check` measures, for a window to show. A drive no scheduled run has seen switched on yet has no start on record and is not listed: nothing here guesses one.
pub fn offline_stays(fleet: &Fleet, cfg: &Config, now: f64, on_since: &OnSince) -> Vec<OfflineStay> {
    fleet
        .drives
        .iter()
        .filter(|d| d.expected == "offline" && d.connected)
        .filter_map(|d| {
            let first = on_since.get(&format!("{}|{}", d.serial, d.name))?;
            Some(OfflineStay { id: d.identity.clone(), hours: ((now - first) / 3600.0).max(0.0), max_hours: cfg.offline_max_hours })
        })
        .collect()
}

fn issue(d: &Drive, code: Code, subject: &str, text: String) -> Alert {
    Alert { level: "warn".to_string(), code, subject: subject.to_string(), drive: d.name.clone(), drive_id: d.identity.clone(), text }
}

/// What the account lists for a drive that `watch` does not repeat as an issue: a previous reading that belongs to another drive is a note about missing trend, not a condition to interrupt
/// for every run.
const NOT_WATCHED: [Code; 1] = [Code::PreviousReadingIgnored];

pub fn check(fleet: &Fleet, cfg: &Config, now: f64, previous: &OnSince) -> (Vec<Alert>, OnSince) {
    let mut on_since = previous.clone();
    let mut issues = fleet.alerts.clone();
    for d in &fleet.drives {
        // everything the account lists as a warning or as "could not tell" for this drive (standing conditions stay in `status`); fail and alert are already in `fleet.alerts`
        for i in fleet.summary.needs_attention.iter().filter(|i| {
            i.drive_id == d.identity
                && i.drive == d.name
                && matches!(i.severity, Severity::Warn | Severity::Unknown)
                && !NOT_WATCHED.contains(&i.code)
                // a finding that is already an alert (the drop findings are both) is listed once
                && !fleet.alerts.iter().any(|a| a.code == i.code && a.subject == i.subject && a.drive_id == i.drive_id)
        }) {
            // the entry keeps its own code and wording, so the id `status` shows for it is the id `watch` shows (an acknowledgement is typed against one of them)
            issues.push(issue(d, i.code, &i.subject, i.text.clone()));
        }
        let key = format!("{}|{}", d.serial, d.name);
        if d.expected == "offline" && d.connected {
            let first = *on_since.entry(key).or_insert(now);
            let hours = (now - first) / 3600.0;
            if hours > cfg.offline_max_hours {
                issues.push(issue(d, Code::OfflineLeftOn, "", crate::messages::offline_left_on(hours, cfg.offline_max_hours)));
            }
        } else {
            on_since.remove(&key);
        }
    }
    // what is wrong with the whole picture and belongs to no drive: Windows returned no volumes, or no drive is known at all
    for i in fleet.summary.needs_attention.iter().filter(|i| i.drive_id.is_empty() && matches!(i.code, Code::LiveEmpty | Code::NoDrives)) {
        issues.push(Alert::general("warn", i.code, &i.subject, i.text.clone()));
    }
    (issues, on_since)
}
