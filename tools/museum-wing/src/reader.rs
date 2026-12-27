//! The reading room: opens ZIM books from the library and lays articles out as pixel
//! text. Articles are turned into blocks by the library suite's own tested HTML renderer
//! (`html.rs`, shared with library-rs), then wrapped here to the museum's font.
//!
//! All ZIM work happens on one background thread so a 50 GB Wikipedia never freezes the
//! window; the UI sends requests and polls for answers.

use crate::catalog::fold_ascii;
use crate::font;
use crate::html::{self, Block, Link, Run};
use library_zim::Zim;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Title,
    Heading,
    Body,
    Item,
    Quote,
    Pre,
    Rule,
    Blank,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    /// Index into `Article::links` when this text is a link inside the book.
    pub link: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub kind: LineKind,
    pub indent: usize,
    pub spans: Vec<Span>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Article {
    pub path: String,
    pub title: String,
    pub lines: Vec<Line>,
    /// Entry paths the article links to, in reading order.
    pub links: Vec<String>,
    pub notice: Option<String>,
}

impl Article {
    /// The line each link first appears on, for jumping the view to a selected link.
    pub fn link_lines(&self) -> Vec<usize> {
        let mut out = vec![0; self.links.len()];
        let mut seen = vec![false; self.links.len()];
        for (i, l) in self.lines.iter().enumerate() {
            for s in &l.spans {
                if let Some(k) = s.link
                    && !seen[k] {
                        seen[k] = true;
                        out[k] = i;
                    }
            }
        }
        out
    }
}

/// Flattens runs into words, each remembering its link.
fn words(runs: &[Run], current: &str, links: &mut Vec<String>, index: &mut HashMap<String, usize>) -> Vec<(String, Option<usize>, bool)> {
    let mut out = Vec::new();
    // Whether the text so far ended in a space: a run that starts right after a run with no
    // space between ("Nintendo" + ", in 1989") is glued on, not spaced apart.
    let mut last_ws = true;
    for r in runs {
        match r {
            Run::Break => {
                out.push((String::new(), None, true));
                last_ws = true;
            }
            Run::Text(t, style) => {
                let link = style.link.as_ref().and_then(|href| match html::resolve_link(current, href) {
                    Some(Link::Entry(p)) => {
                        let k = *index.entry(p.clone()).or_insert_with(|| {
                            links.push(p.clone());
                            links.len() - 1
                        });
                        Some(k)
                    }
                    _ => None,
                });
                let text = fold_ascii(t);
                if text.is_empty() {
                    continue;
                }
                let starts_glued = !last_ws && !text.starts_with(char::is_whitespace);
                for (i, w) in text.split_whitespace().enumerate() {
                    let glue = i == 0 && starts_glued && !out.is_empty();
                    let w = if glue { format!("\u{0}{w}") } else { w.to_string() };
                    out.push((w, link, false));
                }
                last_ws = text.ends_with(char::is_whitespace);
            }
        }
    }
    out
}

/// Wraps words to `width` pixels. A leading NUL marks a word glued to the one before.
fn wrap_words(ws: Vec<(String, Option<usize>, bool)>, width: usize, kind: LineKind, indent: usize, first_prefix: &str) -> Vec<Line> {
    let max = (width / font::ADVANCE).saturating_sub(indent).max(8);
    let mut lines = Vec::new();
    let mut spans: Vec<Span> = Vec::new();
    let mut len = 0usize;
    if !first_prefix.is_empty() {
        spans.push(Span { text: first_prefix.to_string(), link: None });
        len = first_prefix.len();
    }
    let flush = |spans: &mut Vec<Span>, len: &mut usize, lines: &mut Vec<Line>| {
        if !spans.is_empty() {
            lines.push(Line { kind, indent, spans: std::mem::take(spans) });
        }
        *len = 0;
    };
    for (w, link, brk) in ws {
        if brk {
            flush(&mut spans, &mut len, &mut lines);
            continue;
        }
        let glued = w.starts_with('\u{0}');
        let mut w = w.trim_start_matches('\u{0}').to_string();
        while w.len() > max {
            flush(&mut spans, &mut len, &mut lines);
            let head: String = w.chars().take(max).collect();
            w = w.chars().skip(max).collect();
            lines.push(Line { kind, indent, spans: vec![Span { text: head, link }] });
        }
        let need = if len == 0 || glued { w.len() } else { w.len() + 1 };
        if len + need > max && len > 0 {
            flush(&mut spans, &mut len, &mut lines);
        }
        let text = if len == 0 || glued { w } else { format!(" {w}") };
        len += text.len();
        match spans.last_mut() {
            Some(last) if last.link == link => last.text.push_str(&text),
            _ => spans.push(Span { text, link }),
        }
    }
    flush(&mut spans, &mut len, &mut lines);
    lines
}

