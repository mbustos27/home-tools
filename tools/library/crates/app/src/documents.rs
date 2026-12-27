//! Archives that are a shelf of PDFs behind a script (Kiwix's zimgit libraries). Their first page is empty until a script fills it from `database.js`, so the reader builds the list from that
//! file itself. No script runs: the file is read as text, and only its quoted strings are used.
use crate::html::{Block, Page, Run, Style};
use crate::reader::Hit;
use std::path::{Path, PathBuf};

pub const LIST_FILE: &str = "database.js";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Document {
    pub title: String,
    /// What it says about itself, when that is more than its title and group again.
    pub about: String,
    /// The part of the file name before its number: "Food Preparation (12).pdf" is in "Food Preparation".
    pub group: String,
    pub path: String,
}

/// The string that starts at `at` (a quote), and where it ends.
fn quoted(text: &[char], at: usize) -> Option<(String, usize)> {
    let quote = text[at];
    let (mut out, mut i) = (String::new(), at + 1);
    loop {
        match *text.get(i)? {
            c if c == quote => return Some((out, i + 1)),
            '\\' => {
                out.push(match *text.get(i + 1)? {
                    'n' | 't' | 'r' => ' ',
                    c => c,
                });
                i += 2;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
}

fn tidy(s: &str) -> String {
    s.replace('_', " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

fn group_of(file: &str) -> String {
    let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
    stem.rsplit_once(" (").filter(|(_, n)| n.ends_with(')')).map_or(stem, |(g, _)| g).trim().to_string()
}

/// The documents listed in `var DATABASE = [{'ti': …, 'dsc': …, 'aut': …, 'fp': [files]}, …]`. An entry without a title or a file is left out.
pub fn parse(text: &str) -> Vec<Document> {
    let text: Vec<char> = text.chars().collect();
    let mut out = vec![];
    let (mut key, mut after_colon, mut in_list) = (String::new(), false, false);
    let (mut title, mut about, mut author, mut files) = (String::new(), String::new(), String::new(), Vec::<String>::new());
    let mut i = 0;
    while i < text.len() {
        match text[i] {
            '\'' | '"' => {
                let Some((s, end)) = quoted(&text, i) else { break };
                if after_colon {
                    match key.as_str() {
                        "ti" => title = s,
                        "dsc" => about = s,
                        "aut" => author = s,
                        "fp" => files.push(s),
                        _ => {}
                    }
                } else {
                    key = s;
                }
                i = end;
                continue;
            }
            ':' => after_colon = true,
            '[' => in_list = true,
            ']' => in_list = false,
            ',' if !in_list => after_colon = false,
            '{' => {
                (key, after_colon, in_list) = (String::new(), false, false);
                (title, about, author, files) = Default::default();
            }
            '}' => {
                let many = files.len() > 1;
                for f in files.drain(..) {
                    let (t, group, mut a) = (tidy(&title), group_of(&f), tidy(&about));
                    if a.eq_ignore_ascii_case(&t) || (!group.is_empty() && a.len() > group.len() && a.starts_with(&group)) {
                        a.clear();
                    }
                    let by = tidy(&author);
                    if !by.is_empty() && by != "Various" {
                        a = if a.is_empty() { by } else { format!("{a} \u{00b7} {by}") };
                    }
                    let t = if t.is_empty() {
                        f.clone()
                    } else if many {
                        format!("{t} ({f})")
                    } else {
                        t
                    };
                    out.push(Document { title: t, about: a, group, path: format!("files/{f}") });
                }
            }
            _ => {}
        }
        i += 1;
    }
    out
}

fn percent(path: &str) -> String {
    path.bytes().map(|b| if b.is_ascii_alphanumeric() || b"/-_.~()".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// The list as a page: a heading per group when there is more than one.
pub fn page(docs: &[Document], title: Option<String>) -> Page {
    let plain = |t: &str| Run::Text(t.to_string(), Style::default());
    let mut blocks = vec![Block::Paragraph(vec![plain(&format!("{} documents. A click opens one in your PDF program.", docs.len()))])];
    let several = docs.iter().any(|d| d.group != docs[0].group);
    let mut group = None;
    for d in docs {
        if several && group != Some(&d.group) {
            blocks.push(Block::Heading(3, vec![plain(&d.group)]));
            group = Some(&d.group);
        }
        let mut runs = vec![Run::Text(d.title.clone(), Style { link: Some(percent(&d.path)), ..Style::default() })];
        if !d.about.is_empty() {
            runs.push(Run::Text(format!("  {}", d.about), Style { small: true, ..Style::default() }));
        }
        blocks.push(Block::Item { depth: 0, marker: "\u{2022}".into(), runs });
    }
    Page { title, blocks, needs_script: false }
}

/// Documents with every typed word somewhere in the title, description or group.
pub fn search(docs: &[Document], query: &str, limit: usize) -> Vec<Hit> {
    let words: Vec<String> = query.to_lowercase().split_whitespace().map(String::from).collect();
    if words.is_empty() {
        return vec![];
    }
    docs.iter()
        .filter(|d| {
            let all = format!("{} {} {}", d.title, d.about, d.group).to_lowercase();
            words.iter().all(|w| all.contains(w))
        })
        .take(limit)
        .map(|d| Hit { path: d.path.clone(), title: d.title.clone() })
        .collect()
}

pub fn is_pdf(path: &str) -> bool {
    path.to_lowercase().ends_with(".pdf")
}

/// Where copies for the PDF program go: this app's own folder under the temp folder, never the library.
pub fn copies_dir() -> PathBuf {
    std::env::temp_dir().join("offline-library-documents")
}

fn safe(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_alphanumeric() || " -_.()".contains(c) { c } else { '-' }).take(120).collect();
    s.trim_matches([' ', '.']).to_string()
}

/// Writes a copy of a PDF for the PDF program to read. Anything that is not really a PDF is refused.
pub fn save_copy(dir: &Path, archive: &str, path: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let start = &bytes[..bytes.len().min(1024)];
    if !start.windows(5).any(|w| w == b"%PDF-") {
        return Err(format!("{name} is not a PDF inside, so it was not opened"));
    }
    let dir = dir.join(safe(archive));
    let to = dir.join(format!("{}.pdf", safe(name.get(..name.len().saturating_sub(4)).unwrap_or(name))));
    // the PDF program may still hold the copy from last time open
    if std::fs::metadata(&to).is_ok_and(|m| m.len() == bytes.len() as u64) {
        return Ok(to);
    }
    std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&to, bytes)).map_err(|e| format!("could not write {}: {e}", to.display()))?;
    Ok(to)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::{Go, follow};

    const LIST: &str = r#"var DATABASE = [
{'_id': '00000', 'ti': 'checklist_1_72_hr._kit', 'dsc': 'Food Preparation : Guides_checklist_1_72_hr._kit', 'aut': 'Various', 'fp': ['Food Preparation (1).pdf']},
{'_id': '00001', 'ti': "It's safe: water, 100% [sic]", 'dsc': 'A field guide to safe: water, 100% [sic]', 'aut': 'US EPA', 'fp': ['Water (2).pdf']},
{'_id': '00002', 'ti': 'don\'t', 'dsc': '', 'aut': '', 'fp': ['Water (3).pdf', 'Water (4).pdf']},
{'_id': '00003', 'ti': 'no file', 'dsc': '', 'aut': '', 'fp': []},
];"#;

    #[test]
    fn the_list_is_read_with_its_quotes_and_odd_titles() {
        let d = parse(LIST);
        assert_eq!(
            d.iter().map(|d| d.title.as_str()).collect::<Vec<_>>(),
            ["checklist 1 72 hr. kit", "It's safe: water, 100% [sic]", "don't (Water (3).pdf)", "don't (Water (4).pdf)"]
        );
        assert_eq!((d[0].about.as_str(), d[0].group.as_str()), ("", "Food Preparation"));
        assert_eq!(d[1].about, "A field guide to safe: water, 100% [sic] \u{00b7} US EPA");
        assert!(parse("").is_empty());
        assert!(parse("var DATABASE = [{'ti': 'cut off").is_empty());
    }

    #[test]
    fn a_click_on_a_listed_document_leads_to_its_file() {
        let docs = parse(LIST);
        let page = page(&docs, None);
        let links: Vec<String> = page
            .blocks
            .iter()
            .filter_map(|b| if let Block::Item { runs, .. } = b { runs.first() } else { None })
            .filter_map(|r| if let Run::Text(_, s) = r { s.link.clone() } else { None })
            .collect();
        assert_eq!(links.len(), docs.len());
        for (l, d) in links.iter().zip(&docs) {
            assert_eq!(follow("home", l), Go::Entry(d.path.clone()));
        }
        assert_eq!(page.blocks.iter().filter(|b| matches!(b, Block::Heading(..))).count(), 2);
    }

    #[test]
    fn any_word_finds_a_document_in_either_order() {
        let docs = parse(LIST);
        assert_eq!(search(&docs, "safe water", 9).len(), 1);
        assert_eq!(search(&docs, "water safe", 9), search(&docs, "safe water", 9));
        assert_eq!(search(&docs, "FOOD kit", 9)[0].path, "files/Food Preparation (1).pdf");
        assert!(search(&docs, "zebra", 9).is_empty());
        assert!(search(&docs, "  ", 9).is_empty());
    }

    #[test]
    fn only_a_real_pdf_is_copied_and_only_into_the_copies_folder() {
        let dir = tempfile::tempdir().unwrap();
        let p = save_copy(dir.path(), "A: b/..", "files/../../x (1).pdf", b"%PDF-1.4 hello").unwrap();
        assert!(p.starts_with(dir.path()) && p.exists(), "{}", p.display());
        assert_eq!(p.file_name().unwrap(), "x (1).pdf");
        assert!(save_copy(dir.path(), "a", "files/bad.pdf", b"MZ program").is_err());
        assert!(save_copy(dir.path(), "a", "files/empty.pdf", b"").is_err());
    }
}
