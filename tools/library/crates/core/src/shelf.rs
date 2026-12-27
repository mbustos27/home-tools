//! The shelf list: what the library is meant to hold, one CSV row per thing to fetch. It is the wish list; the manifest is what is actually on the drive. `library plan` lays one against the other.
//! Columns, in order: id, shelf, name, method, url, bytes, basis, note, dest, sum. `bytes` is an estimate (listings round sizes); the real size is recorded when the file is added.
use crate::basis::Basis;
use crate::manifest::Problem;
use crate::rel;
use std::collections::HashSet;

pub const HEADER: [&str; 10] = ["id", "shelf", "name", "method", "url", "bytes", "basis", "note", "dest", "sum"];

/// How an item is obtained. The planner only describes; nothing here fetches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// One file over http(s).
    Download,
    /// A folder tree from an rsync server the owner publishes.
    Rsync,
    /// A website copy made politely (robots.txt, rate limit) where the site invites it.
    Mirror,
    /// Needs a person to look first: no address yet, or terms not settled.
    Manual,
}

impl Method {
    pub fn as_str(self) -> &'static str {
        match self {
            Method::Download => "download",
            Method::Rsync => "rsync",
            Method::Mirror => "mirror",
            Method::Manual => "manual",
        }
    }

    pub fn parse(text: &str) -> Option<Method> {
        [Method::Download, Method::Rsync, Method::Mirror, Method::Manual].into_iter().find(|m| m.as_str() == text)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub id: String,
    pub shelf: String,
    pub name: String,
    pub method: Method,
    pub url: String,
    pub bytes: Option<u64>,
    pub basis: Basis,
    pub note: String,
    /// Under the library root: the file for a download, the folder for rsync and mirror. `/`-separated, no trailing slash.
    pub dest: String,
    /// Address of a checksum file the owner publishes for this item, or empty.
    pub sum: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shelves {
    pub items: Vec<Item>,
}

fn is_slug(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'_' || c == b'.')
}

fn scheme_ok(method: Method, url: &str) -> bool {
    match method {
        Method::Download | Method::Mirror => url.starts_with("https://") || url.starts_with("http://"),
        Method::Rsync => url.starts_with("rsync://"),
        Method::Manual => true,
    }
}

