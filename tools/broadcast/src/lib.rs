//! The notes block inside a CLAUDE.md file: parsing, changing and writing it back.
//! Everything outside the block is kept byte for byte.

pub mod hub;

use chrono::NaiveDate;
use std::fmt;

pub const START: &str = "<!-- broadcast:start (managed by the broadcast tool; change it with `broadcast`, not by hand) -->";
pub const START_PREFIX: &str = "<!-- broadcast:start";
pub const END: &str = "<!-- broadcast:end -->";
pub const HEADING: &str = "## Notes for every project";
pub const PREAMBLE: &str = "Notes from the user that apply in every project. A note with an \"until\" date no longer applies after that date.";
const PROJECT_HEADING: (&str, &str) = ("## Notes for the ", " project");
const PROJECT_PREAMBLE: (&str, &str) =
    ("Notes from the user that apply in every folder of the ", " project. A note with an \"until\" date no longer applies after that date.");

/// Whose notes a block holds: the user-level file's, or one registry project's.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Scope {
    #[default]
    User,
    /// The project's claude.ai name, such as "Local Office".
    Project(String),
}

impl Scope {
    pub fn heading(&self) -> String {
        match self {
            Scope::User => HEADING.to_string(),
            Scope::Project(name) => format!("{}{name}{}", PROJECT_HEADING.0, PROJECT_HEADING.1),
        }
    }
    pub fn preamble(&self) -> String {
        match self {
            Scope::User => PREAMBLE.to_string(),
            Scope::Project(name) => format!("{}{name}{}", PROJECT_PREAMBLE.0, PROJECT_PREAMBLE.1),
        }
    }
}

/// A heading or preamble line the tool writes, for any scope (a project's name may change between writes).
fn is_frame_line(line: &str) -> bool {
    let wrapped = |(a, b): (&str, &str)| line.len() > a.len() + b.len() && line.starts_with(a) && line.ends_with(b);
    line == HEADING || line == PREAMBLE || wrapped(PROJECT_HEADING) || wrapped(PROJECT_PREAMBLE)
}
const NO_NOTES: &str = "(No notes.)";
const DATE_FMT: &str = "%b %-d, %Y";

#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    pub id: u32,
    pub added: NaiveDate,
    pub until: Option<NaiveDate>,
    pub text: String,
}

impl Note {
    pub fn expired(&self, today: NaiveDate) -> bool {
        self.until.is_some_and(|u| u < today)
    }
    pub fn line(&self) -> String {
        match self.until {
            Some(u) => format!("- [n{} · {} · until {}] {}", self.id, fmt_date(self.added), fmt_date(u), self.text),
            None => format!("- [n{} · {}] {}", self.id, fmt_date(self.added), self.text),
        }
    }
    fn parse(line: &str) -> Option<Note> {
        let rest = line.strip_prefix("- [n")?;
        let (head, text) = rest.split_once("] ")?;
        let mut parts = head.split(" · ");
        let id = parts.next()?.parse().ok()?;
        let added = parse_date(parts.next()?)?;
        let until = match parts.next() {
            Some(p) => Some(parse_date(p.strip_prefix("until ")?)?),
            None => None,
        };
        if parts.next().is_some() {
            return None;
        }
        Some(Note { id, added, until, text: text.trim_end().to_string() })
    }
}

pub fn fmt_date(d: NaiveDate) -> String {
    d.format(DATE_FMT).to_string()
}

fn parse_date(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s.trim(), "%b %d, %Y").ok()
}

/// Accepts 2026-12-31, 12/31/2026 and "Dec 31, 2026".
pub fn parse_user_date(s: &str) -> Option<NaiveDate> {
    let s = s.trim();
    NaiveDate::parse_from_str(s, "%Y-%m-%d").ok().or_else(|| NaiveDate::parse_from_str(s, "%m/%d/%Y").ok()).or_else(|| parse_date(s))
}

