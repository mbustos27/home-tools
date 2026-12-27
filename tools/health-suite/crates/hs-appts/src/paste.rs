//! Reads an appointment out of pasted text: a confirmation email, a text message, or the visit page copied from myplan.example.
//! It looks for a date, a time, a length, labelled lines (Department, Provider, Location, ...) and words like "video visit".
//! Whatever it cannot find stays empty, and the caller says so instead of guessing.
//! Email header lines (From, Sent, "On <date>, X wrote:", also quoted with ">") say when the mail was sent, not when the visit is:
//! their dates are never used. A Subject's date counts only when the body has none. Each time goes with the date it stands next to,
//! and more than one possible visit is returned as a list.
use jiff::civil::{Date, Time};
use regex::{Captures, Regex};
use std::sync::LazyLock;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    pub date: Option<Date>,
    pub time: Option<Time>,
    pub minutes: Option<u32>,
    pub what: Option<String>,
    pub place: Option<String>,
    /// Every possible visit, when the text holds more than one; `date` and `time` are then set only where all of them agree.
    pub candidates: Vec<Candidate>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Candidate {
    pub date: Date,
    pub time: Option<Time>,
    /// From a range like "3:30 - 4:00 PM".
    pub minutes: Option<u32>,
}

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

static WORD_DATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(jan(?:uary)?|feb(?:ruary)?|mar(?:ch)?|apr(?:il)?|may|june?|july?|aug(?:ust)?|sept?(?:ember)?|oct(?:ober)?|nov(?:ember)?|dec(?:ember)?)\.?\s+(\d{1,2})(?:st|nd|rd|th)?(?:,?\s+(\d{4}))?\b",
    )
    .unwrap()
});
static NUM_DATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(\d{4})-(\d{2})-(\d{2})\b|\b(\d{1,2})/(\d{1,2})(?:/(\d{2,4}))?\b").unwrap());
static TIME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(\d{1,2})(?::(\d{2}))?\s*([ap])\.?\s?m\.?(?:\W|$)").unwrap());
static RANGE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(\d{1,2})(?::(\d{2}))?\s*(?:([ap])\.?\s?m\.?)?\s*(?:[-\u{2010}-\u{2015}]|\b(?:to|until|till)\b)\s*(\d{1,2})(?::(\d{2}))?\s*([ap])\.?\s?m\.?(?:\W|$)")
        .unwrap()
});
// a number before a dash that is not an hour: "Room 5 - 3:30 PM"
static ROOM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(?:room|suite|ste\.?|building|bldg\.?|floor|unit|desk|door|level|dept\.?|#)\s*$").unwrap());
// words before a time that make it something other than the visit's start: "check in at 3:15 PM", "ends 4:00 PM", "call before 5 PM"
static OTHER_TIME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:arriv\w*|check(?:ing)?[ -]?in|be here|log(?:ging)? ?[io]n|join|doors|open|opens|close|closes|closed|end|ends|ending)\b[^.!?;]*$|\b(?:before|after|by|until|till)\s*$")
        .unwrap()
});
static THE_VISIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(?:for|visit|appointment)\b").unwrap());
static OTHER_AFTER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\s*\(?(?:check[ -]?in|arrival)\s*(?:$|[,;.)])").unwrap());
// words around "15 minutes" that say whether it is the visit's length
static LENGTH_LABEL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(?:length|duration|lasts?|takes?)\b[^.!?;\n]*$").unwrap());
static VISIT_AFTER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[\s-]*(?:long\b|(?:[a-z]+\s+)?(?:visit|appointment|session|exam|consult\w*)\b|for your (?:visit|appointment)\b)").unwrap()
});
static NOT_LENGTH_AFTER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[\s,-]*(?:or (?:more|so)\s+)?(?:early|earlier|before|prior|ahead|beforehand|in advance|grace|late|after|from|away|of (?:your|the)|for (?:parking|check|paperwork|registration|forms))\b").unwrap()
});
static NOT_LENGTH_BEFORE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:arriv\w*|check(?:ing)?[ -]?in|come|be here|log(?:ging)? ?[io]n|join|call|cancel\w*|within|late|grace|wait|allow)\b[^.!?;\n]*$")
        .unwrap()
});
static MINUTES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(\d{1,3})[\s-]*(?:mins?|minutes?)\b").unwrap());
static LABEL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\s*([a-z][a-z ]{1,30}?)\s*:\s*(.*)$").unwrap());
static WITH_DR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bwith\s+((?:Dr\.?|Doctor)\s+[A-Z][\w.'-]*(?:\s+[A-Z][\w.'-]*)?)").unwrap());
static HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*\*?(from|sent|to|cc|bcc|subject|date|received|reply-to|delivered-to|return-path|delivery-date|resent-[a-z]+)\s*:\s*\*?\s*(.*)$")
        .unwrap()
});
static QUOTE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*>[\s>]*").unwrap());
static ADDRESS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^<>\s]+@[^<>\s]+>").unwrap());

