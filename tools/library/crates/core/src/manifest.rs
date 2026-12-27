//! The manifest: one CSV row per item in the library, the single record of where it came from and why it may be held. Plain CSV so it opens in a spreadsheet and survives the tool.
//! Columns, in order: path, sha256, bytes, source, basis, note, checked, added. Rows are written sorted by path; a file with a problem is refused whole, never half-read.
use crate::basis::Basis;
use crate::date::Date;
use crate::rel;
use std::collections::HashSet;

pub const HEADER: [&str; 8] = ["path", "sha256", "bytes", "source", "basis", "note", "checked", "added"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Relative to the library root, `/`-separated (see `rel::normalize`).
    pub path: String,
    /// 64 lowercase hex characters.
    pub sha256: String,
    pub bytes: u64,
    /// Where it was fetched from: a URL, or `local` for something made here.
    pub source: String,
    pub basis: Basis,
    /// Free text: which edition, which license version, why the basis holds.
    pub note: String,
    /// When the basis was last looked at.
    pub checked: Date,
    pub added: Date,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Manifest {
    pub entries: Vec<Entry>,
}

/// One thing wrong with a manifest file, with the line to look at (1 is the header).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub line: u64,
    pub why: String,
}

fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

impl Manifest {
    pub fn find(&self, path: &str) -> Option<&Entry> {
        let key = rel::key(path);
        self.entries.iter().find(|e| rel::key(&e.path) == key)
    }

    /// Adds a row, keeping the list sorted by path. A path already listed (in any letter case) is refused.
    pub fn insert(&mut self, entry: Entry) -> Result<(), String> {
        if self.find(&entry.path).is_some() {
            return Err(format!("{} is already listed", entry.path));
        }
        self.entries.push(entry);
        self.entries.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(())
    }
}

/// Reads a manifest. Empty text is an empty manifest (a library that has none yet); anything else must carry the exact header. Every bad row is reported, not just the first.
pub fn parse(text: &str) -> Result<Manifest, Vec<Problem>> {
    if text.trim().is_empty() {
        return Ok(Manifest::default());
    }
    let mut reader = csv::ReaderBuilder::new().flexible(true).from_reader(text.as_bytes());
    let header = reader.headers().map_err(|e| vec![Problem { line: 1, why: format!("the header cannot be read: {e}") }])?;
    if header.iter().ne(HEADER.iter().copied()) {
        return Err(vec![Problem { line: 1, why: format!("the header must be exactly: {}", HEADER.join(",")) }]);
    }
    let mut manifest = Manifest::default();
    let mut problems = Vec::new();
    let mut seen = HashSet::new();
    for record in reader.records() {
        let record = match record {
            Ok(r) => r,
            Err(e) => {
                problems.push(Problem { line: e.position().map_or(0, |p| p.line()), why: e.to_string() });
                continue;
            }
        };
        let line = record.position().map_or(0, |p| p.line());
        let mut bad = |why: String| problems.push(Problem { line, why });
        if record.len() != HEADER.len() {
            bad(format!("expected {} columns, found {}", HEADER.len(), record.len()));
            continue;
        }
        let col = |i: usize| record.get(i).unwrap_or("");
        let path = match rel::normalize(col(0)) {
            Ok(p) if p == col(0) => p,
            Ok(p) => {
                bad(format!("path must be written with / and no leading ./ — use {p}"));
                continue;
            }
            Err(why) => {
                bad(format!("path: {why}"));
                continue;
            }
        };
        let before = problems.len();
        if !is_sha256(col(1)) {
            problems.push(Problem { line, why: "sha256 must be 64 lowercase hex characters".into() });
        }
        let bytes = col(2).parse::<u64>().map_err(|_| problems.push(Problem { line, why: "bytes must be a whole number".into() })).ok();
        if col(3).trim().is_empty() {
            problems.push(Problem { line, why: "source is empty (use local for something made here)".into() });
        }
        let basis = Basis::parse(col(4))
            .ok_or_else(|| problems.push(Problem { line, why: format!("basis {:?} is not one of: {}", col(4), Basis::ALL.map(Basis::as_str).join(", ")) }))
            .ok();
        let checked = Date::parse(col(6)).ok_or_else(|| problems.push(Problem { line, why: "checked must be YYYY-MM-DD".into() })).ok();
        let added = Date::parse(col(7)).ok_or_else(|| problems.push(Problem { line, why: "added must be YYYY-MM-DD".into() })).ok();
        if !seen.insert(rel::key(&path)) {
            problems.push(Problem { line, why: format!("{path} is listed twice (letter case does not make a second file)") });
        }
        if problems.len() > before {
            continue;
        }
        let (Some(bytes), Some(basis), Some(checked), Some(added)) = (bytes, basis, checked, added) else { continue };
        manifest.entries.push(Entry { path, sha256: col(1).to_string(), bytes, source: col(3).to_string(), basis, note: col(5).to_string(), checked, added });
    }
    if problems.is_empty() { Ok(manifest) } else { Err(problems) }
}