#[derive(Debug, PartialEq)]
pub enum Error {
    /// Start marker without an end marker, two blocks, or an end before the start.
    BrokenMarkers(String),
    /// A line inside the block that is not a note, heading or preamble.
    UnknownLine(usize, String),
    NoSuchNote(u32),
    BadText(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Error::BrokenMarkers(why) => write!(f, "the notes block in the file is damaged: {why}. Fix the markers by hand or restore the backup."),
            Error::UnknownLine(n, l) => write!(f, "line {n} inside the notes block is not a note: \"{l}\". Move it outside the block, then try again."),
            Error::NoSuchNote(id) => write!(f, "no note n{id}. `broadcast list` shows the ids."),
            Error::BadText(why) => write!(f, "{why}"),
        }
    }
}

/// A CLAUDE.md split around the notes block.
#[derive(Debug)]
pub struct Doc {
    before: String,
    after: String,
    had_block: bool,
    newline: &'static str,
    /// Decides the heading and preamble written; parsing accepts any scope's.
    pub scope: Scope,
    pub notes: Vec<Note>,
}

impl Doc {
    pub fn parse(src: &str) -> Result<Doc, Error> {
        let newline = if src.contains("\r\n") { "\r\n" } else { "\n" };
        let starts: Vec<usize> = src.match_indices(START_PREFIX).map(|(i, _)| i).collect();
        let ends: Vec<usize> = src.match_indices(END).map(|(i, _)| i).collect();
        match (starts.len(), ends.len()) {
            (0, 0) => return Ok(Doc { before: src.to_string(), after: String::new(), had_block: false, newline, scope: Scope::User, notes: vec![] }),
            (1, 1) if starts[0] < ends[0] => {}
            (1, 0) => return Err(Error::BrokenMarkers("the start marker has no end marker".into())),
            (0, 1) => return Err(Error::BrokenMarkers("the end marker has no start marker".into())),
            (1, 1) => return Err(Error::BrokenMarkers("the end marker comes before the start marker".into())),
            _ => return Err(Error::BrokenMarkers("there is more than one notes block".into())),
        }
        let (s, e) = (starts[0], ends[0]);
        // The block runs from the start of the start marker's line to the end of the end marker's line.
        let block_start = src[..s].rfind('\n').map_or(0, |i| i + 1);
        let end_line_end = src[e..].find('\n').map_or(src.len(), |i| e + i + 1);
        let inner_from = src[s..].find('\n').map_or(src.len(), |i| s + i + 1);
        let inner = if inner_from <= e { &src[inner_from..e] } else { "" };
        let first_line = src[..block_start].matches('\n').count() + 2;
        let mut notes = Vec::new();
        for (i, raw) in inner.lines().enumerate() {
            let line = raw.trim_end_matches('\r');
            if line.trim().is_empty() || is_frame_line(line) || line == NO_NOTES {
                continue;
            }
            match Note::parse(line) {
                Some(n) => notes.push(n),
                None => return Err(Error::UnknownLine(first_line + i, line.to_string())),
            }
        }
        Ok(Doc { before: src[..block_start].to_string(), after: src[end_line_end..].to_string(), had_block: true, newline, scope: Scope::User, notes })
    }

    pub fn has_block(&self) -> bool {
        self.had_block
    }

    /// The block as it is written to the file, markers included, ending in a newline.
    pub fn block(&self) -> String {
        let nl = self.newline;
        let (heading, preamble) = (self.scope.heading(), self.scope.preamble());
        let mut out = format!("{START}{nl}{heading}{nl}{nl}{preamble}{nl}{nl}");
        for n in &self.notes {
            out.push_str(&n.line());
            out.push_str(nl);
        }
        if self.notes.is_empty() {
            out.push_str(NO_NOTES);
            out.push_str(nl);
        }
        out.push_str(END);
        out.push_str(nl);
        out
    }

    pub fn render(&self) -> String {
        let nl = self.newline;
        if self.had_block {
            return format!("{}{}{}", self.before, self.block(), self.after);
        }
        // First write: append after the user's own text, one blank line between.
        let mut before = self.before.clone();
        if !before.is_empty() {
            while before.ends_with('\n') || before.ends_with('\r') {
                before.pop();
            }
            before.push_str(nl);
            before.push_str(nl);
        }
        format!("{before}{}", self.block())
    }

    pub fn next_id(&self) -> u32 {
        self.notes.iter().map(|n| n.id).max().unwrap_or(0) + 1
    }

    pub fn add(&mut self, text: &str, today: NaiveDate, until: Option<NaiveDate>) -> Result<u32, Error> {
        let id = self.next_id();
        self.add_with_id(id, text, today, until)?;
        Ok(id)
    }