/// The text without its email header lines (each left as an empty line, so distances between lines stay true), and the subjects.
fn split_mail(text: &str) -> (Vec<&str>, Vec<&str>) {
    let mut lines: Vec<&str> = text.lines().map(|l| QUOTE.find(l).map_or(l, |m| &l[m.end()..])).collect();
    let mut subjects = Vec::new();
    let has_text = |l: &str| !l.trim().is_empty();
    // each line's header name in lower case, and its value
    let headers: Vec<Option<(String, &str)>> = lines
        .iter()
        .map(|l| {
            let c = HEADER.captures(l)?;
            let (name, value) = (c[1].to_ascii_lowercase(), c.get(2).map_or("", |m| m.as_str().trim()));
            // "From: 3:30 PM" / "To: 4:00 PM" is when a visit starts and ends
            let hours = matches!(name.as_str(), "from" | "to") && TIME.is_match(value) && !WORD_DATE.is_match(value) && !NUM_DATE.is_match(value);
            (!hours).then_some((name, value))
        })
        .collect();
    let is_time_label = |l: &str| LABEL.captures(l).is_some_and(|c| c[1].trim().to_ascii_lowercase().ends_with("time"));
    let mut drop = vec![false; lines.len()];
    for (i, h) in headers.iter().enumerate() {
        let Some((name, value)) = h else {
            // "On Thu, Dec 10, 2026 at 8:00 AM, Name <a@b.c> wrote:", which mail programs wrap over two or three lines
            if lines[i].trim_start().get(..3).is_some_and(|s| s.eq_ignore_ascii_case("on ")) {
                let end = (i..lines.len().min(i + 3)).take_while(|&j| has_text(lines[j])).find(|&j| lines[j].trim_end().ends_with("wrote:"));
                if let Some(end) = end {
                    drop[i..=end].fill(true);
                }
            }
            // "Name <a@b.c>  Thu, Dec 10, 2026 at 8:00 AM", the top line of a printed mail
            drop[i] |= ADDRESS.is_match(lines[i]);
            continue;
        };
        if name == "date" {
            // "Date:" is also a visit page's own label. It is a header only when it stands with other headers.
            let other = |j: usize| headers[j].as_ref().is_some_and(|(n, _)| n != "date");
            let before = (0..i).rev().find(|&j| has_text(lines[j]));
            let after = (i + 1..lines.len()).find(|&j| has_text(lines[j]));
            let touching = before.is_some_and(|j| j + 1 == i && other(j)) || after.is_some_and(|j| j == i + 1 && other(j));
            let between = before.is_some_and(other) && after.is_some_and(other);
            if after.is_some_and(|j| is_time_label(lines[j])) || !(touching || between) {
                continue;
            }
        }
        drop[i] = true;
        let mut value = *value;
        let mut next = i + 1;
        if value.is_empty() {
            // the value is on the next line with text
            if let Some(j) = (next..lines.len()).find(|&j| has_text(lines[j])).filter(|&j| headers[j].is_none() && !LABEL.is_match(lines[j])) {
                drop[j] = true;
                value = lines[j].trim();
                next = j + 1;
            }
        }
        // a long header goes on in indented lines
        let indented = |l: &str| l.starts_with([' ', '\t']);
        while !indented(lines[i]) && next < lines.len() && has_text(lines[next]) && indented(lines[next]) && !LABEL.is_match(lines[next]) {
            drop[next] = true;
            next += 1;
        }
        if name == "subject" && !value.is_empty() {
            subjects.push(value);
        }
    }
    for (l, _) in lines.iter_mut().zip(&drop).filter(|(_, d)| **d) {
        *l = "";
    }
    (lines, subjects)
}