/// The file's text, sorted by path, header first. `parse(render(m))` gives `m` back.
pub fn render(manifest: &Manifest) -> String {
    let mut writer = csv::WriterBuilder::new().from_writer(Vec::new());
    let write = |w: &mut csv::Writer<Vec<u8>>, row: [&str; 8]| w.write_record(row).expect("writing to memory cannot fail");
    write(&mut writer, HEADER);
    let mut entries: Vec<&Entry> = manifest.entries.iter().collect();
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    for e in entries {
        write(&mut writer, [&e.path, &e.sha256, &e.bytes.to_string(), &e.source, e.basis.as_str(), &e.note, &e.checked.to_string(), &e.added.to_string()]);
    }
    String::from_utf8(writer.into_inner().expect("flushing memory cannot fail")).expect("the rows were built from strings")
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: &str = "path,sha256,bytes,source,basis,note,checked,added\n";
    const HASH: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn entry(path: &str) -> Entry {
        Entry {
            path: path.into(),
            sha256: HASH.into(),
            bytes: 10,
            source: "https://example.org/x".into(),
            basis: Basis::PublicDomain,
            note: "1920 edition, \"first\" printing, with a comma".into(),
            checked: Date::parse("2026-10-30").unwrap(),
            added: Date::parse("2026-10-30").unwrap(),
        }
    }

    #[test]
    fn empty_text_is_an_empty_manifest() {
        assert_eq!(parse("").unwrap(), Manifest::default());
        assert_eq!(parse("  \n").unwrap(), Manifest::default());
    }

    #[test]
    fn a_manifest_round_trips_with_awkward_notes_and_sorts_by_path() {
        let mut m = Manifest::default();
        m.insert(entry("b/two.epub")).unwrap();
        m.insert(entry("a/one.epub")).unwrap();
        let text = render(&m);
        assert!(text.starts_with(H));
        assert!(text.find("a/one.epub").unwrap() < text.find("b/two.epub").unwrap());
        assert_eq!(parse(&text).unwrap(), m);
    }

    #[test]
    fn the_header_must_match_exactly() {
        for header in ["path,sha256\n", "sha256,path,bytes,source,basis,note,checked,added\n", "Path,sha256,bytes,source,basis,note,checked,added\n"] {
            let problems = parse(&format!("{header}a,{HASH},1,x,cc0,,2026-01-01,2026-01-01\n")).unwrap_err();
            assert_eq!(problems.len(), 1);
            assert_eq!(problems[0].line, 1);
        }
    }

    #[test]
    fn every_bad_row_is_reported_with_its_line() {
        let text = format!(
            "{H}ok.txt,{HASH},1,x,cc0,,2026-01-01,2026-01-01\nshort.txt,abc,1,x,cc0,,2026-01-01,2026-01-01\nbasis.txt,{HASH},1,x,free,,2026-01-01,2026-01-01\n\
             size.txt,{HASH},many,x,cc0,,2026-01-01,2026-01-01\nwhen.txt,{HASH},1,x,cc0,,Jan 1,2026-01-01\nnosource.txt,{HASH},1, ,cc0,,2026-01-01,2026-01-01\n"
        );
        let problems = parse(&text).unwrap_err();
        let lines: Vec<u64> = problems.iter().map(|p| p.line).collect();
        assert_eq!(lines, vec![3, 4, 5, 6, 7]);
    }

    #[test]
    fn a_row_with_the_wrong_column_count_is_refused() {
        let problems = parse(&format!("{H}a.txt,{HASH},1\n")).unwrap_err();
        assert!(problems[0].why.contains("columns"));
    }

    #[test]
    fn upper_case_hashes_and_unnormalised_paths_are_refused() {
        assert!(parse(&format!("{H}a.txt,{},1,x,cc0,,2026-01-01,2026-01-01\n", HASH.to_uppercase())).is_err());
        assert!(parse(&format!("{H}a\\b.txt,{HASH},1,x,cc0,,2026-01-01,2026-01-01\n")).is_err());
        assert!(parse(&format!("{H}../b.txt,{HASH},1,x,cc0,,2026-01-01,2026-01-01\n")).is_err());
    }

    #[test]
    fn a_path_listed_twice_is_refused_even_in_another_letter_case() {
        let problems = parse(&format!("{H}A.txt,{HASH},1,x,cc0,,2026-01-01,2026-01-01\na.TXT,{HASH},1,x,cc0,,2026-01-01,2026-01-01\n")).unwrap_err();
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].line, 3);
        let mut m = Manifest::default();
        m.insert(entry("A.txt")).unwrap();
        assert!(m.insert(entry("a.TXT")).is_err());
    }

    #[test]
    fn find_ignores_letter_case() {
        let mut m = Manifest::default();
        m.insert(entry("Books/A.epub")).unwrap();
        assert!(m.find("books/a.EPUB").is_some());
        assert!(m.find("books/b.epub").is_none());
    }
}