/// Reads a shelf list. Empty text is an empty list. Every bad row is reported with its line; a list with any problem is refused whole, so a plan is never built from half of one.
pub fn parse(text: &str) -> Result<Shelves, Vec<Problem>> {
    if text.trim().is_empty() {
        return Ok(Shelves::default());
    }
    let mut reader = csv::ReaderBuilder::new().flexible(true).from_reader(text.as_bytes());
    let header = reader.headers().map_err(|e| vec![Problem { line: 1, why: format!("the header cannot be read: {e}") }])?;
    if header.iter().ne(HEADER.iter().copied()) {
        return Err(vec![Problem { line: 1, why: format!("the header must be exactly: {}", HEADER.join(",")) }]);
    }
    let mut shelves = Shelves::default();
    let mut problems = Vec::new();
    let (mut ids, mut dests) = (HashSet::new(), HashSet::new());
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
            bad("id must be lowercase letters, digits, - _ . and not empty".into());
        } else if !ids.insert(col(0).to_string()) {
            bad(format!("id {} is used twice", col(0)));
        }
        if !is_slug(col(1)) {
            bad("shelf must be lowercase letters, digits, - _ . and not empty".into());
        }
        if col(2).is_empty() {
            bad("name is empty".into());
        }
        let method = Method::parse(col(3));
        if method.is_none() {
            bad(format!("method {:?} is not one of: download, rsync, mirror, manual", col(3)));
        }
        if let Some(m) = method {
            if m != Method::Manual && col(4).is_empty() {
                bad(format!("a {} item needs a url", m.as_str()));
            } else if !col(4).is_empty() && !scheme_ok(m, col(4)) {
                bad(format!("a {} url must start with {}", m.as_str(), if m == Method::Rsync { "rsync://" } else { "https:// or http://" }));
            }
        }
        let bytes = if col(5).is_empty() {
            None
        } else {
            let parsed = col(5).parse::<u64>().ok();
            if parsed.is_none() {
                bad("bytes must be a whole number or empty".into());
            }
            parsed
        };
        let basis = Basis::parse(col(6));
        if basis.is_none() {
            bad(format!("basis {:?} is not one of: {}", col(6), Basis::ALL.map(Basis::as_str).join(", ")));
        }
        let dest_text = if method.is_some_and(|m| m != Method::Download) { col(8).strip_suffix('/').unwrap_or(col(8)) } else { col(8) };
        let dest = match rel::normalize(dest_text) {
            Ok(d) => Some(d),
            Err(why) => {
                bad(format!("dest: {why}"));
                None
            }
        };
        if let Some(d) = &dest
            && !dests.insert(rel::key(d))
        {
            bad(format!("dest {d} is used twice"));
        }
        if !col(9).is_empty() && !(col(9).starts_with("https://") || col(9).starts_with("http://")) {
            bad("sum must be empty or an http(s) address".into());
        }
        if problems.len() > before {
            continue;
        }
        let (Some(method), Some(basis), Some(dest)) = (method, basis, dest) else { continue };
        shelves.items.push(Item {
            id: col(0).to_string(),
            shelf: col(1).to_string(),
            name: col(2).to_string(),
            method,
            url: col(4).to_string(),
            bytes,
            basis,
            note: col(7).to_string(),
            dest,
            sum: col(9).to_string(),
        });
    }
    if problems.is_empty() { Ok(shelves) } else { Err(problems) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: &str = "id,shelf,name,method,url,bytes,basis,note,dest,sum\n";

    fn row(id: &str, method: &str, url: &str, bytes: &str, dest: &str) -> String {
        format!("{id},core,Name {id},{method},{url},{bytes},cc-by-sa,\"a note, with a comma\",{dest},\n")
    }

    #[test]
    fn a_good_list_parses_with_each_method() {
        let text = format!(
            "{H}{}{}{}{}",
            row("a", "download", "https://x.org/a.zim", "100", "zim/a.zim"),
            row("b", "rsync", "rsync://x.org/b/", "", "books/b/"),
            row("c", "mirror", "https://x.org/c/", "5", "books/c"),
            row("d", "manual", "", "", "books/d")
        );
        let s = parse(&text).unwrap();
        assert_eq!(s.items.len(), 4);
        assert_eq!(s.items[0].bytes, Some(100));
        assert_eq!(s.items[1].bytes, None);
        assert_eq!(s.items[1].dest, "books/b");
        assert_eq!(s.items[0].note, "a note, with a comma");
        assert_eq!(s.items[3].method, Method::Manual);
    }

    #[test]
    fn empty_text_is_an_empty_list() {
        assert_eq!(parse("").unwrap(), Shelves::default());
    }

    #[test]
    fn the_header_must_match_exactly() {
        assert_eq!(parse("id,shelf\n").unwrap_err()[0].line, 1);
    }

    #[test]
    fn every_bad_row_is_reported_with_its_line() {
        let text = format!(
            "{H}{}{}{}{}{}{}",
            row("Bad Id", "download", "https://x.org/a", "1", "zim/a"),
            row("e", "fetch", "https://x.org/a", "1", "zim/e"),
            row("f", "download", "", "1", "zim/f"),
            row("g", "download", "ftp://x.org/a", "1", "zim/g"),
            row("h", "download", "https://x.org/h", "lots", "zim/h"),
            row("i", "download", "https://x.org/i", "1", "../escape")
        );
        let lines: Vec<u64> = parse(&text).unwrap_err().iter().map(|p| p.line).collect();
        assert_eq!(lines, vec![2, 3, 4, 5, 6, 7]);
    }

    #[test]
    fn a_rsync_item_needs_an_rsync_address_and_a_download_needs_http() {
        assert!(parse(&format!("{H}{}", row("a", "rsync", "https://x.org/a", "", "books/a"))).is_err());
        assert!(parse(&format!("{H}{}", row("a", "download", "rsync://x.org/a", "", "zim/a"))).is_err());
    }

    #[test]
    fn a_manual_item_may_have_no_address_but_a_download_may_not() {
        assert!(parse(&format!("{H}{}", row("a", "manual", "", "", "books/a"))).is_ok());
        assert!(parse(&format!("{H}{}", row("a", "download", "", "", "zim/a"))).is_err());
    }

    #[test]
    fn ids_and_destinations_may_not_repeat_even_in_another_letter_case() {
        let dup_id = format!("{H}{}{}", row("a", "download", "https://x.org/1", "1", "zim/1"), row("a", "download", "https://x.org/2", "1", "zim/2"));
        assert!(parse(&dup_id).unwrap_err()[0].why.contains("used twice"));
        let dup_dest = format!("{H}{}{}", row("a", "download", "https://x.org/1", "1", "zim/X.zim"), row("b", "download", "https://x.org/2", "1", "zim/x.ZIM"));
        assert!(parse(&dup_dest).unwrap_err()[0].why.contains("dest"));
    }

    #[test]
    fn a_download_destination_cannot_end_in_a_slash_but_a_folder_can() {
        assert!(parse(&format!("{H}{}", row("a", "download", "https://x.org/a", "1", "zim/a/"))).is_err());
        assert!(parse(&format!("{H}{}", row("a", "mirror", "https://x.org/a", "1", "books/a/"))).is_ok());
    }

    #[test]
    fn a_checksum_address_must_be_http() {
        let text = format!("{H}a,core,A,download,https://x.org/a,1,cc0,,zim/a,ftp://x.org/a.sha256\n");
        assert!(parse(&text).unwrap_err()[0].why.contains("sum"));
        let ok = format!("{H}a,core,A,download,https://x.org/a,1,cc0,,zim/a,https://x.org/a.sha256\n");
        assert_eq!(parse(&ok).unwrap().items[0].sum, "https://x.org/a.sha256");
    }
}