/// Every different value given for these labels, in order.
fn label_values(lines: &[&str], names: &[&str]) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        let Some(c) = LABEL.captures(l) else { continue };
        if !names.iter().any(|n| c[1].trim().eq_ignore_ascii_case(n)) {
            continue;
        }
        let v = c[2].trim();
        // a label on its own line: the value is on the next line with text
        let v = if v.is_empty() { lines[i + 1..].iter().map(|l| l.trim()).find(|l| !l.is_empty()).unwrap_or("") } else { v };
        if !v.is_empty() && !found.iter().any(|f| f == v) {
            found.push(v.to_string());
        }
    }
    found
}

fn date_from(c: &Captures, word: bool, today: Date) -> Option<Date> {
    let pick = |y: Option<i16>, m: i8, d: i8| -> Option<Date> {
        match y {
            Some(y) => Date::new(y, m, d).ok(),
            None => {
                let this = Date::new(today.year(), m, d).ok()?;
                if this >= today { Some(this) } else { Date::new(today.year() + 1, m, d).ok() }
            }
        }
    };
    if word {
        let m = MONTHS.iter().position(|m| c[1].to_ascii_lowercase().starts_with(m))? as i8 + 1;
        return pick(c.get(3).and_then(|y| y.as_str().parse().ok()), m, c[2].parse().ok()?);
    }
    if let Some(y) = c.get(1) {
        return Date::new(y.as_str().parse().ok()?, c[2].parse().ok()?, c[3].parse().ok()?).ok();
    }
    let y = c.get(6).and_then(|y| y.as_str().parse::<i16>().ok()).map(|y| if y < 100 { 2000 + y } else { y });
    pick(y, c[4].parse().ok()?, c[5].parse().ok()?)
}

fn clock(c: &Captures, hour: usize, pm: bool) -> Option<Time> {
    let h: i8 = c[hour].parse().ok()?;
    let m: i8 = c.get(hour + 1).map_or(Some(0), |m| m.as_str().parse().ok())?;
    if !(1..=12).contains(&h) || m > 59 {
        return None;
    }
    Time::new(h % 12 + if pm { 12 } else { 0 }, m, 0, 0).ok()
}

/// When a visit starts, and its length when the text gives a range.
#[derive(Clone, Copy)]
struct Slot {
    start: Time,
    minutes: Option<u32>,
    /// An arrival, closing or end time rather than the visit's start.
    other: bool,
}

/// "3:30 - 4:00 PM". A start with no AM or PM is the nearest one before the end. None when that is more than 10 hours: no guess.
fn range_from(c: &Captures) -> Option<Slot> {
    let is_pm = |i: usize| c.get(i).map(|m| m.as_str().eq_ignore_ascii_case("p"));
    let end = clock(c, 4, is_pm(6)?)?;
    let length = |s: Time| {
        let at = |t: Time| i32::from(t.hour()) * 60 + i32::from(t.minute());
        (at(end) - at(s)).rem_euclid(24 * 60) as u32
    };
    let start = match is_pm(3) {
        Some(pm) => clock(c, 1, pm)?,
        None => [clock(c, 1, false)?, clock(c, 1, true)?].into_iter().filter(|s| *s < end).min_by_key(|s| length(*s))?,
    };
    let minutes = length(start);
    (1..=600).contains(&minutes).then_some(Slot { start, minutes: Some(minutes), other: false })
}

