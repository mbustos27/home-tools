//! The human-readable views. Pure functions from data to text, so they are tested without a console.
use jbod_core::attention::{OK, Severity, UNKNOWN};
use jbod_core::capacity::Row;
use jbod_core::notify::{Ack, Acks, Issue};
use jbod_core::types::{Alert, Drive, Fleet, HistoryRecord};
use std::collections::BTreeMap;
use std::fmt::Write;

fn mark(level: &str) -> &'static str {
    match level {
        "info" => " ",
        "fail" | "alert" => "X",
        _ => "!",
    }
}

pub fn fmt_age(h: Option<f64>) -> String {
    match h {
        None => "?".to_string(),
        Some(h) if h < 48.0 => format!("{h:.0}h"),
        Some(h) => format!("{:.0}d", h / 24.0),
    }
}

pub fn gb(v: Option<f64>) -> String {
    v.map(|v| format!("{v:.0} GB")).unwrap_or_else(|| "?".to_string())
}

fn clip(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn letters(d: &Drive) -> String {
    if d.letters.is_empty() { "-".to_string() } else { d.letters.join("/") }
}

/// The four characters a person types to acknowledge a finding.
fn id_of(a: &Alert) -> String {
    jbod_core::notify::short_id(&jbod_core::notify::key_of(a.code, &a.drive_id, &a.subject))
}

pub fn issue_lines(alerts: &[Alert]) -> String {
    alerts
        .iter()
        .map(|a| format!("  [{}] {} {}{}\n", id_of(a), mark(&a.level), if a.drive.is_empty() { String::new() } else { format!("{}: ", a.drive) }, a.text))
        .collect()
}

/// The acknowledgements and snoozes in force, with what they cover and when they lapse.
pub fn acks_list(acks: &Acks, now: i64) -> String {
    let mut o = String::new();
    let live: Vec<&Ack> = acks.acks.iter().filter(|a| now < a.expires_at_epoch).collect();
    if !live.is_empty() {
        let _ = writeln!(o, "Acknowledgements (they stay listed in status and still count in the verdict):");
        for a in &live {
            let reopens = a.value_at_ack.map(|v| format!("; reopens above {v}")).unwrap_or_default();
            let note = if a.note.is_empty() { String::new() } else { format!(" - {}", a.note) };
            let _ = writeln!(o, "  [{}] {} (until {}{reopens}){note}", a.id, a.text, a.expires_at);
        }
    }
    let snoozes: Vec<_> = acks.snoozes.iter().filter(|s| now < s.until_epoch).collect();
    if !snoozes.is_empty() {
        let _ = writeln!(o, "Snoozes (a failure or an alert is never covered):");
        for s in &snoozes {
            let what = match s.scope.as_str() {
                "all" => "everything".to_string(),
                "drive" => format!("drive {}", s.drive),
                _ => format!("findings of kind {}", s.kind),
            };
            let note = if s.note.is_empty() { String::new() } else { format!(" - {}", s.note) };
            let _ = writeln!(o, "  {what} until {}{note}", s.until);
        }
    }
    if live.is_empty() && snoozes.is_empty() {
        o.push_str("No acknowledgements or snoozes in force.\n");
    }
    o
}

fn code_name(code: jbod_core::types::Code) -> String {
    kebab(code)
}

/// The kebab-case name serde gives an enum value, which is also what the JSON says.
fn kebab(v: impl serde::Serialize) -> String {
    serde_json::to_value(v).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

/// What a read-only view must say before its table when an input it depends on was not read, so a view of "nothing" is not mistaken for a view of a clean fleet.
pub fn caveats(fleet: &Fleet, depends_on: &[&str]) -> String {
    use jbod_core::types::{Code, SourceState};
    let mut o = String::new();
    let named =
        [("inventory", &fleet.sources.inventory), ("live", &fleet.sources.live), ("events", &fleet.sources.events), ("history", &fleet.sources.history)];
    for (name, info) in named.into_iter().filter(|(n, _)| depends_on.contains(n)) {
        if info.state == SourceState::Unreadable {
            let _ = writeln!(o, "Note: {name} could not be read ({}). This view may be incomplete.", info.detail);
        }
    }
    for a in fleet.alerts.iter().filter(|a| a.code == Code::ConfigDamaged) {
        let _ = writeln!(o, "Note: {} Default settings were used for this view.", a.text);
    }
    o
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The closing line of a view. It is built from the verdict and from what was read, so it cannot say "all clear" while an input was not read or a drive needs a look.
pub fn verdict_line(fleet: &Fleet) -> String {
    let sm = &fleet.summary;
    let named = [
        ("inventory", &fleet.sources.inventory),
        ("live", &fleet.sources.live),
        ("events", &fleet.sources.events),
        ("guard", &fleet.sources.guard),
        ("history", &fleet.sources.history),
    ];
    let unread: Vec<&str> = named.iter().filter(|(_, i)| !i.ok).map(|(n, _)| *n).collect();
    let coverage = if unread.is_empty() {
        format!("{} of {} sources read", named.len(), named.len())
    } else {
        format!("{} of {} sources not read ({})", unread.len(), named.len(), unread.join(", "))
    };
    let distinct = |wanted: &dyn Fn(Severity) -> bool| {
        let mut ids: Vec<(&str, &str)> =
            sm.needs_attention.iter().filter(|i| wanted(i.severity) && !i.drive_id.is_empty()).map(|i| (i.drive_id.as_str(), i.drive.as_str())).collect();
        ids.sort();
        ids.dedup();
        ids.len()
    };
    // a reading older than the limit is named with its age wherever the verdict is not OK, so "STALE" never hides behind a count of things
    let stale: Vec<f64> = fleet.drives.iter().filter(|d| d.connected && d.smart.stale).filter_map(|d| d.smart.age_hours).collect();
    let stale_note = if stale.is_empty() {
        String::new()
    } else {
        format!(
            "; {} with a STALE SMART reading, oldest {}",
            plural(stale.len(), "drive", "drives"),
            fmt_age(stale.iter().copied().fold(None, |m: Option<f64>, a| Some(m.map_or(a, |x| x.max(a)))))
        )
    };
    match sm.verdict.as_str() {
        OK => {
            let ok_drives = fleet.drives.iter().filter(|d| d.connected && d.verdict == "OK").count();
            let connected = fleet.drives.iter().filter(|d| d.connected).count();
            let oldest = sm.freshness.oldest_smart_age_hours.map(|h| format!("; oldest SMART reading {}", fmt_age(Some(h)))).unwrap_or_default();
            let standing: Vec<String> = sm
                .needs_attention
                .iter()
                .filter(|i| i.severity == Severity::Standing)
                .map(|i| format!("{}{}", code_name(i.code), if i.drive.is_empty() { String::new() } else { format!(": {}", i.drive) }))
                .collect();
            if standing.is_empty() {
                format!("Verdict: OK. {} OK; {coverage}{oldest}.", plural(ok_drives, "drive", "drives"))
            } else {
                // a drive can be OK overall and still carry a condition that is listed but does not change the verdict: say both, so the line never contradicts the table above it
                format!(
                    "Verdict: OK. {} connected: {ok_drives} OK, {} with a standing condition ({}); {coverage}{oldest}.",
                    plural(connected, "drive", "drives"),
                    standing.len(),
                    standing.join(", ")
                )
            }
        }
        UNKNOWN => format!(
            "Verdict: UNKNOWN. Nothing failed, but {} could not be checked ({}){stale_note}; {coverage}.",
            plural(sm.unknowns.len(), "thing", "things"),
            sm.ok_blocked_by.join(", ")
        ),
        _ => {
            let drives = distinct(&|v| matches!(v, Severity::Fail | Severity::Alert | Severity::Warn));
            let others =
                sm.needs_attention.iter().filter(|i| i.drive_id.is_empty() && matches!(i.severity, Severity::Fail | Severity::Alert | Severity::Warn)).count();
            let mut parts = Vec::new();
            if drives > 0 {
                parts.push(format!("{} {} attention", plural(drives, "drive", "drives"), if drives == 1 { "needs" } else { "need" }));
            }
            if others > 0 {
                parts.push(format!("{} not tied to one drive", plural(others, "item", "items")));
            }
            let unknown_drives = distinct(&|v| v == Severity::Unknown);
            if unknown_drives > 0 {
                parts.push(format!("{} could not be judged", plural(unknown_drives, "drive", "drives")));
            }
            if !stale_note.is_empty() {
                parts.push(stale_note.trim_start_matches("; ").to_string());
            }
            parts.push(coverage);
            format!("Verdict: ATTENTION. {}.", parts.join("; "))
        }
    }
}

/// About eight lines, every fact with its age: what the fleet is, what was read, what needs a look.
pub fn brief(fleet: &Fleet) -> String {
    let mut o = String::new();
    let _ = writeln!(o, "JBOD {}  {}", fleet.generated_at.replace('T', " "), verdict_line(fleet));
    let s = &fleet.sources;
    let read = |name: &str, i: &jbod_core::types::SourceInfo| {
        if i.ok {
            Some(match i.age_hours {
                Some(h) => format!("{name} ({} old)", fmt_age(Some(h))),
                None => name.to_string(),
            })
        } else {
            None
        }
    };
    let read_list: Vec<String> =
        [read("inventory", &s.inventory), read("live", &s.live), read("events", &s.events), read("guard", &s.guard), read("history", &s.history)]
            .into_iter()
            .flatten()
            .collect();
    let _ = writeln!(o, "Read: {}", if read_list.is_empty() { "nothing".to_string() } else { read_list.join(", ") });
    for n in &fleet.summary.coverage.not_checked {
        let _ = writeln!(o, "Not read: {}: {}", n.what, n.why);
    }
    let connected = fleet.drives.iter().filter(|d| d.connected).count();
    let _ = writeln!(
        o,
        "Drives: {} connected, {} not connected{}",
        connected,
        fleet.drives.len() - connected,
        fleet.summary.freshness.oldest_smart_age_hours.map(|h| format!("; oldest SMART reading {}", fmt_age(Some(h)))).unwrap_or_default()
    );
    for i in fleet.summary.needs_attention.iter().filter(|i| i.severity != Severity::Standing).take(5) {
        let _ = writeln!(
            o,
            "  {} {}{}",
            if matches!(i.severity, Severity::Fail | Severity::Alert) { "X" } else { "!" },
            if i.drive.is_empty() { String::new() } else { format!("{}: ", i.drive) },
            i.text
        );
    }
    for i in fleet.summary.needs_attention.iter().filter(|i| i.severity == Severity::Standing).take(3) {
        let _ = writeln!(
            o,
            "  . {}{} (standing: listed, does not change the verdict)",
            if i.drive.is_empty() { String::new() } else { format!("{}: ", i.drive) },
            i.text
        );
    }
    let hidden = fleet.summary.needs_attention.iter().filter(|i| i.severity != Severity::Standing).count().saturating_sub(5);
    if hidden > 0 {
        let _ = writeln!(o, "  and {hidden} more: jbod status");
    }
    for l in drop_summary(&fleet.drops).into_iter().take(2) {
        let _ = writeln!(o, "{l}");
    }
    if fleet.protection.ok {
        let _ =
            writeln!(o, "Protection (Copy Guardian): {} set(s), {} need attention", fleet.protection.sets.len(), fleet.protection.needs_attention.unwrap_or(0));
    }
    o
}

/// When the scheduled check last ran, and when it last read every input.
pub fn last_check_line(fleet: &Fleet) -> String {
    match &fleet.last_check {
        None => "Scheduled check: none yet (jbod watch has not run).".to_string(),
        Some(c) => {
            let ok = c.last_ok_age_hours.map(|h| format!("{} ago", fmt_age(Some(h)))).unwrap_or_else(|| "never".to_string());
            format!("Scheduled check: last ran {} ago; every input last read {ok}.", fmt_age(c.age_hours))
        }
    }
}

/// The account as a plain text file: what a person or an agent can open to see what needs attention, without running anything.
pub fn attention_md(fleet: &Fleet, issues: &[Alert], acknowledged: &[(Issue, Ack)], snoozed: usize, stamp: &str) -> String {
    let mut o = String::new();
    let _ = writeln!(o, "# JBOD attention\n");
    let _ = writeln!(o, "Updated {stamp}. {}", verdict_line(fleet));
    if !issues.is_empty() && fleet.summary.verdict != jbod_core::attention::ATTENTION {
        let _ = writeln!(o, "The scheduled check found issues the verdict above does not count (a drive left on, a damaged state file).");
    }
    if issues.is_empty() {
        let _ = writeln!(o, "\nThe scheduled check found nothing to interrupt for.");
    } else {
        let _ = writeln!(o, "\n{} found by the scheduled check:", plural(issues.len(), "issue", "issues"));
        o.push_str(&issue_lines(issues));
    }
    if !acknowledged.is_empty() {
        let _ = writeln!(o, "\n{} acknowledged (listed, still in the verdict, reminders stopped):", acknowledged.len());
        for (i, a) in acknowledged {
            let _ =
                writeln!(o, "- [{}] {}{} (until {})", i.id, if i.drive.is_empty() { String::new() } else { format!("{}: ", i.drive) }, i.text, a.expires_at);
        }
    }
    if snoozed > 0 {
        let _ = writeln!(o, "\n{} held back by a snooze (jbod ack --list).", plural(snoozed, "finding", "findings"));
    }
    let _ = writeln!(o, "\n## Drop history\n");
    for l in drop_summary(&fleet.drops) {
        let _ = writeln!(o, "{l}");
    }
    for n in &fleet.summary.coverage.not_checked {
        let _ = writeln!(o, "\nNot read: {}: {}", n.what, n.why);
    }
    if !fleet.summary.next_steps.is_empty() {
        let _ = writeln!(o, "\nCommands for what is listed:");
        for s in &fleet.summary.next_steps {
            let _ = writeln!(o, "- `{}` [{}; {}] {}", s.command, kebab(s.effect), kebab(s.run_by), s.why);
        }
    }
    o
}

pub fn status(fleet: &Fleet) -> String {
    let mut o = String::new();
    let _ = writeln!(o, "JBOD suite status, {}", fleet.generated_at);
    let s = &fleet.sources;
    let src = |name: &str, i: &jbod_core::types::SourceInfo| {
        format!(
            "{name} {}",
            if i.ok {
                i.age_hours.map(|h| format!("ok ({} old)", fmt_age(Some(h)))).unwrap_or_else(|| "ok".to_string())
            } else if i.is_skipped() {
                "skipped".to_string()
            } else {
                "UNAVAILABLE".to_string()
            }
        )
    };
    let _ = writeln!(
        o,
        "Sources: {}",
        [src("inventory", &s.inventory), src("live", &s.live), src("events", &s.events), src("guard", &s.guard), src("history", &s.history)].join(" | ")
    );
    let _ = writeln!(o, "{}\n", last_check_line(fleet));
    let worth_showing = |d: &&Drive| d.connected || d.expected != "any" || d.findings.iter().any(|f| f.level != "info");
    let shown: Vec<&Drive> = fleet.drives.iter().filter(worth_showing).collect();
    let away: Vec<&Drive> = fleet.drives.iter().filter(|d| !worth_showing(d)).collect();
    let _ = writeln!(o, "{:<22} {:<7} {:<4} {:<8} {:<9} {:<6} {:<8} {:<6} Verdict", "Drive", "Letters", "Bay", "Expected", "Size", "Used", "SMART", "Read");
    for d in &shown {
        let bay = d.bay.map(|b| format!("{b}{}", if d.bay_confirmed { "" } else { "?" })).unwrap_or_else(|| "-".to_string());
        let used = d.used_percent.map(|p| format!("{p:.0}%")).unwrap_or_else(|| "-".to_string());
        let smart = if d.smart.health.is_empty() { "-".to_string() } else { clip(&d.smart.health, 8) };
        let _ = writeln!(
            o,
            "{:<22} {:<7} {:<4} {:<8} {:<9} {:<6} {:<8} {:<6} {}{}",
            clip(&d.name, 22),
            letters(d),
            bay,
            d.expected,
            gb(d.size_gb),
            used,
            smart,
            fmt_age(d.smart.age_hours),
            d.verdict,
            if d.connected { "" } else { "  (not connected)" }
        );
    }
    for d in &shown {
        for f in &d.findings {
            let _ = writeln!(o, "  {} {}: {}", mark(&f.level), d.name, f.text);
        }
        if d.connected_basis != "live" && d.connected {
            let _ = writeln!(o, "  ! {}: shown as connected from the drive inventory, not from a live Windows query", d.name);
        }
        if !d.doctor_verdict.is_empty() && !d.doctor_verdict.eq_ignore_ascii_case("healthy") {
            let _ = writeln!(o, "    {}: the inventory says \"{}\"", d.name, d.doctor_verdict);
        }
    }
    if !away.is_empty() {
        let _ = writeln!(o, "Not connected and not expected ({}):", away.len());
        for d in &away {
            let last = if d.smart.date.is_empty() { String::new() } else { format!("; last SMART reading {}", d.smart.date) };
            let _ = writeln!(o, "  {} ({}) not connected{last}", d.name, letters(d));
        }
    }
    if fleet.sources.events.ok {
        let ev = &fleet.events;
        let list = if ev.counts.is_empty() { "none".to_string() } else { ev.counts.iter().map(|(k, n)| format!("{k} x{n}")).collect::<Vec<_>>().join(", ") };
        let _ = writeln!(o, "\nStorage events in the last {}h: {list}", ev.since_hours);
    }
    let _ = writeln!(o);
    for l in drop_summary(&fleet.drops) {
        let _ = writeln!(o, "{l}");
    }
    let p = &fleet.protection;
    if p.ok {
        let _ = writeln!(o, "Protection (Copy Guardian): {} set(s), {} need attention", p.sets.len(), p.needs_attention.unwrap_or(0));
        for s in p.sets.iter().filter(|s| s.needs_attention) {
            let _ = writeln!(
                o,
                "  ! {} (tier {}): {}, {} of {} verified{}",
                s.name.clone().unwrap_or_default(),
                s.tier.map(|t| t.to_string()).unwrap_or_default(),
                s.status.clone().unwrap_or_default(),
                s.have.unwrap_or(0),
                s.wanted.unwrap_or(0),
                s.problems.first().map(|p| format!("; {p}")).unwrap_or_default()
            );
        }
    }
    if !fleet.alerts.is_empty() {
        let _ = writeln!(o, "\nAlerts:\n{}", issue_lines(&fleet.alerts).trim_end());
    }
    if !fleet.acknowledged.is_empty() {
        let _ = writeln!(o, "\nAcknowledged (listed, still counted in the verdict; reminders stopped):");
        for a in &fleet.acknowledged {
            let _ = writeln!(o, "  [{}] {}{} (until {})", a.id, if a.drive.is_empty() { String::new() } else { format!("{}: ", a.drive) }, a.text, a.until);
        }
    }
    if !fleet.summary.next_steps.is_empty() {
        let _ = writeln!(o, "\nCommands for what is listed above:");
        for s in &fleet.summary.next_steps {
            let _ = writeln!(o, "  {}\n      [{}; {}] {}", s.command, kebab(s.effect), kebab(s.run_by), s.why);
        }
    }
    let _ = writeln!(o, "\n{}", verdict_line(fleet));
    o
}

fn when(t: &str) -> String {
    t.get(..16).unwrap_or(t).replace('T', " ")
}

fn scope_label(s: jbod_core::drops::Scope) -> &'static str {
    use jbod_core::drops::Scope::*;
    match s {
        WholeEnclosure => "whole dock",
        SingleDrive => "one drive",
        SeveralDrives => "several drives",
        Unattributed => "no drive resolved",
        HostPower => "PC lost power",
        DockSide => "dock side device (not a drop)",
        DockReturn => "dock came back (not a drop)",
        PowerTransition => "next to a start, sleep or shutdown (not a drop)",
    }
}

/// What the drop history is, in one or two lines that cannot be read as "no drops" when the history is not there.
pub fn drop_summary(v: &jbod_core::drops::DropsView) -> Vec<String> {
    let mut out = Vec::new();
    match v.state.as_str() {
        "not-kept" | "unreadable" => {
            out.push(format!("Drop history: UNAVAILABLE. {}", v.detail));
            out.push("  Drops cannot be called absent; `jbod drops` reads the Windows logs now and starts the ledger.".to_string());
            if !v.incidents.is_empty() {
                out.push(format!("  In what the Windows log holds now: {} in the last 14 days.", incident_counts(v)));
            }
        }
        state => {
            out.push(format!("Drop history: {}{}", v.detail, if state == "stale" { " (STALE: older than the schedule allows)" } else { "" }));
            let latest = v.incidents.first().map(|i| format!(" Latest {} ({}).", when(&i.start), scope_label(i.scope))).unwrap_or_default();
            // the counts cover the last 14 days, never the whole ledger; and a history with a hole cannot be called quiet
            let holes = v.findings.iter().any(|f| f.code == jbod_core::types::Code::DropHistoryUnavailable);
            let caveat =
                if holes { " in the part of the history that could be read: it has holes (see the findings), so this is not a clean bill" } else { "" };
            if v.incidents_14d == 0 && v.lesser_14d == 0 {
                out.push(format!("  No storage incident in the last 14 days{caveat}."));
            } else if v.incidents_14d == 0 {
                out.push(format!("  No storage drop in the last 14 days{caveat}; {}.", incident_counts(v)));
            } else {
                out.push(format!("  Last 24 h: {}; last 14 days: {}.{latest}", v.incidents_24h, incident_counts(v)));
            }
        }
    }
    for c in v.channels.iter().filter(|c| c.state == "unavailable") {
        out.push(format!("  ! {} could not be read: {}", c.name, c.detail));
    }
    out
}

/// The last 14 days by kind, from the counts the view made over every incident of those days (not from the list, which may cover more or fewer days or be cut short).
fn incident_counts(v: &jbod_core::drops::DropsView) -> String {
    let n = |k: &str| v.by_scope_14d.get(k).copied().unwrap_or(0);
    let drops = format!(
        "{} storage drop(s) (whole dock {}, one drive {}, several drives {}, no drive resolved {})",
        v.incidents_14d,
        v.whole_14d,
        n("single-drive"),
        n("several-drives"),
        n("unattributed")
    );
    if v.lesser_14d == 0 {
        drops
    } else {
        format!(
            "{drops}; listed and not counted as drops: dock side device {}, dock came back {}, next to a start, sleep or shutdown {}",
            n("dock-side"),
            n("dock-return"),
            n("power-transition")
        )
    }
}

/// `jbod drops`: the ledger, the incidents and what follows from them.
pub fn drops(v: &jbod_core::drops::DropsView, added: Option<usize>, days: u32) -> String {
    let mut o = String::new();
    for l in drop_summary(v) {
        let _ = writeln!(o, "{l}");
    }
    match added {
        Some(n) => {
            let _ = writeln!(o, "Kept {n} new event(s) in the ledger ({} in all).", v.ledger_events);
        }
        None => {
            let _ = writeln!(o, "Nothing was added to the ledger ({} event(s) in it).", v.ledger_events);
        }
    }
    for c in &v.channels {
        let _ = writeln!(
            o,
            "  {} {}: {}",
            if c.state == "read" { " " } else { "!" },
            c.name,
            if c.detail.is_empty() { c.state.clone() } else { format!("{}, {}", c.state, c.detail) }
        );
    }
    let _ = writeln!(o, "\nIncidents in the last {days} day(s): {}", v.incidents.len());
    for i in &v.incidents {
        let span = if i.start == i.end { when(&i.start) } else { format!("{} to {}", when(&i.start), when(&i.end).get(11..).unwrap_or("")) };
        let counts: Vec<String> = i.counts.iter().map(|(k, n)| format!("{k} x{n}")).collect();
        let _ = writeln!(o, "  {span}  {}  {}", scope_label(i.scope), counts.join(", "));
        let _ = writeln!(o, "      {}", i.basis);
        if let Some(a) = &i.around
            && !i.basis.contains(a.as_str())
        {
            let _ = writeln!(o, "      {a}");
        }
        for a in &i.drives {
            let _ = writeln!(
                o,
                "      {} (serial {}): by {}, {}",
                a.name,
                if a.serial.is_empty() { "none" } else { &a.serial },
                a.by,
                if a.confirmed { "confirmed" } else { "unconfirmed" }
            );
        }
        if !i.unresolved_volumes.is_empty() {
            let _ = writeln!(o, "      failed writes on volume(s) not tied to a drive: {}", i.unresolved_volumes.join("; "));
        }
        if !i.unresolved_disks.is_empty() {
            let _ = writeln!(
                o,
                "      disk number(s) {} named with no drive resolved (the numbers may have changed since)",
                i.unresolved_disks.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(", ")
            );
        }
    }
    if !v.findings.is_empty() {
        let _ = writeln!(o, "\nFindings:");
        for f in &v.findings {
            let _ = writeln!(o, "  ! {}{}", if f.drive.is_empty() { String::new() } else { format!("{}: ", f.drive) }, f.text);
        }
    }
    if !v.acknowledged.is_empty() {
        let _ = writeln!(o, "\nAcknowledged failed-write findings ({}):", v.acknowledged.len());
        for t in &v.acknowledged {
            let _ = writeln!(o, "  {t}");
        }
    }
    o
}

/// The drop history as `explain` shows it for one drive: the incidents that named it and the findings about it.
pub fn drops_for_drive(v: &jbod_core::drops::DropsView, drive_id: &str) -> String {
    let mut o = String::from("\nDrop history for this drive:\n");
    if matches!(v.state.as_str(), "not-kept" | "unreadable") {
        let _ = writeln!(o, "  UNAVAILABLE. {}", v.detail);
        return o;
    }
    let mine: Vec<&jbod_core::drops::Incident> = v.incidents.iter().filter(|i| i.drives.iter().any(|a| a.id == drive_id)).collect();
    if mine.is_empty() {
        let _ = writeln!(o, "  No incident in the last 14 days names it ({}).", v.detail);
    }
    for i in mine {
        let a = i.drives.iter().find(|a| a.id == drive_id);
        let _ = writeln!(
            o,
            "  {}  {}  {}: by {}, {}",
            when(&i.start),
            scope_label(i.scope),
            i.basis,
            a.map(|a| a.by.as_str()).unwrap_or(""),
            if a.is_some_and(|a| a.confirmed) { "confirmed" } else { "unconfirmed" }
        );
    }
    for f in v.findings.iter().filter(|f| f.drive_id == drive_id) {
        let _ = writeln!(o, "  ! {}", f.text);
    }
    o
}

/// The explain view: the verdict, then every rule with what it measured, what it compared with and where that came from, then the reading, the settings and what each counter counts.
pub fn explain(e: &jbod_core::explain::Explanation) -> String {
    use jbod_core::explain::RuleState;
    let mut o = String::new();
    let fired: Vec<String> = e
        .rules
        .iter()
        .filter(|r| r.state == RuleState::Fired)
        .map(|r| if r.subject.is_empty() { kebab(r.code) } else { format!("{}:{}", kebab(r.code), r.subject) })
        .collect();
    let _ = writeln!(o, "{}: {}", e.drive, e.verdict);
    let _ = writeln!(
        o,
        "{} passed, {} fired, {} not run{}",
        e.passed,
        e.fired,
        e.not_run,
        if fired.is_empty() { String::new() } else { format!(" (fired: {})", fired.join(", ")) }
    );
    let mut reasons: Vec<&str> = e.rules.iter().filter_map(|r| r.reason.as_deref()).collect();
    reasons.sort_unstable();
    reasons.dedup();
    if !reasons.is_empty() {
        let _ = writeln!(o, "Not run because: {}", reasons.join("; "));
    }
    let _ = writeln!(o);
    for r in &e.rules {
        let (tag, tail) = match r.state {
            RuleState::Passed => ("passed", format!("{}; compared with {}; {}", r.measured, r.compared_with, r.source)),
            RuleState::Fired => ("FIRED", format!("{}; compared with {}; {}", r.measured, r.compared_with, r.source)),
            RuleState::NotRun => ("not run", r.reason.clone().unwrap_or_default()),
        };
        let _ = writeln!(o, "  {tag:<7} {}: {tail}", r.title);
    }
    let _ = writeln!(o, "\nReading now:  {}  {}", if e.reading.now.is_empty() { "none" } else { &e.reading.now }, e.reading.now_summary);
    if e.reading.previous_summary.is_empty() {
        let _ = writeln!(o, "Previous:     none");
    } else {
        let _ = writeln!(o, "Previous:     {}  {}", e.reading.previous, e.reading.previous_summary);
    }
    for b in &e.reading.baseline {
        let _ =
            writeln!(o, "Compared with: {} {} on {}", b.counter.replace('_', " "), b.value, if b.since.is_empty() { "an undated reading" } else { &b.since });
    }
    let c = &e.config;
    let bay = c.bay.map(|b| format!("{b}{}", if c.bay_confirmed { "" } else { " (not confirmed)" })).unwrap_or_else(|| "none".to_string());
    let _ = writeln!(
        o,
        "\nSettings: expected {} ({}); guardrail {} ({}); bay {bay}",
        c.expected,
        c.expected_from,
        c.limit_percent.map(|l| format!("{l:.0}%")).unwrap_or_else(|| "none".to_string()),
        c.limit_from
    );
    if !e.reference.is_empty() {
        let _ = writeln!(o, "\nWhat the counters count:");
        for (name, text) in &e.reference {
            let _ = writeln!(o, "  {name}: {text}");
        }
    }
    o
}

/// One drive's readings, oldest first, as they were recorded: no smoothing and no gap filled in.
pub fn history_view(fleet: &Fleet, d: &Drive, hist: &BTreeMap<String, Vec<HistoryRecord>>) -> String {
    let mut recs = jbod_core::model::records_for(hist, &d.serial, &d.identity, &d.name, jbod_core::model::serial_is_shared(fleet, d));
    recs.sort_by_key(|r| jbod_core::clock::parse_local(&r.smart_date).unwrap_or(i64::MIN)); // by the date of the reading, not by where the line sits in the file
    let mut o = String::new();
    if recs.is_empty() {
        let _ = writeln!(o, "{}: no readings recorded yet (jbod record or the scheduled check writes them).", d.name);
        return o;
    }
    let first = recs.first().map(|r| r.smart_date.as_str()).unwrap_or("");
    let last = recs.last().map(|r| r.smart_date.as_str()).unwrap_or("");
    let span = match (jbod_core::clock::parse_local(first), jbod_core::clock::parse_local(last)) {
        (Some(a), Some(b)) => format!(", spanning {:.0} d", (b - a) as f64 / 86_400.0),
        _ => String::new(),
    };
    let _ = writeln!(o, "{}: {} reading(s) from {first} to {last}{span}", d.name, recs.len());
    for r in &recs {
        let counters = if r.counters.is_empty() { jbod_core::summary::parse_summary(&r.summary) } else { r.counters.clone() };
        let hours = counters.get("hours").map(|h| format!("{h} h")).unwrap_or_else(|| "-".to_string());
        let used = r.used_gb.map(|u| format!("{u:.0} GB used")).unwrap_or_default();
        let _ = writeln!(
            o,
            "  {}  {:<8} {}  {}  {}",
            r.smart_date,
            hours,
            if r.health.is_empty() { "-" } else { &r.health },
            jbod_core::explain::counters_line(&counters),
            used
        );
    }
    let _ = writeln!(o, "Now: {}  {}", if d.smart.date.is_empty() { "none" } else { &d.smart.date }, d.smart.summary);
    o
}

/// The doctor's checks, one line each, worst first within no reordering: the order is the order they were made in.
pub fn doctor(checks: &[jbod_core::doctor::Check]) -> String {
    use jbod_core::doctor::CheckState;
    let mut o = String::from("jbod doctor\n");
    for c in checks {
        let tag = match c.state {
            CheckState::Ok => "ok     ",
            CheckState::Warn => "warn   ",
            CheckState::Unknown => "unknown",
            CheckState::Fail => "FAIL   ",
        };
        let _ = writeln!(o, "  {tag} {}: {}", c.name, c.detail);
    }
    let count = |s: CheckState| checks.iter().filter(|c| c.state == s).count();
    let _ = writeln!(
        o,
        "\n{} ok, {} warn, {} unknown, {} fail. A check that could not be made is shown as unknown, never as ok.",
        count(CheckState::Ok),
        count(CheckState::Warn),
        count(CheckState::Unknown),
        count(CheckState::Fail)
    );
    o
}

pub fn health(fleet: &Fleet, hist: &BTreeMap<String, Vec<HistoryRecord>>) -> String {
    let mut o = String::new();
    for d in &fleet.drives {
        let s = &d.smart;
        let _ = writeln!(
            o,
            "{} ({})  {}  reading {} old",
            d.name,
            d.letters.join(""),
            if s.health.is_empty() { "no SMART reading" } else { &s.health },
            fmt_age(s.age_hours)
        );
        let _ = writeln!(o, "  now:      {}", if s.summary.is_empty() { "-" } else { &s.summary });
        if !d.previous.summary.is_empty() {
            let before = jbod_core::summary::parse_summary(&d.previous.summary);
            let changed: Vec<String> = s
                .counters
                .iter()
                .filter(|(k, v)| k.as_str() != "hours" && before.get(*k).is_some_and(|b| b != *v))
                .map(|(k, v)| format!("{k} {} -> {v}", before[k]))
                .collect();
            let _ = writeln!(o, "  before:   {}  ({})", d.previous.summary, d.previous.date);
            let _ = writeln!(o, "  change:   {}", if changed.is_empty() { "none".to_string() } else { changed.join(", ") });
        }
        let recs = jbod_core::model::records_for(hist, &d.serial, &d.identity, &d.name, jbod_core::model::serial_is_shared(fleet, d));
        if !recs.is_empty() {
            let _ = writeln!(o, "  history:  {} reading(s) since {}", recs.len(), recs[0].smart_date);
        }
        if !d.doctor_verdict.is_empty() {
            let _ = writeln!(o, "  inventory: {}", d.doctor_verdict);
        }
    }
    o
}

pub fn capacity(rows: &[Row], need: Option<f64>) -> String {
    let mut o = String::new();
    let _ = writeln!(o, "{:<22} {:<7} {:<6} {:<9} {:<7} {:<10} {:<12} Days to limit", "Drive", "Letters", "Used", "Free", "Limit", "Headroom", "Growth/day");
    for r in rows {
        let _ = writeln!(
            o,
            "{:<22} {:<7} {:<6} {:<9} {:<7} {:<10} {:<12} {}",
            clip(&r.name, 22),
            if r.letters.is_empty() { "-".to_string() } else { r.letters.join("/") },
            r.used_percent.map(|p| format!("{p:.0}%")).unwrap_or_else(|| "-".to_string()),
            gb(r.free_gb),
            r.limit_percent.map(|p| format!("{p:.0}%")).unwrap_or_else(|| "-".to_string()),
            r.headroom_gb.map(|h| gb(Some(h))).unwrap_or_else(|| "-".to_string()),
            r.growth_gb_per_day.map(|g| format!("{g:+.1} GB")).unwrap_or_else(|| "(no history)".to_string()),
            r.days_to_limit.map(|d| d.to_string()).unwrap_or_else(|| "-".to_string())
        );
    }
    if let Some(n) = need {
        let ok = jbod_core::capacity::fits(rows, n);
        let list = if ok.is_empty() {
            "no drive".to_string()
        } else {
            ok.iter().map(|r| format!("{} ({} headroom)", r.name, gb(r.headroom_gb))).collect::<Vec<_>>().join(", ")
        };
        let _ = writeln!(o, "\n{n:.0} GB would fit under the guardrail on: {list}\n(A drive expected offline is a backup drive and is left out.)");
    }
    o
}

pub fn bays(fleet: &Fleet) -> String {
    let mut drives: Vec<&Drive> = fleet.drives.iter().filter(|d| d.bay.is_some() || d.bus.is_empty() || d.bus.to_uppercase().contains("USB")).collect();
    drives.sort_by(|a, b| (a.bay.is_none(), a.bay.unwrap_or(0), &a.name).cmp(&(b.bay.is_none(), b.bay.unwrap_or(0), &b.name)));
    let mut o = String::from("Bay map (the user's statement; '?' = not confirmed by switching the bay off):\n");
    for d in drives {
        let bay = d.bay.map(|b| format!("{b}{}", if d.bay_confirmed { "" } else { "?" })).unwrap_or_else(|| "-".to_string());
        let _ =
            writeln!(o, "  bay {:<3} {:<22} {:<6} {}", bay, clip(&d.name, 22), d.letters.join(""), if d.serial.is_empty() { "(no serial)" } else { &d.serial });
    }
    o
}