/// Lays an article's HTML out as lines of pixel text `width` px wide.
pub fn layout(html_text: &str, path: &str, fallback_title: &str, width: usize) -> Article {
    let page = html::parse(html_text);
    let mut links = Vec::new();
    let mut index = HashMap::new();
    let title = fold_ascii(page.title.as_deref().unwrap_or(fallback_title)).trim().to_string();
    let mut lines = vec![Line { kind: LineKind::Title, indent: 0, spans: vec![Span { text: title.clone(), link: None }] }, Line { kind: LineKind::Rule, indent: 0, spans: vec![] }];
    let blank = || Line { kind: LineKind::Blank, indent: 0, spans: vec![] };
    let mut first_heading_skipped = false;
    for b in &page.blocks {
        match b {
            Block::Heading(level, runs) => {
                let ws = words(runs, path, &mut links, &mut index);
                let text: String = ws.iter().map(|w| w.0.trim_start_matches('\u{0}')).collect::<Vec<_>>().join(" ");
                // The page's own <h1> repeats the title already shown.
                if *level == 1 && !first_heading_skipped && text.eq_ignore_ascii_case(&title) {
                    first_heading_skipped = true;
                    continue;
                }
                lines.push(blank());
                lines.extend(wrap_words(ws, width, LineKind::Heading, 0, ""));
            }
            Block::Paragraph(runs) => {
                let ws = words(runs, path, &mut links, &mut index);
                if ws.is_empty() {
                    continue;
                }
                lines.extend(wrap_words(ws, width, LineKind::Body, 0, ""));
                lines.push(blank());
            }
            Block::Item { depth, marker, runs } => {
                let ws = words(runs, path, &mut links, &mut index);
                let m = if marker.chars().all(|c| c.is_ascii_digit() || c == '.') { format!("{marker} ") } else { "- ".to_string() };
                lines.extend(wrap_words(ws, width, LineKind::Item, (*depth).min(4) * 2, &m));
            }
            Block::Quote(runs) => {
                let ws = words(runs, path, &mut links, &mut index);
                lines.extend(wrap_words(ws, width, LineKind::Quote, 2, ""));
                lines.push(blank());
            }
            Block::Pre(text) => {
                for l in fold_ascii(text).lines() {
                    lines.push(Line { kind: LineKind::Pre, indent: 1, spans: vec![Span { text: font::ellipsize(l, width.saturating_sub(12)), link: None }] });
                }
                lines.push(blank());
            }
            Block::Table(rows) => {
                for row in rows.iter().take(40) {
                    let mut ws = Vec::new();
                    for (i, cell) in row.iter().enumerate() {
                        if i > 0 {
                            ws.push(("|".to_string(), None, false));
                        }
                        ws.extend(words(cell, path, &mut links, &mut index));
                    }
                    lines.extend(wrap_words(ws, width, LineKind::Pre, 1, ""));
                }
                lines.push(blank());
            }
            Block::Rule => lines.push(Line { kind: LineKind::Rule, indent: 0, spans: vec![] }),
        }
    }
    while lines.last().is_some_and(|l| l.kind == LineKind::Blank) {
        lines.pop();
    }
    let notice = page.needs_script.then(|| "This page is a small web app. The reader shows its text only.".to_string());
    Article { path: path.to_string(), title, lines, links, notice }
}

// ------------------------------------------------------------------ the ZIM worker

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub title: String,
    pub path: String,
}

pub enum Request {
    /// Open a book and show its main page (or `path`, or the best match for `topic`).
    Open { book: PathBuf, path: Option<String>, topic: Option<String> },
    Load { book: PathBuf, path: String },
    Search { book: PathBuf, query: String },
}

pub enum Answer {
    Article { book: PathBuf, article: Article },
    Hits { query: String, hits: Vec<Hit> },
    Failed(String),
}

/// Text width the reader lays articles out for (the reader panel's inner width).
pub const TEXT_W: usize = 408;

/// A "may refer to" page lists other articles instead of being one.
pub fn is_disambiguation(html_text: &str) -> bool {
    // By characters, not bytes: byte 6000 can fall inside a multi-byte character.
    let head: String = html_text.chars().take(6000).collect::<String>().to_ascii_lowercase();
    head.contains("may refer to") || head.contains("may also refer to") || head.contains("disambiguation")
}