/// The times in a line, first to last. `dates` holds where its dates stand: the 9 of "1/9 - 3:30 PM" is no hour.
fn times_in(l: &str, dates: &[(usize, usize)]) -> Vec<(usize, Slot)> {
    let overlaps = |spans: &[(usize, usize)], a: usize, b: usize| spans.iter().any(|(s, e)| a < *e && *s < b);
    let mut spans = Vec::new();
    let mut found = Vec::new();
    for c in RANGE.captures_iter(l) {
        let (all, hour) = (c.get(0).expect("whole match"), c.get(1).expect("start hour"));
        if overlaps(dates, hour.start(), hour.end()) || ROOM.is_match(&l[..hour.start()]) {
            continue;
        }
        spans.push((all.start(), all.end()));
        found.extend(range_from(&c).map(|s| (all.start(), all.end(), s)));
    }
    for c in TIME.captures_iter(l) {
        let all = c.get(0).expect("whole match");
        if !overlaps(&spans, all.start(), all.end())
            && let Some(start) = clock(&c, 1, c[3].eq_ignore_ascii_case("p"))
        {
            found.push((all.start(), all.end(), Slot { start, minutes: None, other: false }));
        }
    }
    found.sort_by_key(|f| f.0);
    let mut from = 0;
    for (start, end, slot) in &mut found {
        // the words since the time before this one: "check in at 3:15 PM for your 3:30 PM visit"
        let before = &l[from..*start];
        slot.other = OTHER_TIME.find(before).is_some_and(|m| !THE_VISIT.is_match(m.as_str())) || OTHER_AFTER.is_match(&l[*end..]);
        from = *end;
    }
    found.into_iter().map(|(start, _, slot)| (start, slot)).collect()
}

/// The lengths of a visit the text gives, leaving out "arrive 15 minutes early" and the like.
fn lengths(text: &str) -> impl Iterator<Item = u32> {
    MINUTES.captures_iter(text).filter_map(|c| {
        let all = c.get(0)?;
        let (before, mut after) = (&text[..all.start()], &text[all.end()..]);
        // a new line that starts with a capital is a new sentence
        let next = after.trim_start();
        if after[..after.len() - next.len()].contains('\n') && next.starts_with(char::is_uppercase) {
            after = "";
        }
        let line = &before[before.rfind('\n').map_or(0, |i| i + 1)..];
        let is_length = LENGTH_LABEL.is_match(line) || !NOT_LENGTH_AFTER.is_match(after) && (VISIT_AFTER.is_match(after) || !NOT_LENGTH_BEFORE.is_match(line));
        if is_length { c[1].parse().ok().filter(|m| (1..=600).contains(m)) } else { None }
    })
}

/// A date or time and where it stands: line (blank lines not counted) and position in the line.
struct At<T> {
    line: usize,
    pos: usize,
    value: T,
}

