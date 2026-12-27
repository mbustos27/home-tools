//! What needs a look, in one list, and whether the fleet may be called fine. `alerts` stays what it was (what interrupts); this is the complete account: every finding that is not plain
//! information, every input that was not read, and the standing conditions that are listed but do not change the verdict.
use crate::types::{Alert, Code, Drive, Sources};

pub const ATTENTION: &str = "ATTENTION";
pub const UNKNOWN: &str = "UNKNOWN";
pub const OK: &str = "OK";

/// Listed, but not a reason to interrupt and not a reason to withhold "OK": a bad-block count that has not moved (a drive with no earlier reading to compare with cannot say so: that is
/// "could not tell"), a drive over its guardrail.
const STANDING: [Code; 2] = [Code::BadBlocks, Code::OverGuardrail];
/// Findings that mean "could not tell", not "measured a problem".
const COULD_NOT_TELL: [Code; 9] = [
    Code::SmartMissing,
    Code::SmartUnrecognised,
    Code::SmartDateUnusable,
    Code::SmartStale,
    Code::PreviousReadingIgnored,
    Code::DriveUnknown,
    Code::LiveEmpty,
    Code::NoDrives,
    Code::DropHistoryUnavailable,
];

#[derive(Debug, Clone, Copy, serde::Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "kebab-case")]
pub enum Severity {
    Fail,
    Alert,
    Warn,
    Unknown,
    Standing,
}

#[derive(Debug, Clone, serde::Serialize, PartialEq)]
pub struct Item {
    pub severity: Severity,
    pub code: Code,
    pub subject: String,
    pub drive: String,
    #[serde(rename = "driveId")]
    pub drive_id: String,
    pub text: String,
    /// Ids of the `nextSteps` that address this entry; empty means there is nothing to run.
    pub steps: Vec<String>,
    /// Four characters a person types to acknowledge it (`jbod ack a3f9`); the same finding keeps the same id.
    pub id: String,
}

impl Item {
    fn key(&self) -> (Code, &str, &str) {
        (self.code, self.subject.as_str(), self.drive_id.as_str())
    }
}

#[derive(Debug, Clone, serde::Serialize, PartialEq)]
pub struct NotChecked {
    pub what: String,
    pub why: String,
}

#[derive(Debug, Clone, serde::Serialize, PartialEq)]
pub struct Coverage {
    pub checked: Vec<String>,
    #[serde(rename = "notChecked")]
    pub not_checked: Vec<NotChecked>,
}

#[derive(Debug, Clone, serde::Serialize, PartialEq)]
pub struct Freshness {
    #[serde(rename = "inventoryAgeHours")]
    pub inventory_age_hours: Option<f64>,
    /// The oldest SMART reading among connected drives that have one.
    #[serde(rename = "oldestSmartAgeHours")]
    pub oldest_smart_age_hours: Option<f64>,
}

#[derive(Debug, Clone, serde::Serialize, PartialEq)]
pub struct Summary {
    /// ATTENTION when anything failed, alerted or warned; UNKNOWN when nothing did but something could not be read or told; OK otherwise. Standing conditions do not change it.
    pub verdict: String,
    #[serde(rename = "needsAttention")]
    pub needs_attention: Vec<Item>,
    /// True only for OK: the one question a caller asks before writing "everything is fine".
    #[serde(rename = "canStateOk")]
    pub can_state_ok: bool,
    #[serde(rename = "okBlockedBy")]
    pub ok_blocked_by: Vec<String>,
    pub coverage: Coverage,
    pub unknowns: Vec<Item>,
    pub freshness: Freshness,
    #[serde(rename = "nextSteps")]
    pub next_steps: Vec<crate::steps::NextStep>,
}

fn severity_of(level: &str, code: Code) -> Option<Severity> {
    if COULD_NOT_TELL.contains(&code) {
        return Some(Severity::Unknown);
    }
    if STANDING.contains(&code) {
        return Some(Severity::Standing);
    }
    match level {
        "fail" => Some(Severity::Fail),
        "alert" => Some(Severity::Alert),
        "warn" => Some(Severity::Warn),
        _ => None,
    }
}