    /// Adds under a given id, so every folder of a project gets the same one.
    pub fn add_with_id(&mut self, id: u32, text: &str, today: NaiveDate, until: Option<NaiveDate>) -> Result<(), Error> {
        let text = clean_text(text)?;
        check_until(until, today)?;
        self.notes.push(Note { id, added: today, until, text });
        Ok(())
    }

    /// The notes that still apply today.
    pub fn live(&self, today: NaiveDate) -> Vec<&Note> {
        self.notes.iter().filter(|n| !n.expired(today)).collect()
    }

    pub fn edit(&mut self, id: u32, text: Option<&str>, until: Option<Option<NaiveDate>>, today: NaiveDate) -> Result<(), Error> {
        let text = text.map(clean_text).transpose()?;
        if let Some(u) = until {
            check_until(u, today)?;
        }
        let note = self.notes.iter_mut().find(|n| n.id == id).ok_or(Error::NoSuchNote(id))?;
        if let Some(t) = text {
            note.text = t;
        }
        if let Some(u) = until {
            note.until = u;
        }
        Ok(())
    }

    pub fn remove(&mut self, id: u32) -> Result<Note, Error> {
        let i = self.notes.iter().position(|n| n.id == id).ok_or(Error::NoSuchNote(id))?;
        Ok(self.notes.remove(i))
    }

    pub fn remove_expired(&mut self, today: NaiveDate) -> Vec<Note> {
        let (gone, keep) = self.notes.drain(..).partition(|n| n.expired(today));
        self.notes = keep;
        gone
    }

    /// Plain text for pasting into project instructions elsewhere: live notes only, no markers.
    pub fn paste_text(&self, today: NaiveDate) -> String {
        let live = self.live(today);
        let mut out = format!("{}\n\n{}\n\n", self.scope.heading(), self.scope.preamble());
        for n in &live {
            out.push_str(&n.line());
            out.push('\n');
        }
        if live.is_empty() {
            out.push_str(NO_NOTES);
            out.push('\n');
        }
        out
    }
}

pub fn clean_text(text: &str) -> Result<String, Error> {
    let t = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.is_empty() {
        return Err(Error::BadText("the note is empty.".into()));
    }
    if t.contains(START_PREFIX) || t.contains(END) {
        return Err(Error::BadText("a note cannot contain the block's markers.".into()));
    }
    Ok(t)
}

pub fn check_until(until: Option<NaiveDate>, today: NaiveDate) -> Result<(), Error> {
    match until {
        Some(u) if u < today => Err(Error::BadText(format!("the until date {} is in the past.", fmt_date(u)))),
        _ => Ok(()),
    }
}