/// Tries the obvious article names for a topic, then the title search. "(video game)"
/// comes first because most topics here are games; "may refer to" pages are skipped
/// when a real article exists.
pub fn best_match(zim: &Zim, topic: &str) -> Option<String> {
    let clean = topic.trim();
    let base = clean.replace(' ', "_");
    let mut fallback = None;
    for cand in [format!("{base}_(video_game)"), base.clone(), format!("{base}_(console)")] {
        if let Ok(Some(e)) = zim.content_by_path(&cand)
            && let Ok(r) = zim.resolve(&e)
        {
            let dab = zim.read(&r).map(|b| is_disambiguation(&String::from_utf8_lossy(&b))).unwrap_or(false);
            if !dab {
                return Some(r.path);
            }
            fallback.get_or_insert(r.path);
        }
    }
    if let Some(p) = fallback {
        return Some(p);
    }
    let hits = zim.search_titles(clean, 8).ok()?;
    let want = clean.to_ascii_lowercase();
    let pick = hits.iter().find(|h| h.page().title.to_ascii_lowercase().starts_with(&want)).or(hits.first())?;
    Some(pick.page().path.clone())
}

fn load_entry(zim: &Zim, path: &str) -> Result<Article, String> {
    let entry = zim.content_by_path(path).map_err(|e| e.to_string())?.ok_or_else(|| format!("No page called {path} in this book."))?;
    let entry = zim.resolve(&entry).map_err(|e| e.to_string())?;
    let mime = entry.mime.clone().unwrap_or_default();
    if !mime.contains("html") {
        return Err("That page is not text the reader can show.".into());
    }
    let bytes = zim.read(&entry).map_err(|e| e.to_string())?;
    Ok(layout(&String::from_utf8_lossy(&bytes), &entry.path, &entry.title, TEXT_W))
}

fn main_path(zim: &Zim) -> Option<String> {
    let e = zim.main_page().ok()??;
    let e = zim.resolve(&e).ok()?;
    Some(e.path)
}

/// The job a request becomes, with the panic caught: a bad page must not kill reading for
/// the rest of the visit.
fn answer(open: &mut HashMap<PathBuf, Zim>, req: Request) -> Answer {
    let get = |open: &mut HashMap<PathBuf, Zim>, book: &Path| -> Result<(), String> {
        if !open.contains_key(book) {
            let z = Zim::open(book).map_err(|e| format!("Could not open the book: {e}"))?;
            open.insert(book.to_path_buf(), z);
        }
        Ok(())
    };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<Answer, String> {
        match req {
            Request::Open { book, path, topic } => {
                get(open, &book)?;
                let zim = &open[&book];
                let target = match (path, topic) {
                    (Some(p), _) => Some(p),
                    (None, Some(t)) => Some(best_match(zim, &t).ok_or_else(|| format!("Nothing about {t} in this book."))?),
                    (None, None) => main_path(zim),
                };
                let article = match target {
                    Some(p) => load_entry(zim, &p)?,
                    None => Article { title: "This book has no front page".into(), lines: vec![], links: vec![], path: String::new(), notice: Some("Press Y to search it.".into()) },
                };
                Ok(Answer::Article { book, article })
            }
            Request::Load { book, path } => {
                get(open, &book)?;
                let article = load_entry(&open[&book], &path)?;
                Ok(Answer::Article { book, article })
            }
            Request::Search { book, query } => {
                get(open, &book)?;
                let hits = open[&book].search_titles(&query, 12).map_err(|e| e.to_string())?.iter().map(|h| Hit { title: fold_ascii(&h.entry.title), path: h.page().path.clone() }).collect();
                Ok(Answer::Hits { query, hits })
            }
        }
    }));
    match result {
        Ok(Ok(a)) => a,
        Ok(Err(e)) => Answer::Failed(e),
        Err(_) => {
            // The book may be in a bad state after a panic: open it fresh next time.
            open.clear();
            Answer::Failed("The reader could not show that page.".into())
        }
    }
}

/// The reading thread. Every request carries a number; the answer comes back with it so
/// the window can drop answers it no longer wants (a closed reader, a newer request).
pub struct Worker {
    tx: Sender<(u64, Request)>,
    pub rx: Receiver<(u64, Answer)>,
}