/// The dates in these lines, each with the time that belongs to it, and the times to fall back on: the first one when there is no
/// date at all, or a date's arrival time when that is all it has.
fn visits(lines: &[&str], today: Date) -> (Vec<Candidate>, Vec<(Option<Date>, Slot)>) {
    let lines: Vec<&str> = lines.iter().copied().filter(|l| !l.trim().is_empty()).collect();
    let (mut dates, mut times) = (Vec::new(), Vec::new());
    for (line, l) in lines.iter().enumerate() {
        let mut spans = Vec::new();
        for (re, word) in [(&WORD_DATE, true), (&NUM_DATE, false)] {
            for c in re.captures_iter(l) {
                if let (Some(m), Some(value)) = (c.get(0), date_from(&c, word, today)) {
                    spans.push((m.start(), m.end()));
                    dates.push(At { line, pos: m.start(), value });
                }
            }
        }
        times.extend(times_in(l, &spans).into_iter().map(|(pos, value)| At { line, pos, value }));
    }
    dates.sort_by_key(|d| (d.line, d.pos));
    let (Some(first_date), first_time) = (dates.first(), times.first()) else {
        return (Vec::new(), times.iter().find(|t| !t.value.other).or(times.first()).map(|t| (None, t.value)).into_iter().collect());
    };
    // "3:30 PM on 1/9" or "1/9 at 3:30 PM": the text's own order settles which of two equally near dates a time belongs to
    let time_first = first_time.is_some_and(|t| (t.line, t.pos) < (first_date.line, first_date.pos));
    let owner = |t: &At<Slot>| -> usize {
        let on_line = || dates.iter().enumerate().filter(|(_, d)| d.line == t.line);
        if on_line().next().is_some() {
            let before = on_line().rfind(|(_, d)| d.pos < t.pos);
            let after = on_line().find(|(_, d)| d.pos > t.pos);
            let line_time_first = times.iter().find(|x| x.line == t.line).is_some_and(|x| on_line().all(|(_, d)| x.pos < d.pos));
            let (one, two) = if line_time_first { (after, before) } else { (before, after) };
            return one.or(two).expect("a date is on the line").0;
        }
        let before = dates.iter().rposition(|d| d.line < t.line);
        let after = dates.iter().position(|d| d.line > t.line);
        match (before, after) {
            (Some(b), Some(a)) => {
                let (to_b, to_a) = (t.line - dates[b].line, dates[a].line - t.line);
                if to_a < to_b || to_a == to_b && time_first { a } else { b }
            }
            (b, a) => b.or(a).expect("there is a date"),
        }
    };
    let owned: Vec<(usize, &At<Slot>)> = times.iter().map(|t| (owner(t), t)).collect();
    let mut out: Vec<Candidate> = Vec::new();
    let mut fallback = Vec::new();
    for (i, d) in dates.iter().enumerate() {
        if dates[..i].iter().any(|e| e.value == d.value) {
            continue;
        }
        // a time on the date's own line or labelled "Time:" is that visit's; two different ones are listed
        let mut sure: Vec<Slot> = Vec::new();
        let mut near: Option<(usize, bool, Slot)> = None;
        let mut arrival = None;
        for (k, e) in dates.iter().enumerate().filter(|(_, e)| e.value == d.value) {
            let all = || owned.iter().filter(|(o, _)| *o == k).map(|(_, t)| *t);
            let mine = || all().filter(|t| !t.value.other);
            let labelled = |t: &&At<Slot>| LABEL.captures(lines[t.line]).is_some_and(|c| c[1].trim().to_ascii_lowercase().ends_with("time"));
            let mut own: Vec<Slot> = mine().filter(|t| t.line == e.line).map(|t| t.value).collect();
            if own.is_empty() {
                own.extend(mine().find(labelled).map(|t| t.value));
            }
            for t in own {
                match sure.iter_mut().find(|s| s.start == t.start) {
                    Some(s) => s.minutes = s.minutes.or(t.minutes),
                    None => sure.push(t),
                }
            }
            for t in mine() {
                let key = (t.line.abs_diff(e.line), (t.line < e.line) != time_first, t.value);
                if near.is_none_or(|n| (key.0, key.1) < (n.0, n.1)) {
                    near = Some(key);
                }
            }
            arrival = arrival.or(all().next().map(|t| t.value));
        }
        if near.is_none() {
            fallback.extend(arrival.map(|a| (Some(d.value), a)));
        }
        if sure.is_empty() {
            out.push(Candidate { date: d.value, time: near.map(|n| n.2.start), minutes: near.and_then(|n| n.2.minutes) });
        }
        out.extend(sure.into_iter().map(|t| Candidate { date: d.value, time: Some(t.start), minutes: t.minutes }));
    }
    (out, fallback)
}