/// `live_rows` is how many volumes Windows reported: none at all means the query returned nothing, not that nothing is connected (the PC always has its system drive).
pub fn summarize(drives: &[Drive], alerts: &[Alert], sources: &Sources, live_rows: usize) -> Summary {
    let mut items: Vec<Item> = Vec::new();
    let general = |code: Code, text: &str| Item {
        severity: Severity::Unknown,
        code,
        subject: String::new(),
        drive: String::new(),
        drive_id: String::new(),
        text: text.to_string(),
        steps: Vec::new(),
        id: String::new(),
    };
    if drives.is_empty() && sources.inventory.ok {
        items.push(general(Code::NoDrives, "no drives are known: the inventory lists none and Windows shows no volume"));
    }
    if sources.live.ok && live_rows == 0 {
        items.push(general(Code::LiveEmpty, "Windows returned no volumes, so nothing could be confirmed as connected"));
    }
    for d in drives {
        for f in &d.findings {
            // without an earlier reading a bad-block count cannot be called steady
            let severity = if f.code == Code::BadBlocks && d.previous.summary.is_empty() { Some(Severity::Unknown) } else { severity_of(&f.level, f.code) };
            if let Some(severity) = severity {
                items.push(Item {
                    severity,
                    code: f.code,
                    subject: f.subject.clone(),
                    drive: d.name.clone(),
                    drive_id: d.identity.clone(),
                    text: f.text.clone(),
                    steps: Vec::new(),
                    id: String::new(),
                });
            }
        }
    }
    // what alerts says is part of the account, wherever it came from (storage trouble, Copy Guardian, an unreadable input)
    for a in alerts {
        let item = Item {
            severity: severity_of(&a.level, a.code).unwrap_or(Severity::Warn),
            code: a.code,
            subject: a.subject.clone(),
            drive: a.drive.clone(),
            drive_id: a.drive_id.clone(),
            text: a.text.clone(),
            steps: Vec::new(),
            id: String::new(),
        };
        if !items.iter().any(|i| i.key() == item.key()) {
            items.push(item);
        }
    }
    let named =
        [("inventory", &sources.inventory), ("live", &sources.live), ("events", &sources.events), ("guard", &sources.guard), ("history", &sources.history)];
    let (mut checked, mut not_checked) = (Vec::new(), Vec::new());
    for (name, info) in named {
        if info.is_skipped() {
            items.push(Item {
                severity: Severity::Unknown,
                code: Code::SourceSkipped,
                subject: name.to_string(),
                drive: String::new(),
                drive_id: String::new(),
                text: crate::messages::source_skipped(name, &info.detail),
                steps: Vec::new(),
                id: String::new(),
            });
        }
        if info.ok {
            checked.push(name.to_string());
        } else {
            not_checked.push(NotChecked { what: name.to_string(), why: info.detail.clone() });
        }
    }
    for d in drives.iter().filter(|d| d.connected) {
        if let Some(f) = d.findings.iter().find(|f| matches!(f.code, Code::SmartMissing | Code::SmartUnrecognised | Code::SmartDateUnusable)) {
            not_checked.push(NotChecked { what: format!("smart: {}", d.name), why: f.text.clone() });
        }
    }
    items.sort_by_key(|i| i.severity);
    for i in &mut items {
        i.id = crate::notify::short_id(&crate::notify::key_of(i.code, &i.drive_id, &i.subject));
        // a standing condition asks for nothing: it is listed, not assigned a command
        i.steps =
            if i.severity == Severity::Standing { Vec::new() } else { crate::steps::steps_for(i.code, &i.subject).iter().map(|s| s.id.to_string()).collect() };
    }
    let next_steps = crate::steps::collect(items.iter().filter(|i| i.severity != Severity::Standing).map(|i| (i.code, i.subject.as_str())));

    let blocks = |i: &&Item| i.severity != Severity::Standing;
    let verdict = if items.iter().any(|i| matches!(i.severity, Severity::Fail | Severity::Alert | Severity::Warn)) {
        ATTENTION
    } else if items.iter().any(|i| i.severity == Severity::Unknown) {
        UNKNOWN
    } else {
        OK
    };
    let ok_blocked_by = items
        .iter()
        .filter(blocks)
        .map(|i| {
            let mut s = i.code_name();
            if !i.subject.is_empty() {
                s.push(':');
                s.push_str(&i.subject);
            }
            if !i.drive.is_empty() {
                s.push_str(&format!(" ({})", i.drive));
            }
            s
        })
        .collect();
    let unknowns = items.iter().filter(|i| i.severity == Severity::Unknown).cloned().collect();
    let oldest = drives.iter().filter(|d| d.connected).filter_map(|d| d.smart.age_hours).fold(None, |m: Option<f64>, a| Some(m.map_or(a, |x| x.max(a))));
    Summary {
        verdict: verdict.to_string(),
        can_state_ok: verdict == OK,
        needs_attention: items,
        ok_blocked_by,
        coverage: Coverage { checked, not_checked },
        unknowns,
        freshness: Freshness { inventory_age_hours: sources.inventory.age_hours, oldest_smart_age_hours: oldest },
        next_steps,
    }
}

impl Item {
    fn code_name(&self) -> String {
        serde_json::to_value(self.code).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
    }
}
