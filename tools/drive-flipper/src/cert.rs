//! The certificate: a JSON record and a printable HTML card made from it, tied together by the SHA-256 of the JSON file's exact bytes. Pure: records in, text out.
//!
//! What the hash proves: the card and the JSON match, and the JSON was not edited after the hash was published (in a listing, a message, on the drive's label).
//! It is not a signature: whoever has the JSON can make a new one with a new hash. The README says so, and so does the card.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::clock::date_of;
use crate::grade::{self, Grade, RULES};
use crate::readpass::{PassStatus, ReadResult};
use crate::smart::{SmartReport, TestOutcome};
use crate::wipe::{WipeRecord, WipeStatus};

pub const FORMAT: &str = "drive-flipper/certificate/1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Certificate {
    pub format: String,
    pub tool: String,
    pub issued_utc: String,
    pub drive: CertDrive,
    pub smart: CertSmart,
    pub read_pass: CertRead,
    pub wipe: CertWipe,
    pub grade: CertGrade,
    /// Anything a buyer should know that the numbers do not say (records read in an odd order, a test still running).
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CertDrive {
    pub model: String,
    pub serial: String,
    pub firmware: String,
    pub kind: String,
    pub capacity_bytes: Option<u64>,
    pub capacity: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CertSmart {
    pub read_utc: String,
    pub health: String,
    pub power_on_hours: Option<u64>,
    pub reallocated_sectors: Option<u64>,
    pub pending_sectors: Option<u64>,
    pub uncorrectable_errors: Option<u64>,
    pub wear_used_pct: Option<u64>,
    pub written_gb: Option<u64>,
    pub temperature_c: Option<i64>,
    pub crc_errors: Option<u64>,
    pub media_errors: Option<u64>,
    pub critical_warning: Option<u64>,
    pub available_spare_pct: Option<u64>,
    pub last_self_test: Option<String>,
    pub self_test_running_remaining_pct: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CertRead {
    /// `not run`, `clean`, `unreadable data found`, `partial`, `stopped early`.
    pub result: String,
    pub bytes_read: u64,
    pub bytes_total: u64,
    pub unreadable_bytes: u64,
    pub unreadable_ranges: u64,
    pub slow_spots: u64,
    pub avg_mb_s: u64,
    pub min_mb_s: u64,
    pub max_mb_s: u64,
    pub duration_secs: u64,
    pub finished_utc: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CertWipe {
    /// `not wiped`, `wiped and verified`, `wipe stopped`, `wipe found defects`.
    pub result: String,
    pub method: Option<String>,
    pub finished_utc: Option<String>,
    pub bytes_verified: u64,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CertGrade {
    pub letter: String,
    pub meaning: String,
    pub reasons: Vec<String>,
    pub rules: Vec<String>,
}

/// "1.00 TB" style, decimal like the box says.
pub fn capacity_label(bytes: u64) -> String {
    if bytes >= 1_000_000_000_000 {
        format!("{}.{:02} TB", bytes / 1_000_000_000_000, (bytes % 1_000_000_000_000) / 10_000_000_000)
    } else {
        format!("{} GB", (bytes + 500_000_000) / 1_000_000_000)
    }
}

fn read_section(r: Option<&ReadResult>) -> CertRead {
    let Some(r) = r else {
        return CertRead {
            result: "not run".into(),
            bytes_read: 0,
            bytes_total: 0,
            unreadable_bytes: 0,
            unreadable_ranges: 0,
            slow_spots: 0,
            avg_mb_s: 0,
            min_mb_s: 0,
            max_mb_s: 0,
            duration_secs: 0,
            finished_utc: None,
        };
    };
    let result = if !r.bad.is_empty() {
        "unreadable data found"
    } else if r.clean_and_complete() {
        "clean"
    } else if r.status == PassStatus::Stopped {
        "stopped early"
    } else {
        "partial"
    };
    CertRead {
        result: result.into(),
        bytes_read: r.bytes_read,
        bytes_total: r.bytes_total,
        unreadable_bytes: r.unreadable_bytes(),
        unreadable_ranges: r.bad.len() as u64,
        slow_spots: r.slow_chunks,
        avg_mb_s: r.avg_mb_s,
        min_mb_s: r.min_mb_s,
        max_mb_s: r.max_mb_s,
        duration_secs: r.duration_secs,
        finished_utc: Some(r.finished_utc.clone()),
    }
}

fn wipe_section(w: Option<&WipeRecord>) -> CertWipe {
    let Some(w) = w else {
        return CertWipe { result: "not wiped".into(), method: None, finished_utc: None, bytes_verified: 0, notes: vec![] };
    };
    let result = if w.verified() {
        "wiped and verified"
    } else if w.found_defects() {
        "wipe found defects"
    } else if w.status == WipeStatus::Stopped {
        "wipe stopped"
    } else {
        "wipe not verified"
    };
    CertWipe {
        result: result.into(),
        method: Some(w.method.clone()),
        finished_utc: Some(w.finished_utc.clone()),
        bytes_verified: w.bytes_verified,
        notes: w.notes.clone(),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Mismatch(pub String);

/// Build the certificate. Every record must be about the same drive (same serial), or there is no certificate.
pub fn build(
    s: &SmartReport,
    smart_read_utc: &str,
    read: Option<&ReadResult>,
    wipe: Option<&WipeRecord>,
    issued_utc: &str,
    tool_version: &str,
) -> Result<Certificate, Mismatch> {
    use crate::protect::norm_serial;
    let me = norm_serial(&s.serial);
    if me.is_empty() {
        return Err(Mismatch("the SMART report has no serial".into()));
    }
    if let Some(r) = read.filter(|r| norm_serial(&r.serial) != me) {
        return Err(Mismatch(format!("the read pass is for serial {}, not {}", r.serial, s.serial)));
    }
    if let Some(w) = wipe.filter(|w| norm_serial(&w.serial) != me) {
        return Err(Mismatch(format!("the wipe record is for serial {}, not {}", w.serial, s.serial)));
    }

    let mut verdict = grade::grade(s, read);
    if let Some(w) = wipe.filter(|w| w.found_defects()) {
        verdict.grade = Grade::Fail;
        let bad: u64 = w.write_errors.iter().chain(&w.mismatches).map(|r| r.len).sum();
        verdict.reasons.push(format!("Fail: during the wipe {bad} byte(s) could not be written or read back the same"));
    }

    let mut notes = Vec::new();
    if let Some(left) = s.self_test_running_remaining_pct {
        notes.push(format!("A SMART self-test was still running when SMART was read ({left}% left); its result is not on this card."));
    }
    for (what, at) in [("surface read", read.map(|r| r.finished_utc.as_str())), ("wipe", wipe.map(|w| w.finished_utc.as_str()))] {
        if let Some(at) = at.filter(|at| *at > smart_read_utc) {
            notes.push(format!("SMART was read before the {what} finished ({at}); the SMART numbers may be older than that test."));
        }
    }

    let last = s.last_finished_test().map(|t| {
        let at = t.at_hours.map(|h| format!(" at {h} h")).unwrap_or_default();
        let word = if t.outcome == TestOutcome::Passed { "passed" } else { "FAILED" };
        format!("{} {word}{at} ({})", t.kind, t.status)
    });

    Ok(Certificate {
        format: FORMAT.into(),
        tool: format!("Drive Flipper {tool_version}"),
        issued_utc: issued_utc.into(),
        drive: CertDrive {
            model: s.model.clone(),
            serial: s.serial.clone(),
            firmware: s.firmware.clone(),
            kind: s.kind.label().into(),
            capacity_bytes: s.capacity_bytes,
            capacity: s.capacity_bytes.map(capacity_label).unwrap_or_else(|| "not reported".into()),
        },
        smart: CertSmart {
            read_utc: smart_read_utc.into(),
            health: match s.smart_passed {
                Some(true) => "PASSED",
                Some(false) => "FAILED",
                None => "not readable",
            }
            .into(),
            power_on_hours: s.power_on_hours,
            reallocated_sectors: s.reallocated,
            pending_sectors: s.pending,
            uncorrectable_errors: s.uncorrectable,
            wear_used_pct: s.wear_used_pct,
            written_gb: s.written_gb,
            temperature_c: s.temperature_c,
            crc_errors: s.crc_errors,
            media_errors: s.media_errors,
            critical_warning: s.critical_warning,
            available_spare_pct: s.available_spare_pct,
            last_self_test: last,
            self_test_running_remaining_pct: s.self_test_running_remaining_pct,
        },
        read_pass: read_section(read),
        wipe: wipe_section(wipe),
        grade: CertGrade {
            letter: verdict.grade.label().into(),
            meaning: verdict.grade.meaning().into(),
            reasons: verdict.reasons,
            rules: RULES.iter().map(|r| r.to_string()).collect(),
        },
        notes,
    })
}

/// Which surface read goes on the card when there were several: one that found unreadable data always wins (the most bytes); otherwise the complete pass
/// with the most slow spots; with no complete pass, the latest. A later small or clean run can never hide a bad one.
pub fn pick_read(reads: &[ReadResult]) -> Option<&ReadResult> {
    if let Some(bad) = reads.iter().filter(|r| !r.bad.is_empty()).max_by_key(|r| r.unreadable_bytes()) {
        return Some(bad);
    }
    if let Some(full) = reads.iter().filter(|r| r.status == PassStatus::Complete).max_by_key(|r| (r.slow_chunks, r.finished_utc.clone())) {
        return Some(full);
    }
    reads.iter().max_by_key(|r| r.finished_utc.clone())
}

/// Which wipe goes on the card: one that found defects always wins; otherwise the latest verified one; otherwise the latest.
pub fn pick_wipe(wipes: &[WipeRecord]) -> Option<&WipeRecord> {
    if let Some(bad) = wipes.iter().filter(|w| w.found_defects()).max_by_key(|w| w.write_errors.len() + w.mismatches.len()) {
        return Some(bad);
    }
    wipes.iter().filter(|w| w.verified()).max_by_key(|w| w.finished_utc.clone()).or_else(|| wipes.iter().max_by_key(|w| w.finished_utc.clone()))
}

/// Build from every recorded run: picks the worst read and wipe, refuses if any run is for another drive, and says on the card how many runs there were.
pub fn build_from_runs(
    s: &SmartReport,
    smart_read_utc: &str,
    reads: &[ReadResult],
    wipes: &[WipeRecord],
    issued_utc: &str,
    tool_version: &str,
) -> Result<Certificate, Mismatch> {
    for r in reads {
        build(s, smart_read_utc, Some(r), None, issued_utc, tool_version)?;
    }
    for w in wipes {
        build(s, smart_read_utc, None, Some(w), issued_utc, tool_version)?;
    }
    let (read, wipe) = (pick_read(reads), pick_wipe(wipes));
    let mut c = build(s, smart_read_utc, read, wipe, issued_utc, tool_version)?;
    if reads.len() > 1 {
        c.notes.push(format!("{} surface reads are on record; this card shows the worst one.", reads.len()));
    }
    for r in reads.iter().filter(|r| r.status == PassStatus::Stopped && Some(*r) != read) {
        c.notes.push(format!(
            "An earlier surface read stopped early ({}): {}.",
            date_of(&r.finished_utc),
            r.stop_reason.as_deref().unwrap_or("no reason recorded")
        ));
    }
    if wipes.len() > 1 {
        let which = if wipe.is_some_and(|w| w.found_defects()) { "the one that found defects" } else { "the latest verified one" };
        c.notes.push(format!("{} wipes are on record; this card shows {which}.", wipes.len()));
    }
    Ok(c)
}

/// The exact bytes written to certificate.json. The hash is of these bytes.
pub fn json_bytes(c: &Certificate) -> Vec<u8> {
    let mut s = serde_json::to_string_pretty(c).expect("a certificate always serializes");
    s.push('\n');
    s.into_bytes()
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// The `.sha256` file, in the format `sha256sum -c` reads.
pub fn sha256_file(hash: &str) -> String {
    format!("{hash}  certificate.json\n")
}

pub fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c if c.is_control() => o.push(' '),
            c => o.push(c),
        }
    }
    o
}

fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn opt(v: Option<u64>, unit: &str) -> String {
    v.map(|n| format!("{}{unit}", thousands(n))).unwrap_or_else(|| "not reported".into())
}

fn row(label: &str, value: &str, flag: bool) -> String {
    let cls = if flag { " class=\"bad\"" } else { "" };
    format!("<tr><th>{}</th><td{cls}>{}</td></tr>\n", esc(label), esc(value))
}

const CARD_CSS: &str = r#"
:root{--ink:#16181d;--mute:#5b6270;--line:#d9dce2;--paper:#ffffff;--wash:#f5f6f8;--a:#1f7a4d;--b:#2b5fab;--c:#a06400;--fail:#b3261e}
*{box-sizing:border-box}
html{background:#e9ebef}
body{margin:0;padding:24px 16px;font:14px/1.45 "Segoe UI",system-ui,-apple-system,Roboto,Helvetica,Arial,sans-serif;color:var(--ink);-webkit-font-smoothing:antialiased}
.card{max-width:780px;margin:0 auto;background:var(--paper);border:1px solid var(--line);border-radius:6px;padding:28px 32px}
header{display:flex;justify-content:space-between;align-items:flex-start;gap:16px;border-bottom:2px solid var(--ink);padding-bottom:14px}
h1{font-size:20px;margin:0;letter-spacing:.01em}
.sub{color:var(--mute);font-size:12.5px;margin-top:3px}
.issued{text-align:right;font-size:12.5px;color:var(--mute);white-space:nowrap}
.id{display:grid;grid-template-columns:auto 1fr;gap:20px;align-items:center;margin:20px 0 6px}
.badge{width:104px;height:104px;border:3px solid currentColor;border-radius:8px;display:flex;flex-direction:column;align-items:center;justify-content:center;font-weight:700}
.badge b{font-size:46px;line-height:1}
.badge span{font-size:10.5px;letter-spacing:.12em;text-transform:uppercase;margin-top:4px}
.g-A{color:var(--a)}.g-B{color:var(--b)}.g-C{color:var(--c)}.g-Fail{color:var(--fail)}
.g-Fail b{font-size:34px}
.model{font-size:19px;font-weight:650;margin:0 0 4px}
.meaning{margin:6px 0 0;color:var(--ink)}
.mono{font-family:Consolas,"Cascadia Mono","SF Mono",Menlo,monospace;font-size:13px}
h2{font-size:12px;letter-spacing:.1em;text-transform:uppercase;color:var(--mute);margin:22px 0 6px;font-weight:650}
table{width:100%;border-collapse:collapse}
th,td{text-align:left;padding:5px 0;border-bottom:1px solid var(--line);vertical-align:top}
th{width:42%;font-weight:500;color:var(--mute);padding-right:12px}
td.bad{color:var(--fail);font-weight:650}
.cols{display:grid;grid-template-columns:1fr 1fr;gap:0 28px}
ul{margin:4px 0 0;padding-left:18px}
li{margin:2px 0}
.rules li{color:var(--mute);font-size:12.5px}
.hash{background:var(--wash);border:1px solid var(--line);border-radius:4px;padding:10px 12px;word-break:break-all}
.small{font-size:12px;color:var(--mute)}
footer{margin-top:22px;padding-top:10px;border-top:1px solid var(--line);font-size:11.5px;color:var(--mute)}
@media (max-width:640px){.card{padding:20px 16px}.cols{grid-template-columns:1fr}.id{grid-template-columns:1fr}header{flex-direction:column}.issued{text-align:left}}
@media print{html,body{background:#fff;padding:0}.card{border:0;max-width:none;padding:0}@page{size:letter;margin:.5in}h2{break-after:avoid}table,.hash{break-inside:avoid}}
"#;

/// The printable card. `hash` is the SHA-256 of certificate.json; it is also stored in `data-sha256` so `verify` can find it.
pub fn html(c: &Certificate, hash: &str) -> String {
    let s = &c.smart;
    let r = &c.read_pass;
    let w = &c.wipe;
    let letter = esc(&c.grade.letter);
    let mut drive = String::new();
    drive.push_str(&row("Serial", &c.drive.serial, false));
    drive.push_str(&row("Capacity", &c.drive.capacity, false));
    drive.push_str(&row("Type", &c.drive.kind, false));
    drive.push_str(&row("Firmware", if c.drive.firmware.is_empty() { "not reported" } else { &c.drive.firmware }, false));

    let mut health = String::new();
    health.push_str(&row("SMART health check", &s.health, s.health != "PASSED"));
    health.push_str(&row("Power-on hours", &opt(s.power_on_hours, " h"), false));
    if s.media_errors.is_none() {
        health.push_str(&row("Reallocated sectors", &opt(s.reallocated_sectors, ""), s.reallocated_sectors.is_some_and(|n| n > 0)));
        health.push_str(&row("Pending sectors", &opt(s.pending_sectors, ""), s.pending_sectors.is_some_and(|n| n > 0)));
        health.push_str(&row("Uncorrectable errors", &opt(s.uncorrectable_errors, ""), s.uncorrectable_errors.is_some_and(|n| n > 0)));
    } else {
        health.push_str(&row("Media errors", &opt(s.media_errors, ""), s.media_errors.is_some_and(|n| n > 0)));
        health.push_str(&row(
            "Critical warning",
            &s.critical_warning.map(|n| if n == 0 { "none".to_string() } else { format!("0x{n:02x}") }).unwrap_or_else(|| "not reported".into()),
            s.critical_warning.is_some_and(|n| n > 0),
        ));
        health.push_str(&row("Spare blocks left", &opt(s.available_spare_pct, "%"), false));
    }
    if s.wear_used_pct.is_some() || c.drive.kind.contains("SSD") {
        health.push_str(&row("Rated life used", &opt(s.wear_used_pct, "%"), s.wear_used_pct.is_some_and(|n| n >= 70)));
    }
    health.push_str(&row(
        "Data written (lifetime)",
        &s.written_gb
            .map(|g| if g >= 1000 { format!("{}.{} TB", g / 1000, (g % 1000) / 100) } else { format!("{g} GB") })
            .unwrap_or_else(|| "not reported".into()),
        false,
    ));
    health.push_str(&row("Temperature when tested", &s.temperature_c.map(|t| format!("{t} °C")).unwrap_or_else(|| "not reported".into()), false));
    health.push_str(&row(
        "Last self-test",
        s.last_self_test.as_deref().unwrap_or("none on record"),
        s.last_self_test.as_deref().is_some_and(|t| t.contains("FAILED")),
    ));

    let mut read = String::new();
    read.push_str(&row("Result", &r.result, r.result == "unreadable data found"));
    if r.result != "not run" {
        let pct = r.bytes_read.saturating_mul(100).checked_div(r.bytes_total).unwrap_or(0);
        read.push_str(&row("Covered", &format!("{} of {} bytes ({pct}%)", thousands(r.bytes_read), thousands(r.bytes_total)), r.bytes_read < r.bytes_total));
        read.push_str(&row("Unreadable", &format!("{} bytes in {} range(s)", thousands(r.unreadable_bytes), r.unreadable_ranges), r.unreadable_bytes > 0));
        read.push_str(&row("Speed (avg / min / max)", &format!("{} / {} / {} MB/s", r.avg_mb_s, r.min_mb_s, r.max_mb_s), false));
        read.push_str(&row("Slow spots", &r.slow_spots.to_string(), r.slow_spots > 0));
        read.push_str(&row("Finished", r.finished_utc.as_deref().map(date_of).unwrap_or(""), false));
    }

    let mut wipe = String::new();
    wipe.push_str(&row("Result", &w.result, w.result == "wipe found defects"));
    if let Some(m) = &w.method {
        wipe.push_str(&row("Method", m, false));
    }
    if let Some(f) = &w.finished_utc {
        wipe.push_str(&row("Date", date_of(f), false));
    }
    let wipe_notes: String = w.notes.iter().map(|n| format!("<li>{}</li>", esc(n))).collect();
    let reasons: String = if c.grade.reasons.is_empty() {
        "<li>No rule lowered the grade.</li>".into()
    } else {
        c.grade.reasons.iter().map(|n| format!("<li>{}</li>", esc(n))).collect()
    };
    let rules: String = c.grade.rules.iter().map(|n| format!("<li>{}</li>", esc(n))).collect();
    let notes: String = c.notes.iter().map(|n| format!("<li>{}</li>", esc(n))).collect();
    let notes_block = if notes.is_empty() { String::new() } else { format!("<h2>Notes</h2><ul>{notes}</ul>") };
    let wipe_notes_block = if wipe_notes.is_empty() { String::new() } else { format!("<ul class=\"small\">{wipe_notes}</ul>") };

    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="color-scheme" content="light">
<title>Drive certificate {serial}</title>
<style>{CARD_CSS}</style>
</head>
<body>
<main class="card" data-sha256="{hash}">
<header>
  <div><h1>Drive health certificate</h1><div class="sub">{tool} · {format}</div></div>
  <div class="issued">Issued {issued}<br><span class="mono">{issued_full}</span></div>
</header>
<section class="id">
  <div class="badge g-{letter}" role="img" aria-label="Grade {letter}"><b>{letter}</b><span>Grade</span></div>
  <div><p class="model">{model}</p><div class="mono">{serial}</div><p class="meaning">{meaning}</p></div>
</section>
<div class="cols">
  <div><h2>Drive</h2><table>{drive}</table></div>
  <div><h2>Health (SMART, {smart_date})</h2><table>{health}</table></div>
</div>
<div class="cols">
  <div><h2>Full surface read</h2><table>{read}</table></div>
  <div><h2>Wipe</h2><table>{wipe}</table>{wipe_notes_block}</div>
</div>
<h2>Why this grade</h2><ul>{reasons}</ul>
{notes_block}
<h2>Grading rules</h2><ul class="rules">{rules}</ul>
<h2>Check this card</h2>
<div class="hash mono">SHA-256 of certificate.json: {hash}</div>
<p class="small">Windows: <span class="mono">certutil -hashfile certificate.json SHA256</span> · Mac/Linux: <span class="mono">shasum -a 256 certificate.json</span>. The result must equal the line above. A match shows the file was not changed after this card was made; it is not a signature.</p>
<footer>This card records what the drive reported and how it performed on the dates shown. It is not a warranty.</footer>
</main>
</body>
</html>
"#,
        serial = esc(&c.drive.serial),
        hash = esc(hash),
        tool = esc(&c.tool),
        format = esc(&c.format),
        issued = esc(date_of(&c.issued_utc)),
        issued_full = esc(&c.issued_utc),
        model = esc(&c.drive.model),
        meaning = esc(&c.grade.meaning),
        smart_date = esc(date_of(&s.read_utc)),
    )
}

#[derive(Debug, PartialEq, Eq)]
pub struct Check {
    pub computed: String,
    pub sha_file: Option<String>,
    pub html: Option<String>,
    /// The card is exactly what this JSON and hash produce, byte for byte (so its grade, numbers and text were not edited).
    pub card_matches: bool,
}

impl Check {
    pub fn ok(&self) -> bool {
        self.sha_file.as_deref() == Some(self.computed.as_str()) && self.html.as_deref() == Some(self.computed.as_str()) && self.card_matches
    }
}

/// Compare the JSON's real hash with the `.sha256` file, and rebuild the card from the JSON to compare it whole. Missing pieces are `None` (and not ok).
pub fn check(json: &[u8], sha_file: Option<&str>, html_text: Option<&str>) -> Check {
    let computed = sha256_hex(json);
    let from_file = sha_file.and_then(|t| t.split_whitespace().next()).map(|h| h.to_ascii_lowercase());
    let from_html = html_text.and_then(|h| {
        let at = h.find("data-sha256=\"")? + "data-sha256=\"".len();
        h[at..].split('"').next().map(|x| x.to_ascii_lowercase())
    });
    let card_matches = match (serde_json::from_slice::<Certificate>(json), html_text) {
        (Ok(c), Some(h)) => html(&c, &computed) == h,
        _ => false,
    };
    Check { computed, sha_file: from_file, html: from_html, card_matches }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readpass::{End, Range, Tally};
    use crate::smart::parse;

    fn smart(name: &str) -> SmartReport {
        parse(&std::fs::read_to_string(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()).unwrap()
    }

    fn read_for(s: &SmartReport) -> ReadResult {
        let total = s.capacity_bytes.unwrap();
        let mut t = Tally::default();
        t.ok(total, 1000, false);
        t.finish(End {
            started: "2026-11-06T10:00:00Z".into(),
            finished: "2026-11-06T11:00:00Z".into(),
            ..End::new(&s.serial, PassStatus::Complete, total, total)
        })
    }

    fn wiped(s: &SmartReport) -> WipeRecord {
        let total = s.capacity_bytes.unwrap();
        WipeRecord {
            serial: s.serial.clone(),
            model: s.model.clone(),
            method: crate::wipe::METHOD_OVERWRITE.into(),
            notes: vec!["SSD note".into()],
            seed: 9,
            status: WipeStatus::Complete,
            stop_reason: None,
            bytes_total: total,
            bytes_written: total,
            bytes_verified: total,
            write_errors: vec![],
            mismatches: vec![],
            started_utc: "2026-11-06T11:00:00Z".into(),
            finished_utc: "2026-11-06T12:00:00Z".into(),
            duration_secs: 3600,
        }
    }

    #[test]
    fn a_full_run_makes_an_a_card_with_every_required_field() {
        let s = smart("sata-ssd-healthy.json");
        let c = build(&s, "2026-11-06T12:05:00Z", Some(&read_for(&s)), Some(&wiped(&s)), "2026-11-06T12:06:00Z", "0.1.0").unwrap();
        assert_eq!(c.grade.letter, "A");
        assert_eq!((c.drive.model.as_str(), c.drive.serial.as_str(), c.drive.capacity.as_str()), ("Samsung SSD 860 EVO 500GB", "S3Z1NB0TEST001A", "500 GB"));
        assert_eq!((c.smart.power_on_hours, c.smart.health.as_str()), (Some(12034), "PASSED"));
        assert_eq!((c.read_pass.result.as_str(), c.wipe.result.as_str()), ("clean", "wiped and verified"));
        assert!(c.notes.is_empty(), "{:?}", c.notes);
        let json = String::from_utf8(json_bytes(&c)).unwrap();
        for key in [
            "\"model\"",
            "\"serial\"",
            "\"capacity_bytes\"",
            "\"power_on_hours\"",
            "\"health\"",
            "\"read_pass\"",
            "\"method\"",
            "\"finished_utc\"",
            "\"letter\"",
            "\"rules\"",
        ] {
            assert!(json.contains(key), "missing {key}");
        }
    }

    #[test]
    fn the_json_round_trips_and_its_hash_is_stable() {
        let s = smart("nvme-healthy.json");
        let c = build(&s, "2026-11-06T12:05:00Z", None, None, "2026-11-06T12:06:00Z", "0.1.0").unwrap();
        let bytes = json_bytes(&c);
        let back: Certificate = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(back, c);
        assert_eq!(json_bytes(&back), bytes, "re-serializing gives the same bytes");
        assert_eq!(sha256_hex(&bytes).len(), 64);
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad", "the published SHA-256 test vector");
    }

    #[test]
    fn records_for_another_drive_are_refused() {
        let s = smart("sata-ssd-healthy.json");
        let mut r = read_for(&s);
        r.serial = "OTHER".into();
        assert!(build(&s, "t", Some(&r), None, "t", "0").unwrap_err().0.contains("read pass"));
        let mut w = wiped(&s);
        w.serial = "OTHER".into();
        assert!(build(&s, "t", None, Some(&w), "t", "0").unwrap_err().0.contains("wipe"));
        let mut lower = read_for(&s);
        lower.serial = " s3z1nb0test001a ".into();
        assert!(build(&s, "t", Some(&lower), None, "t", "0").is_ok(), "the same serial in other case and padding is the same drive");
    }

    #[test]
    fn a_wipe_that_found_defects_fails_the_drive() {
        let s = smart("sata-ssd-healthy.json");
        let mut w = wiped(&s);
        w.mismatches.push(Range { offset: 4096, len: 512 });
        let c = build(&s, "2026-11-06T12:05:00Z", Some(&read_for(&s)), Some(&w), "t", "0").unwrap();
        assert_eq!((c.grade.letter.as_str(), c.wipe.result.as_str()), ("Fail", "wipe found defects"));
    }

    #[test]
    fn smart_read_before_the_tests_is_noted() {
        let s = smart("sata-ssd-healthy.json");
        let c = build(&s, "2026-11-06T09:00:00Z", Some(&read_for(&s)), None, "t", "0").unwrap();
        assert!(c.notes.iter().any(|n| n.contains("before the surface read")));
        let running = smart("hdd-old-clean.json");
        assert!(build(&running, "t", None, None, "t", "0").unwrap().notes.iter().any(|n| n.contains("still running")));
    }

    #[test]
    fn the_card_escapes_everything_the_drive_says() {
        let mut s = smart("sata-ssd-healthy.json");
        s.model = "<script>alert(1)</script>".into();
        s.firmware = "\"onload=x".into();
        let c = build(&s, "t", None, None, "t", "0").unwrap();
        let h = html(&c, &sha256_hex(&json_bytes(&c)));
        assert!(!h.contains("<script>alert"));
        assert!(h.contains("&lt;script&gt;"));
        assert!(!h.contains("\"onload"));
        assert!(!h.contains("<script"), "the card has no script at all");
        assert!(!h.contains("http://") && !h.contains("https://"), "nothing loads from the network");
    }

    #[test]
    fn the_card_shows_the_grade_rules_and_hash() {
        let s = smart("hdd-pending.json");
        let c = build(&s, "2026-11-06T12:05:00Z", None, None, "2026-11-06T12:06:00Z", "0.1.0").unwrap();
        let hash = sha256_hex(&json_bytes(&c));
        let h = html(&c, &hash);
        assert!(h.contains("class=\"badge g-Fail\""));
        assert!(h.contains(&hash));
        for rule in RULES {
            assert!(h.contains(&esc(rule)), "rule missing from card: {rule}");
        }
        assert!(h.contains("16 pending sector"));
        assert!(h.contains("class=\"bad\">16<"), "the bad number is marked");
    }

    #[test]
    fn check_finds_an_edited_json_or_a_card_for_another_file() {
        let s = smart("nvme-healthy.json");
        let c = build(&s, "t", None, None, "t", "0").unwrap();
        let bytes = json_bytes(&c);
        let hash = sha256_hex(&bytes);
        let card = html(&c, &hash);
        assert!(check(&bytes, Some(&sha256_file(&hash)), Some(&card)).ok());
        let edited = String::from_utf8(bytes.clone()).unwrap().replace("\"power_on_hours\": 1880", "\"power_on_hours\": 18");
        assert!(!check(edited.as_bytes(), Some(&sha256_file(&hash)), Some(&card)).ok());
        assert!(!check(&bytes, None, Some(&card)).ok(), "a missing .sha256 is not ok");
        assert!(!check(&bytes, Some(&sha256_file(&hash)), Some("<html>no hash</html>")).ok());
        let forged = card.replace("class=\"badge g-B\"", "class=\"badge g-A\"").replace("<b>B</b>", "<b>A</b>");
        assert_ne!(forged, card);
        let f = check(&bytes, Some(&sha256_file(&hash)), Some(&forged));
        assert!(!f.ok() && f.html.as_deref() == Some(hash.as_str()), "an edited card keeps the right hash attribute but must still fail");
    }

    #[test]
    fn a_later_clean_or_partial_run_never_hides_a_worse_one() {
        let s = smart("sata-ssd-healthy.json");
        let full_bad = {
            let mut r = read_for(&s);
            r.bad.push(Range { offset: 0, len: 65536 });
            r
        };
        let mut t = Tally::default();
        t.ok(10_000_000_000, 1000, false);
        let later_partial =
            t.finish(End { finished: "2026-11-09T00:00:00Z".into(), ..End::new(&s.serial, PassStatus::Partial, s.capacity_bytes.unwrap(), 10_000_000_000) });
        let c = build_from_runs(&s, "2026-11-10T00:00:00Z", &[full_bad, later_partial.clone()], &[], "t", "0").unwrap();
        assert_eq!((c.grade.letter.as_str(), c.read_pass.result.as_str()), ("Fail", "unreadable data found"));
        assert!(c.notes.iter().any(|n| n.contains("2 surface reads")));
        let clean = read_for(&s);
        assert_eq!(pick_read(&[clean.clone(), later_partial]), Some(&clean), "a full clean pass beats a later partial one");

        let good = wiped(&s);
        let mut bad = wiped(&s);
        bad.mismatches.push(Range { offset: 0, len: 512 });
        bad.finished_utc = "2026-11-01T00:00:00Z".into();
        let c = build_from_runs(&s, "2026-11-10T00:00:00Z", &[clean], &[bad, good], "t", "0").unwrap();
        assert_eq!((c.grade.letter.as_str(), c.wipe.result.as_str()), ("Fail", "wipe found defects"));

        let mut other = wiped(&s);
        other.serial = "OTHER".into();
        assert!(build_from_runs(&s, "t", &[], &[other], "t", "0").is_err(), "a stray record for another drive is refused even if not picked");
    }

    #[test]
    fn capacities_read_like_the_box() {
        assert_eq!(capacity_label(500_107_862_016), "500 GB");
        assert_eq!(capacity_label(1_000_204_886_016), "1.00 TB");
        assert_eq!(capacity_label(2_000_398_934_016), "2.00 TB");
        assert_eq!(capacity_label(256_060_514_304), "256 GB");
        assert_eq!(thousands(1234567), "1,234,567");
    }
}