/// The value all of them share, if they do.
fn same<T: Copy + PartialEq>(mut v: impl Iterator<Item = T>) -> Option<T> {
    let first = v.next()?;
    v.all(|x| x == first).then_some(first)
}

pub fn read(text: &str, today: Date) -> Found {
    let (lines, subjects) = split_mail(text);
    let (in_body, body_left) = visits(&lines, today);
    let (in_subject, subject_left) = visits(&subjects, today);
    // the body before the subject, and dates still to come before past ones
    let ahead = |v: &[Candidate]| v.iter().copied().filter(|c| c.date >= today).collect::<Vec<_>>();
    let mut found = [ahead(&in_body), ahead(&in_subject), in_body, in_subject.clone()].into_iter().find(|v| !v.is_empty()).unwrap_or_default();
    if let [one] = found.as_mut_slice()
        && one.time.is_none()
    {
        // the subject's time for that date, else any time left: an arrival time only when there is no other
        let subject = in_subject.iter().find(|c| c.date == one.date && c.time.is_some());
        let mut left: Vec<Slot> = body_left.iter().chain(&subject_left).filter(|(d, _)| d.is_none_or(|d| d == one.date)).map(|(_, t)| *t).collect();
        left.sort_by_key(|t| t.other);
        let left = left.first();
        (one.time, one.minutes) = subject.map_or((left.map(|t| t.start), left.and_then(|t| t.minutes)), |c| (c.time, c.minutes));
    }
    let date = same(found.iter().map(|c| c.date));
    let loose = body_left.iter().chain(&subject_left).map(|(_, t)| *t).find(|_| found.is_empty());
    let time = loose.map(|t| t.start).or_else(|| same(found.iter().map(|c| c.time)).flatten());
    let range = loose.map_or_else(|| same(found.iter().map(|c| c.minutes)).flatten(), |t| t.minutes);
    let candidates = if found.len() > 1 { found } else { Vec::new() };
    let several = !candidates.is_empty();

    // the rest of the text: the body, then the subjects
    let rest = [lines.as_slice(), subjects.as_slice()].concat().join("\n");
    let lower = rest.to_ascii_lowercase();
    let kind = if lower.contains("video visit") || lower.contains("video appointment") {
        Some("Video visit")
    } else if lower.contains("phone visit") || lower.contains("phone appointment") || lower.contains("telephone visit") {
        Some("Phone visit")
    } else {
        None
    };
    // with several visits, a detail given differently for each is left out: it may belong to another one
    let label = |names: &[&str]| -> Result<Option<String>, ()> {
        let v = label_values(&lines, names);
        if several && v.len() > 1 { Err(()) } else { Ok(v.into_iter().next()) }
    };
    let dept = label(&["department", "specialty", "appointment type", "visit type", "type", "reason", "reason for visit", "appointment"]);
    let provider = label(&["provider", "doctor", "clinician", "with"]).map(|p| p.or_else(|| WITH_DR.captures(&rest).map(|c| c[1].to_string())));
    let what = match (dept.map(|d| d.or(kind.map(String::from))), provider) {
        (Err(()), _) | (_, Err(())) => None,
        (Ok(Some(d)), Ok(Some(p))) => Some(format!("{d} with {p}")),
        (Ok(Some(d)), Ok(None)) => Some(d),
        (Ok(None), Ok(Some(p))) => Some(format!("Visit with {p}")),
        (Ok(None), Ok(None)) => None,
    };
    let place = label(&["location", "facility", "address", "where", "place"])
        .map_or(None, |p| p.or_else(|| kind.map(|k| k.split(' ').next().unwrap_or(k).to_string())));
    let mut lengths = lengths(&rest);
    let minutes = if several { same(lengths) } else { lengths.next() }.or(range);
    Found { date, time, minutes, what, place, candidates }
}