impl Worker {
    pub fn start() -> Worker {
        let (tx, jobs) = mpsc::channel::<(u64, Request)>();
        let (done, rx) = mpsc::channel::<(u64, Answer)>();
        std::thread::spawn(move || {
            let mut open: HashMap<PathBuf, Zim> = HashMap::new();
            while let Ok((id, req)) = jobs.recv() {
                if done.send((id, answer(&mut open, req))).is_err() {
                    return;
                }
            }
        });
        Worker { tx, rx }
    }

    pub fn send(&self, id: u64, r: Request) {
        let _ = self.tx.send((id, r));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"<html><head><title>Game Boy</title></head><body>
<h1>Game Boy</h1>
<p>The <b>Game Boy</b> is a handheld made by <a href="Nintendo">Nintendo</a>, released in 1989.</p>
<h2>History</h2>
<ul><li>Designed by <a href="Gunpei_Yokoi">Gunpei Yokoi</a></li><li>Sold with <a href="Tetris">Tetris</a></li></ul>
<p>See <a href="https://example.com">the web</a> and <a href="Nintendo">Nintendo</a> again.</p>
</body></html>"#;

    #[test]
    fn lays_out_title_headings_items_and_links() {
        let a = layout(PAGE, "Game_Boy", "Game Boy", 200);
        assert_eq!(a.title, "Game Boy");
        assert_eq!(a.lines[0].kind, LineKind::Title);
        assert!(!a.lines.iter().skip(1).any(|l| l.kind == LineKind::Heading && l.spans[0].text == "Game Boy"), "repeated h1 dropped");
        assert!(a.lines.iter().any(|l| l.kind == LineKind::Heading && l.spans[0].text == "History"));
        assert!(a.lines.iter().any(|l| l.kind == LineKind::Item && l.spans[0].text.starts_with("- ")));
        assert_eq!(a.links, vec!["Nintendo", "Gunpei_Yokoi", "Tetris"], "external link not followable; repeats share an index");
        for l in &a.lines {
            let len: usize = l.spans.iter().map(|s| s.text.len()).sum();
            assert!(len * font::ADVANCE <= 200, "line too wide: {l:?}");
        }
        let lines = a.link_lines();
        assert_eq!(lines.len(), 3);
        assert!(lines[0] < lines[1]);
    }

    #[test]
    fn punctuation_stays_glued_to_links() {
        let a = layout("<p>made by <a href=\"Nintendo\">Nintendo</a>, in 1989.</p>", "X", "X", 400);
        let body: String = a.lines.iter().find(|l| l.kind == LineKind::Body).unwrap().spans.iter().map(|s| s.text.clone()).collect();
        assert_eq!(body, "made by Nintendo, in 1989.");
    }

    #[test]
    fn long_words_are_cut_not_lost() {
        let w = "x".repeat(200);
        let a = layout(&format!("<p>{w}</p>"), "X", "X", 120);
        let total: usize = a.lines.iter().filter(|l| l.kind == LineKind::Body).map(|l| l.spans.iter().map(|s| s.text.len()).sum::<usize>()).sum();
        assert_eq!(total, 200);
    }

    #[test]
    fn disambiguation_check_never_cuts_a_character() {
        // A multi-byte character right at the 6000-byte mark used to panic.
        let page = format!("{}\u{65e5}\u{672c} may refer to", "x".repeat(5999));
        assert!(!is_disambiguation(&page) || page.chars().take(6000).collect::<String>().contains("may refer to"));
        assert!(is_disambiguation("<p>Celeste may refer to:</p>"));
        assert!(!is_disambiguation("<p>Celeste is a 2018 platform game.</p>"));
    }

    #[test]
    fn a_missing_book_is_an_answer_not_a_crash() {
        let mut open = HashMap::new();
        let a = answer(&mut open, Request::Load { book: PathBuf::from("Z:/no/such.zim"), path: "X".into() });
        assert!(matches!(a, Answer::Failed(_)));
        // The worker keeps going after a failure.
        let w = Worker::start();
        w.send(7, Request::Search { book: PathBuf::from("Z:/no/such.zim"), query: "x".into() });
        let (id, a) = w.rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert_eq!(id, 7);
        assert!(matches!(a, Answer::Failed(_)));
        w.send(8, Request::Load { book: PathBuf::from("Z:/no/such.zim"), path: "Y".into() });
        assert_eq!(w.rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap().0, 8);
    }

    #[test]
    fn empty_page_is_just_the_title() {
        let a = layout("", "Empty", "Empty", 200);
        assert_eq!(a.title, "Empty");
        assert!(a.links.is_empty());
    }
}