/// Line diff of two texts (longest common subsequence), as "- " / "+ " lines with two lines of context.
pub fn diff(old: &str, new: &str) -> String {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    let (n, m) = (a.len(), b.len());
    let mut lcs = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i][j] = if a[i] == b[j] { lcs[i + 1][j + 1] + 1 } else { lcs[i + 1][j].max(lcs[i][j + 1]) };
        }
    }
    let mut ops: Vec<(char, &str)> = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < n || j < m {
        if i < n && j < m && a[i] == b[j] {
            ops.push((' ', a[i]));
            i += 1;
            j += 1;
        } else if i < n && (j == m || lcs[i + 1][j] >= lcs[i][j + 1]) {
            ops.push(('-', a[i]));
            i += 1;
        } else {
            ops.push(('+', b[j]));
            j += 1;
        }
    }
    let changed: Vec<usize> = ops.iter().enumerate().filter(|(_, o)| o.0 != ' ').map(|(k, _)| k).collect();
    let mut out = String::new();
    let mut last_shown: Option<usize> = None;
    for (k, (op, line)) in ops.iter().enumerate() {
        let near = changed.iter().any(|&c| c.abs_diff(k) <= 2);
        if !near {
            continue;
        }
        if let Some(l) = last_shown
            && k > l + 1
        {
            out.push_str("  ...\n");
        }
        out.push_str(&format!("{op} {}\n", line.trim_end_matches('\r')));
        last_shown = Some(k);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        parse_user_date(s).unwrap()
    }

    #[test]
    fn keeps_outside_text_byte_for_byte_with_crlf() {
        let src = "# Mine\r\n\r\nRule one.\r\n";
        let mut doc = Doc::parse(src).unwrap();
        doc.add("Hello", d("2026-12-16"), None).unwrap();
        let out = doc.render();
        assert!(out.starts_with("# Mine\r\n\r\nRule one.\r\n\r\n<!-- broadcast:start"));
        assert!(!out.replace("\r\n", "").contains('\n'), "mixed line endings");
        let again = Doc::parse(&out).unwrap();
        assert_eq!(again.render(), out);
        let tail = format!("{out}\r\nAfter.\r\n");
        let mut doc = Doc::parse(&tail).unwrap();
        doc.remove(1).unwrap();
        assert!(doc.render().starts_with("# Mine\r\n\r\nRule one.\r\n\r\n<!--"));
        assert!(doc.render().ends_with(&format!("{END}\r\n\r\nAfter.\r\n")));
    }

    #[test]
    fn note_round_trips_with_and_without_until() {
        for until in [None, Some(d("2026-12-31"))] {
            let n = Note { id: 7, added: d("2026-01-05"), until, text: "Use the · dot and ] bracket".into() };
            assert_eq!(Note::parse(&n.line()), Some(n.clone()));
        }
    }

    #[test]
    fn damaged_markers_are_refused() {
        assert!(matches!(Doc::parse(&format!("{START}\nx\n")), Err(Error::BrokenMarkers(_))));
        assert!(matches!(Doc::parse(&format!("{END}\n{START}\n")), Err(Error::BrokenMarkers(_))));
        assert!(matches!(Doc::parse(&format!("{START}\n{END}\n{START}\n{END}\n")), Err(Error::BrokenMarkers(_))));
        assert!(matches!(Doc::parse(&format!("{START}\nhand edit\n{END}\n")), Err(Error::UnknownLine(2, _))));
    }

    #[test]
    fn expired_notes_leave_paste_text_and_can_be_cleared() {
        let mut doc = Doc::parse("").unwrap();
        doc.add("old", d("2026-12-01"), Some(d("2026-12-02"))).unwrap();
        doc.add("new", d("2026-12-01"), None).unwrap();
        let today = d("2026-12-16");
        assert!(!doc.paste_text(today).contains("old"));
        assert!(doc.paste_text(today).contains("new"));
        assert_eq!(doc.remove_expired(today).len(), 1);
        assert_eq!(doc.notes.len(), 1);
    }

    #[test]
    fn ids_are_never_reused_after_the_highest_is_removed_then_readded() {
        let mut doc = Doc::parse("").unwrap();
        let t = d("2026-12-16");
        doc.add("a", t, None).unwrap();
        doc.add("b", t, None).unwrap();
        doc.remove(1).unwrap();
        assert_eq!(doc.add("c", t, None).unwrap(), 3);
    }

    #[test]
    fn project_block_has_its_own_heading_and_reads_back_under_any_scope() {
        let mut doc = Doc::parse("# Repo rules\n").unwrap();
        doc.scope = Scope::Project("Local Office".into());
        doc.add_with_id(4, "Ship Friday", d("2026-12-16"), None).unwrap();
        let out = doc.render();
        assert!(out.contains("\n## Notes for the Local Office project\n"));
        assert!(out.contains("every folder of the Local Office project."));
        assert!(out.contains("- [n4 · Dec 16, 2026] Ship Friday\n"));
        let mut again = Doc::parse(&out).unwrap();
        assert_eq!(again.notes.len(), 1);
        again.scope = Scope::Project("Office".into());
        assert!(again.render().contains("## Notes for the Office project"));
        assert!(matches!(Doc::parse(&format!("{START}\n## Notes for the  project\n{END}\n")), Err(Error::UnknownLine(..))));
        assert!(doc.paste_text(d("2026-12-16")).starts_with("## Notes for the Local Office project\n"));
    }

    #[test]
    fn diff_shows_only_changes_with_context() {
        let out = diff("a\nb\nc\nd\ne\nf\ng\n", "a\nb\nc\nX\ne\nf\ng\n");
        assert_eq!(out, "  b\n  c\n- d\n+ X\n  e\n  f\n");
    }
}
