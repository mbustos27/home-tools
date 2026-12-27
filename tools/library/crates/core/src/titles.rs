//! Reader-facing names for shelves. The shelf list names a shelf by an id (`core`, `novels`) that is for the program; this optional file gives each id a title and a line saying what is on it, so the
//! window can show "Reference works" instead of "core". Columns, in order: shelf, title, about. A shelf with no row keeps showing its id.
use crate::manifest::Problem;
use std::collections::HashSet;

pub const HEADER: [&str; 3] = ["shelf", "title", "about"];
pub const MAX_TITLE: usize = 60;
pub const MAX_ABOUT: usize = 200;
/// The shelf button that shows every shelf; no shelf may take its name.
pub const ALL_SHELVES: &str = "All shelves";

/// Characters that are not "control" to Rust but change how text is laid out (direction overrides and isolates, line and paragraph separators): a title could reverse the text beside it.
fn is_layout_control(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{2028}' | '\u{2029}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShelfTitle {
    pub id: String,
    pub title: String,
    pub about: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Titles {
    pub shelves: Vec<ShelfTitle>,
}

impl Titles {
    pub fn get(&self, id: &str) -> Option<&ShelfTitle> {
        self.shelves.iter().find(|s| s.id == id)
    }
}

fn is_slug(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'_' || c == b'.')
}

/// Reads the titles file. Empty text is no titles. Every bad row is reported with its line, and a file with any problem is refused whole.
pub fn parse(text: &str) -> Result<Titles, Vec<Problem>> {
    if text.trim().is_empty() {
        return Ok(Titles::default());
    }
    let mut reader = csv::ReaderBuilder::new().flexible(true).from_reader(text.as_bytes());
    let header = reader.headers().map_err(|e| vec![Problem { line: 1, why: format!("the header cannot be read: {e}") }])?;
    if header.iter().ne(HEADER.iter().copied()) {
        return Err(vec![Problem { line: 1, why: format!("the header must be exactly: {}", HEADER.join(",")) }]);
    }
    let mut titles = Titles::default();
    let mut problems = Vec::new();
    let mut seen = HashSet::new();
    let mut shown = HashSet::new();
    for record in reader.records() {
        let record = match record {
            Ok(r) => r,
            Err(e) => {
                problems.push(Problem { line: e.position().map_or(0, |p| p.line()), why: e.to_string() });
                continue;
            }
        };
        let line = record.position().map_or(0, |p| p.line());
        if record.len() != HEADER.len() {
            problems.push(Problem { line, why: format!("expected {} columns, found {}", HEADER.len(), record.len()) });
            continue;
        }
        let col = |i: usize| record.get(i).unwrap_or("").trim();
        let before = problems.len();
        let mut bad = |why: String| problems.push(Problem { line, why });
        if !is_slug(col(0)) {
            bad("shelf must be lowercase letters, digits, - _ . and not empty".into());
        } else if !seen.insert(col(0).to_string()) {
            bad(format!("shelf {} is titled twice", col(0)));
        }
        if col(1).is_empty() {
            bad("title is empty".into());
        } else if col(1).chars().count() > MAX_TITLE {
            bad(format!("title is longer than {MAX_TITLE} characters"));
        } else if col(1).eq_ignore_ascii_case(ALL_SHELVES) {
            bad(format!("title {ALL_SHELVES:?} is the name of the button that shows every shelf"));
        } else if !shown.insert(col(1).to_lowercase()) {
            bad(format!("title {:?} is used by another shelf; two shelf buttons would read the same", col(1)));
        }
        if col(2).chars().count() > MAX_ABOUT {
            bad(format!("about is longer than {MAX_ABOUT} characters"));
        }
        if col(1).chars().chain(col(2).chars()).any(|c| c.is_control() || is_layout_control(c)) {
            bad("title and about must be plain text on one line".into());
        }
        if problems.len() == before {
            titles.shelves.push(ShelfTitle { id: col(0).to_string(), title: col(1).to_string(), about: col(2).to_string() });
        }
    }
    if problems.is_empty() { Ok(titles) } else { Err(problems) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "shelf,title,about\n";

    #[test]
    fn titles_are_read_in_order_and_found_by_id() {
        let t = parse(&format!("{HEAD}core,Reference,\"Wikipedia, wikis and guides\"\nnovels,Novels,Books and archives\n")).unwrap();
        assert_eq!(t.shelves.len(), 2);
        assert_eq!(t.get("core").unwrap().title, "Reference");
        assert_eq!(t.get("core").unwrap().about, "Wikipedia, wikis and guides");
        assert_eq!(t.get("novels").unwrap().title, "Novels");
        assert!(t.get("optional").is_none());
    }

    #[test]
    fn an_empty_file_is_no_titles_and_a_wrong_header_is_refused() {
        assert_eq!(parse("").unwrap(), Titles::default());
        assert_eq!(parse("  \n").unwrap(), Titles::default());
        assert!(parse("id,title,about\n").unwrap_err()[0].why.contains("header must be exactly"));
        assert!(parse("shelf,title\n").unwrap_err()[0].why.contains("header must be exactly"));
    }

    #[test]
    fn every_bad_row_is_reported_with_its_line_and_the_file_is_refused_whole() {
        let long = "x".repeat(MAX_TITLE + 1);
        let longer = "y".repeat(MAX_ABOUT + 1);
        let text = format!("{HEAD}core,Fine,ok\nBad Id,Title,a\ncore,Again,a\nempty,,a\nlong,{long},a\nabout,T,{longer}\nshort,only\ntab,T\u{1},a\n");
        let problems = parse(&text).unwrap_err();
        let by_line: Vec<(u64, String)> = problems.iter().map(|p| (p.line, p.why.clone())).collect();
        assert!(by_line.iter().any(|(l, w)| *l == 3 && w.contains("lowercase")), "{by_line:?}");
        assert!(by_line.iter().any(|(l, w)| *l == 4 && w.contains("titled twice")));
        assert!(by_line.iter().any(|(l, w)| *l == 5 && w.contains("title is empty")));
        assert!(by_line.iter().any(|(l, w)| *l == 6 && w.contains("longer than 60")));
        assert!(by_line.iter().any(|(l, w)| *l == 7 && w.contains("longer than 200")));
        assert!(by_line.iter().any(|(l, w)| *l == 8 && w.contains("expected 3 columns")));
    }

    #[test]
    fn two_shelves_cannot_share_a_title_and_none_can_be_called_all_shelves() {
        let problems = parse(&format!("{HEAD}core,Reference,a\nnovels,reference,b\nmore,All Shelves,c\n")).unwrap_err();
        let by_line: Vec<(u64, String)> = problems.iter().map(|p| (p.line, p.why.clone())).collect();
        assert!(by_line.iter().any(|(l, w)| *l == 3 && w.contains("used by another shelf")), "{by_line:?}");
        assert!(by_line.iter().any(|(l, w)| *l == 4 && w.contains("every shelf")), "{by_line:?}");
        assert_eq!(problems.len(), 2);
    }

    #[test]
    fn direction_overrides_and_separators_are_refused_like_control_characters() {
        for bad in ['\u{202E}', '\u{202A}', '\u{2066}', '\u{2069}', '\u{200F}', '\u{061C}', '\u{2028}', '\u{2029}'] {
            let in_title = parse(&format!("{HEAD}core,Ref{bad}erence,a\n"));
            assert!(in_title.unwrap_err()[0].why.contains("plain text on one line"), "{bad:?} in a title");
            let in_about = parse(&format!("{HEAD}core,Reference,ab{bad}c\n"));
            assert!(in_about.unwrap_err()[0].why.contains("plain text on one line"), "{bad:?} in an about");
        }
        assert!(parse(&format!("{HEAD}core,\u{65e5}\u{672c}\u{8a9e} and caf\u{e9},ok\n")).is_ok(), "ordinary non-ASCII text is fine");
    }

    #[test]
    fn a_control_character_in_a_title_is_refused() {
        let problems = parse(&format!("{HEAD}core,\"Two\nlines\",a\n")).unwrap_err();
        assert!(problems[0].why.contains("plain text on one line"));
    }

    #[test]
    fn the_bundled_titles_file_parses_and_covers_the_starter_shelves() {
        let titles = parse(include_str!("../../../shelves/titles.csv")).unwrap();
        let shelves = crate::shelf::parse(include_str!("../../../shelves/starter.csv")).unwrap();
        let mut ids: Vec<&str> = shelves.items.iter().map(|i| i.shelf.as_str()).collect();
        ids.sort();
        ids.dedup();
        for id in ids {
            assert!(titles.get(id).is_some(), "the starter shelf list uses shelf {id} but titles.csv does not name it");
        }
    }
}
