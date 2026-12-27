//! The reader's logic, with no GUI and no file format in it: an archive is anything that can give a page by path, say which page is the first, and search titles. The ZIM reader plugs in behind
//! `Archive`; the tests use a fake one. A page is loaded into something drawable, and the history moves back and forward as a browser's does.
use crate::documents::{self, Document};
use crate::html::{self, Link, Page};
use std::sync::Arc;

/// A title search hit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub path: String,
    pub title: String,
}

/// An entry's bytes with its kind, redirects already followed (`path` is where it really is).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Raw {
    pub path: String,
    pub mime: String,
    pub bytes: Vec<u8>,
}

pub trait Archive: Send + Sync {
    /// What to call this archive (its own title when it has one).
    fn name(&self) -> String;
    /// The entry at `path`; `None` when there is no such entry.
    fn read(&self, path: &str) -> Result<Option<Raw>, String>;
    /// Entries whose title starts with `query`, best first.
    fn search(&self, query: &str, limit: usize) -> Result<Vec<Hit>, String>;
    /// The documents, when the archive is a shelf of PDFs whose first page a script would fill in.
    fn documents(&self) -> &[Document] {
        &[]
    }
}

/// What an entry turned into.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Content {
    Page(Page),
    Text(String),
    /// Something the reader does not draw (an image, a stylesheet, a PDF): its kind and size.
    Other {
        mime: String,
        bytes: usize,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loaded {
    /// Where the entry really is (after redirects): links in it are resolved against this.
    pub path: String,
    pub title: String,
    pub content: Content,
}

/// Larger than this is not turned into text or a page (a mistaken entry should not freeze the window).
pub const MAX_TEXT_BYTES: usize = 8 * 1024 * 1024;

/// Reads `path` and turns it into something drawable.
pub fn load(archive: &dyn Archive, path: &str) -> Result<Loaded, String> {
    let Some(raw) = archive.read(path)? else {
        return Err(format!("there is no page {path:?} in {}", archive.name()));
    };
    let mime = raw.mime.split(';').next().unwrap_or("").trim().to_lowercase();
    let is_html = mime == "text/html" || mime == "application/xhtml+xml";
    let is_text = mime.starts_with("text/") && !is_html;
    if (is_html || is_text) && raw.bytes.len() > MAX_TEXT_BYTES {
        return Ok(Loaded { path: raw.path, title: path.to_string(), content: Content::Other { mime, bytes: raw.bytes.len() } });
    }
    let text = || String::from_utf8_lossy(&raw.bytes).into_owned();
    let (title, content) = if is_html {
        let text = text();
        if html::nested_too_deep(&text) {
            return Err(format!("{path} opens more than {} elements without closing them, which no real page does; it is not drawn", html::MAX_NESTING));
        }
        let mut page = html::parse(&text);
        if page.needs_script && !archive.documents().is_empty() {
            page = documents::page(archive.documents(), page.title);
        }
        (page.title.clone().unwrap_or_else(|| raw.path.rsplit('/').next().unwrap_or(&raw.path).replace('_', " ")), Content::Page(page))
    } else if is_text {
        (raw.path.rsplit('/').next().unwrap_or(&raw.path).to_string(), Content::Text(text()))
    } else {
        (raw.path.rsplit('/').next().unwrap_or(&raw.path).to_string(), Content::Other { mime, bytes: raw.bytes.len() })
    };
    Ok(Loaded { path: raw.path, title, content })
}

/// The pages visited, with a position, so back and forward work as in a browser.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct History {
    pages: Vec<String>,
    pos: usize,
}

impl History {
    pub fn current(&self) -> Option<&str> {
        self.pages.get(self.pos).map(String::as_str)
    }

    /// Goes to `path`. Going to the page already shown changes nothing; going somewhere new drops the pages that were ahead.
    pub fn visit(&mut self, path: &str) {
        if self.current() == Some(path) {
            return;
        }
        if !self.pages.is_empty() {
            self.pages.truncate(self.pos + 1);
        }
        self.pages.push(path.to_string());
        self.pos = self.pages.len() - 1;
    }

    pub fn can_back(&self) -> bool {
        self.pos > 0
    }

    pub fn can_forward(&self) -> bool {
        self.pos + 1 < self.pages.len()
    }

    /// The position and page one step back (or forward), without moving: the move is taken with `go` only once that page has been shown, so a load that fails leaves the position on the page
    /// still on screen.
    pub fn peek(&self, back: bool) -> Option<(usize, &str)> {
        let pos = if back { self.pos.checked_sub(1)? } else { self.pos + 1 };
        self.pages.get(pos).map(|p| (pos, p.as_str()))
    }

    /// Takes a move that `peek` offered, now that its page (which really is at `path`, after redirects) is shown.
    pub fn go(&mut self, pos: usize, path: &str) {
        if let Some(page) = self.pages.get_mut(pos) {
            self.pos = pos;
            if page != path {
                *page = path.to_string();
            }
        }
    }
}

/// What a click on a link in the page means for the reader.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Go {
    /// Open this entry.
    Entry(String),
    /// A web address: said, never opened.
    External(String),
    /// Nothing to do.
    Nowhere,
}

pub fn follow(current: &str, href: &str) -> Go {
    match html::resolve_link(current, href) {
        Some(Link::Entry(p)) => Go::Entry(p),
        Some(Link::External(u)) => Go::External(u),
        None => Go::Nowhere,
    }
}

/// An open archive and where the person is in it.
pub struct Open {
    pub archive: Arc<dyn Archive>,
    pub name: String,
    /// The path of the archive's first page, for the Home button.
    pub main: Option<String>,
    pub history: History,
}

impl Open {
    pub fn new(archive: Arc<dyn Archive>, main: Option<String>) -> Open {
        let name = archive.name();
        Open { archive, name, main, history: History::default() }
    }
}

/// Which answer a piece of work belongs to: the archive it was asked of (its open's generation) and the request's own serial.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket {
    pub archive: u64,
    pub id: u64,
}

/// What a page load does to the history once its page is shown: a new page is pushed; a step back or forward takes the position it was asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    Visit,
    To(usize),
}

/// A page to read off the screen thread; its answer goes to `Session::page_answer` with the ticket.
pub struct LoadJob {
    pub ticket: Ticket,
    pub archive: Arc<dyn Archive>,
    pub path: String,
}

/// A title search to run off the screen thread; its answer goes to `Session::hits_answer` with the ticket.
pub struct SearchJob {
    pub ticket: Ticket,
    pub archive: Arc<dyn Archive>,
    pub query: String,
}

/// What an answer to an open did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Opened {
    /// The open was closed or another open was asked for after it: nothing changed.
    Dropped,
    /// It could not be opened; the error is set and whatever was open stays open.
    Failed,
    /// It is the open archive now; `main` is its first page, when it has one.
    Ready { main: Option<String> },
}

/// The reader's state and the order its answers are taken in, with no GUI in it. Work runs off the screen thread and answers come back in any order; each answer carries the serials it was
/// asked with, and only the answer to the newest request for the archive on screen is taken. The serials only ever grow (Close does not reset them), so an answer meant for one archive can never
/// be taken for another.
#[derive(Default)]
pub struct Session {
    /// Every open takes the next number; an open's answer is taken only while it is the one awaited (a newer open or a close clears that).
    opens: u64,
    loads: u64,
    searches: u64,
    pub open: Option<Open>,
    /// The generation of `open`: the number its open was asked with.
    open_gen: u64,
    opening: Option<(u64, std::path::PathBuf)>,
    pub page: Option<Loaded>,
    /// Grows each time a new page is shown (the article's scroll position starts over).
    pub page_serial: u64,
    loading: Option<(u64, Move)>,
    pub error: Option<String>,
    searching: Option<u64>,
    pub hits: Vec<Hit>,
    /// The words the shown hits are for.
    pub hits_for: String,
    /// Why the search for `hits_for` failed; no hits are shown then, and the next search or a new open clears it.
    pub search_error: Option<String>,
}

impl Session {
    /// Asks for `path` to be opened; returns the generation its answer must carry. A newer open replaces one still in flight (the last click wins, whichever answer arrives first).
    pub fn open(&mut self, path: std::path::PathBuf) -> u64 {
        self.opens += 1;
        self.opening = Some((self.opens, path));
        self.error = None;
        self.opens
    }

    /// The file being opened, while an open is in flight.
    pub fn opening(&self) -> Option<&std::path::Path> {
        self.opening.as_ref().map(|(_, p)| p.as_path())
    }

    /// Closes the archive and forgets any open, load or search still in flight; their answers are dropped when they come.
    pub fn close(&mut self) {
        self.open = None;
        self.opening = None;
        self.page = None;
        self.loading = None;
        self.searching = None;
        self.hits.clear();
        self.hits_for.clear();
        self.search_error = None;
        self.error = None;
    }

    /// Takes the answer to an open.
    pub fn opened(&mut self, generation: u64, path: &std::path::Path, result: Result<(Arc<dyn Archive>, Option<String>), String>) -> Opened {
        if self.opening.as_ref().map(|(g, _)| *g) != Some(generation) {
            return Opened::Dropped;
        }
        self.opening = None;
        match result {
            Ok((archive, main)) => {
                self.open = Some(Open::new(archive, main.clone()));
                self.open_gen = generation;
                // nothing from the archive before stays current, even when this one has no first page to load
                self.page = None;
                self.page_serial += 1;
                self.loading = None;
                self.searching = None;
                self.hits.clear();
                self.hits_for.clear();
                self.search_error = None;
                self.error = None;
                Opened::Ready { main }
            }
            Err(e) => {
                self.error = Some(format!("could not open {}: {e}", path.display()));
                Opened::Failed
            }
        }
    }

    fn go(&mut self, path: &str, mv: Move) -> Option<LoadJob> {
        let open = self.open.as_ref()?;
        self.loads += 1;
        self.loading = Some((self.loads, mv));
        Some(LoadJob { ticket: Ticket { archive: self.open_gen, id: self.loads }, archive: open.archive.clone(), path: path.to_string() })
    }

    /// Asks for a page of the open archive; `None` when nothing is open.
    pub fn navigate(&mut self, path: &str) -> Option<LoadJob> {
        self.go(path, Move::Visit)
    }

    /// Asks for the page one step back (or forward). The history moves only when that page is shown.
    pub fn step(&mut self, back: bool) -> Option<LoadJob> {
        let (pos, path) = self.open.as_ref()?.history.peek(back).map(|(pos, p)| (pos, p.to_string()))?;
        self.go(&path, Move::To(pos))
    }

    pub fn loading(&self) -> bool {
        self.loading.is_some()
    }

    /// The load for `ticket` could not even be started.
    pub fn load_not_started(&mut self, ticket: Ticket, why: String) {
        if self.loading.map(|(id, _)| id) == Some(ticket.id) {
            self.loading = None;
            self.error = Some(why);
        }
    }

    /// Takes the answer to a page load; false when it was dropped (another archive, or a newer request).
    pub fn page_answer(&mut self, ticket: Ticket, result: Result<Loaded, String>) -> bool {
        let Some(open) = self.open.as_mut() else { return false };
        let Some((id, mv)) = self.loading else { return false };
        if self.open_gen != ticket.archive || id != ticket.id {
            return false;
        }
        self.loading = None;
        match result {
            Ok(loaded) => {
                match mv {
                    Move::Visit => open.history.visit(&loaded.path),
                    Move::To(pos) => open.history.go(pos, &loaded.path),
                }
                self.error = None;
                self.page = Some(loaded);
                self.page_serial += 1;
            }
            Err(e) => self.error = Some(e),
        }
        true
    }

    /// Asks for the titles that start with `query`. An empty query asks nothing and drops any search in flight.
    pub fn search(&mut self, query: &str) -> Option<SearchJob> {
        self.hits_for = query.trim().to_string();
        self.search_error = None;
        let open = self.open.as_ref().filter(|_| !self.hits_for.is_empty());
        let Some(open) = open else {
            self.hits.clear();
            self.searching = None;
            return None;
        };
        self.searches += 1;
        self.searching = Some(self.searches);
        Some(SearchJob { ticket: Ticket { archive: self.open_gen, id: self.searches }, archive: open.archive.clone(), query: self.hits_for.clone() })
    }

    pub fn searching(&self) -> bool {
        self.searching.is_some()
    }

    /// Takes the answer to a title search; false when it was dropped.
    pub fn hits_answer(&mut self, ticket: Ticket, result: Result<Vec<Hit>, String>) -> bool {
        if self.open.is_none() || self.open_gen != ticket.archive || self.searching != Some(ticket.id) {
            return false;
        }
        self.searching = None;
        match result {
            Ok(hits) => self.hits = hits,
            Err(e) => {
                // the list under these words must not be the last words' list
                self.hits.clear();
                self.search_error = Some(e);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    struct Fake {
        entries: HashMap<String, (String, Vec<u8>)>,
    }

    impl Fake {
        fn new() -> Fake {
            let mut entries = HashMap::new();
            entries.insert(
                "Albert_Einstein".to_string(),
                (
                    "text/html".to_string(),
                    b"<html><head><title>Albert Einstein</title></head><body><p>Physicist. See <a href=\"Physics\">physics</a>.</p></body></html>".to_vec(),
                ),
            );
            entries.insert("Physics".to_string(), ("text/html; charset=utf-8".to_string(), b"<body><h1>Physics</h1></body>".to_vec()));
            entries.insert("notes.txt".to_string(), ("text/plain".to_string(), "plain \u{e9} text".as_bytes().to_vec()));
            entries.insert("pic.png".to_string(), ("image/png".to_string(), vec![0u8; 10]));
            entries.insert("huge".to_string(), ("text/html".to_string(), vec![b'a'; MAX_TEXT_BYTES + 1]));
            entries.insert("untitled_page".to_string(), ("text/html".to_string(), b"<p>x</p>".to_vec()));
            Fake { entries }
        }
    }

    impl Archive for Fake {
        fn name(&self) -> String {
            "Fake wiki".to_string()
        }
        fn read(&self, path: &str) -> Result<Option<Raw>, String> {
            if path == "broken" {
                return Err("the archive could not be read".to_string());
            }
            Ok(self.entries.get(path).map(|(mime, bytes)| Raw { path: path.to_string(), mime: mime.clone(), bytes: bytes.clone() }))
        }
        fn search(&self, query: &str, limit: usize) -> Result<Vec<Hit>, String> {
            let mut hits: Vec<Hit> = self
                .entries
                .keys()
                .filter(|k| k.to_lowercase().starts_with(&query.to_lowercase()))
                .map(|k| Hit { path: k.clone(), title: k.replace('_', " ") })
                .collect();
            hits.sort_by(|a, b| a.path.cmp(&b.path));
            hits.truncate(limit);
            Ok(hits)
        }
    }

    #[test]
    fn a_page_is_loaded_with_its_title_and_content() {
        let loaded = load(&Fake::new(), "Albert_Einstein").unwrap();
        assert_eq!(loaded.title, "Albert Einstein");
        assert_eq!(loaded.path, "Albert_Einstein");
        assert!(matches!(&loaded.content, Content::Page(p) if p.blocks.len() == 1));
        // a charset after the mime is accepted, and a page with no title takes its name from the path
        assert!(matches!(load(&Fake::new(), "Physics").unwrap().content, Content::Page(_)));
        assert_eq!(load(&Fake::new(), "untitled_page").unwrap().title, "untitled page");
    }

    #[test]
    fn text_is_shown_as_text_and_other_kinds_are_named_not_drawn() {
        let text = load(&Fake::new(), "notes.txt").unwrap();
        assert_eq!(text.content, Content::Text("plain \u{e9} text".to_string()));
        let pic = load(&Fake::new(), "pic.png").unwrap();
        assert_eq!(pic.content, Content::Other { mime: "image/png".to_string(), bytes: 10 });
    }

    #[test]
    fn a_missing_page_and_an_unreadable_archive_are_errors_that_say_so() {
        let err = load(&Fake::new(), "nope").unwrap_err();
        assert!(err.contains("no page") && err.contains("Fake wiki"), "{err}");
        assert_eq!(load(&Fake::new(), "broken").unwrap_err(), "the archive could not be read");
    }

    #[test]
    fn an_entry_too_large_to_draw_is_named_not_parsed() {
        let huge = load(&Fake::new(), "huge").unwrap();
        assert_eq!(huge.content, Content::Other { mime: "text/html".to_string(), bytes: MAX_TEXT_BYTES + 1 });
    }

    /// Steps back (or forward) the way the reader does once the page is shown.
    fn step(h: &mut History, back: bool) -> Option<String> {
        let (pos, path) = h.peek(back).map(|(pos, p)| (pos, p.to_string()))?;
        h.go(pos, &path);
        Some(path)
    }

    #[test]
    fn history_goes_back_and_forward_and_a_new_visit_drops_what_was_ahead() {
        let mut h = History::default();
        assert_eq!((h.current(), h.can_back(), h.can_forward()), (None, false, false));
        assert_eq!((h.peek(true), h.peek(false)), (None, None));
        h.visit("a");
        h.visit("b");
        h.visit("c");
        assert_eq!((h.current(), h.can_back(), h.can_forward()), (Some("c"), true, false));
        assert_eq!(h.peek(true), Some((1, "b")));
        assert_eq!(h.current(), Some("c"), "peeking does not move");
        assert_eq!(step(&mut h, true).as_deref(), Some("b"));
        assert_eq!(step(&mut h, true).as_deref(), Some("a"));
        assert_eq!(step(&mut h, true), None, "at the start there is no step back");
        assert_eq!(step(&mut h, false).as_deref(), Some("b"));
        h.visit("d");
        assert_eq!((h.current(), h.can_forward()), (Some("d"), false), "what was ahead of b is gone");
        assert_eq!(step(&mut h, true).as_deref(), Some("b"));
        assert_eq!(step(&mut h, true).as_deref(), Some("a"));
        // a step whose page turned out to be elsewhere (a redirect) keeps where it really is
        h.go(1, "b2");
        assert_eq!(h.current(), Some("b2"));
    }

    #[test]
    fn visiting_the_page_already_shown_changes_nothing() {
        let mut h = History::default();
        h.visit("a");
        h.visit("a");
        h.visit("b");
        h.visit("b");
        assert_eq!(step(&mut h, true).as_deref(), Some("a"));
        assert!(!h.can_back(), "two distinct pages only");
    }

    // ---- the session: which answers are taken ----

    struct Named(&'static str);

    impl Archive for Named {
        fn name(&self) -> String {
            self.0.to_string()
        }
        fn read(&self, _: &str) -> Result<Option<Raw>, String> {
            Ok(None)
        }
        fn search(&self, _: &str, _: usize) -> Result<Vec<Hit>, String> {
            Ok(Vec::new())
        }
    }

    fn archive(name: &'static str, main: Option<&str>) -> Result<(Arc<dyn Archive>, Option<String>), String> {
        Ok((Arc::new(Named(name)), main.map(str::to_string)))
    }

    fn page(path: &str) -> Result<Loaded, String> {
        Ok(Loaded { path: path.to_string(), title: path.to_string(), content: Content::Text(String::new()) })
    }

    fn shown(s: &Session) -> Option<&str> {
        s.page.as_ref().map(|p| p.path.as_str())
    }

    fn name(s: &Session) -> Option<&str> {
        s.open.as_ref().map(|o| o.name.as_str())
    }

    /// A session with `name` open and `pages` shown in that order.
    fn session_with(name: &'static str, pages: &[&str]) -> Session {
        let mut s = Session::default();
        let g = s.open("a.zim".into());
        assert_eq!(s.opened(g, Path::new("a.zim"), archive(name, None)), Opened::Ready { main: None });
        for p in pages {
            let job = s.navigate(p).unwrap();
            assert!(s.page_answer(job.ticket, page(p)));
        }
        s
    }

    use std::path::Path;

    #[test]
    fn a_late_page_from_a_closed_archive_is_never_shown_in_the_next_one() {
        let mut s = session_with("A", &[]);
        let old = s.navigate("Long_page").unwrap();
        s.close();
        assert!(!s.loading(), "close forgets the load in flight");
        let g = s.open("b.zim".into());
        assert!(matches!(s.opened(g, Path::new("b.zim"), archive("B", Some("Home"))), Opened::Ready { .. }));
        let new = s.navigate("Home").unwrap();
        assert!(new.ticket.id > old.ticket.id, "the serials go on after a close");
        assert_ne!(new.ticket.archive, old.ticket.archive);
        assert!(!s.page_answer(old.ticket, page("Long_page")), "A's answer is dropped");
        assert_eq!(shown(&s), None);
        assert!(s.loading(), "B's own load is still awaited");
        // even an answer that claims B's request number is dropped when it was asked of another archive
        assert!(!s.page_answer(Ticket { archive: old.ticket.archive, id: new.ticket.id }, page("Long_page")));
        assert!(s.page_answer(new.ticket, page("Home")));
        assert_eq!(shown(&s), Some("Home"));
        assert_eq!(s.open.as_ref().unwrap().history.current(), Some("Home"));
        assert!(!s.open.as_ref().unwrap().history.can_back(), "nothing of A went into B's history");
    }

    #[test]
    fn close_while_opening_drops_the_late_answer() {
        let mut s = Session::default();
        let g = s.open("a.zim".into());
        assert_eq!(s.opening(), Some(Path::new("a.zim")));
        s.close();
        assert_eq!(s.opening(), None);
        assert_eq!(s.opened(g, Path::new("a.zim"), archive("A", Some("Home"))), Opened::Dropped);
        assert!(s.open.is_none(), "a closed open never lands");
        assert_eq!(s.opened(g, Path::new("a.zim"), Err("broken".into())), Opened::Dropped);
        assert_eq!(s.error, None, "nor does its error");
    }

    #[test]
    fn two_opens_in_flight_end_on_the_last_one_asked_for_whichever_answers_first() {
        for b_first in [true, false] {
            let mut s = Session::default();
            let ga = s.open("a.zim".into());
            let gb = s.open("b.zim".into());
            let answers = [(ga, "a.zim", "A"), (gb, "b.zim", "B")];
            let order: Vec<_> = if b_first { answers.iter().rev().collect() } else { answers.iter().collect() };
            for (g, path, n) in order {
                let got = s.opened(*g, Path::new(path), archive(n, None));
                assert_eq!(got == Opened::Dropped, *n == "A", "{n} with b_first={b_first}: {got:?}");
            }
            assert_eq!(name(&s), Some("B"), "b_first={b_first}");
            assert_eq!(s.opening(), None);
        }
    }

    #[test]
    fn an_archive_with_no_first_page_leaves_nothing_of_the_last_one_current() {
        let mut s = session_with("A", &["Shown"]);
        let in_flight = s.navigate("Slow").unwrap();
        let g = s.open("b.zim".into());
        assert_eq!(s.opened(g, Path::new("b.zim"), archive("B", None)), Opened::Ready { main: None });
        assert!(!s.loading(), "B has nothing loading");
        assert_eq!(shown(&s), None, "A's page is not shown under B's name");
        assert!(!s.page_answer(in_flight.ticket, page("Slow")));
        assert_eq!((shown(&s), name(&s)), (None, Some("B")));
    }

    #[test]
    fn a_failed_open_keeps_what_was_open() {
        let mut s = session_with("A", &["Shown"]);
        let g = s.open("b.zim".into());
        assert_eq!(s.opened(g, Path::new("b.zim"), Err("not a ZIM".into())), Opened::Failed);
        assert_eq!((name(&s), shown(&s)), (Some("A"), Some("Shown")));
        assert!(s.error.as_deref().unwrap().contains("b.zim"));
    }

    #[test]
    fn a_failed_back_or_forward_leaves_the_history_on_the_page_still_shown() {
        let mut s = session_with("A", &["one", "two"]);
        let back = s.step(true).unwrap();
        assert_eq!(back.path, "one");
        assert!(s.page_answer(back.ticket, Err("could not read".into())));
        let h = &s.open.as_ref().unwrap().history;
        assert_eq!((h.current(), shown(&s)), (Some("two"), Some("two")), "the position stays with the page on screen");
        assert!(h.can_back() && !h.can_forward());
        // a link followed now keeps "two" in the history
        let job = s.navigate("three").unwrap();
        assert!(s.page_answer(job.ticket, page("three")));
        let back = s.step(true).unwrap();
        assert_eq!(back.path, "two");
        assert!(s.page_answer(back.ticket, page("two")));
        let fwd = s.step(false).unwrap();
        assert!(s.page_answer(fwd.ticket, Err("gone".into())));
        let h = &s.open.as_ref().unwrap().history;
        assert_eq!((h.current(), shown(&s), h.can_forward()), (Some("two"), Some("two"), true));
        assert!(s.error.is_some());
    }

    #[test]
    fn a_page_nested_without_end_is_refused_before_the_parser_sees_it() {
        let mut fake = Fake::new();
        fake.entries.insert("deep".to_string(), ("text/html".to_string(), "<ul><li>".repeat(80_000).into_bytes()));
        let started = std::time::Instant::now();
        let err = load(&fake, "deep").unwrap_err();
        assert!(err.contains("deep") && err.contains("not drawn"), "{err}");
        assert!(started.elapsed() < std::time::Duration::from_secs(5), "the refusal takes {:?}", started.elapsed());
    }

    #[test]
    fn a_failed_search_shows_no_hits_and_a_later_good_one_clears_the_failure() {
        let mut s = session_with("A", &[]);
        let water = s.search("water").unwrap();
        assert!(s.hits_answer(water.ticket, Ok(vec![Hit { path: "Water".into(), title: "Water".into() }])));
        let einstein = s.search("einstein").unwrap();
        assert_eq!(s.search_error, None, "a new search clears the last failure");
        assert!(s.hits_answer(einstein.ticket, Err("read error".into())));
        assert!(s.hits.is_empty(), "the list under these words is not the last words' list");
        assert_eq!((s.hits_for.as_str(), s.search_error.as_deref(), s.error.as_deref()), ("einstein", Some("read error"), None));
        let albert = s.search("albert").unwrap();
        assert!(s.hits_answer(albert.ticket, Ok(vec![Hit { path: "Albert".into(), title: "Albert".into() }])));
        assert_eq!((s.hits.len(), s.search_error.as_deref()), (1, None));
        // a failure of another archive is not shown under this one
        let late = s.search("x").unwrap();
        let g = s.open("b.zim".into());
        s.opened(g, Path::new("b.zim"), archive("B", None));
        assert!(!s.hits_answer(late.ticket, Err("old".into())));
        assert_eq!(s.search_error, None);
    }

    #[test]
    fn opening_another_archive_stops_the_search_in_flight() {
        let mut s = session_with("A", &[]);
        let job = s.search("water").unwrap();
        assert!(s.searching());
        let g = s.open("b.zim".into());
        s.opened(g, Path::new("b.zim"), archive("B", None));
        assert!(!s.searching(), "no spinner for a search nobody awaits");
        // nor does a failure of the search carry over to the next archive
        let mut t = session_with("A", &[]);
        let failing = t.search("water").unwrap();
        assert!(t.hits_answer(failing.ticket, Err("read error".into())));
        let g = t.open("b.zim".into());
        t.opened(g, Path::new("b.zim"), archive("B", None));
        assert_eq!(t.search_error, None);
        assert!(!s.hits_answer(job.ticket, Ok(vec![Hit { path: "Water".into(), title: "Water".into() }])));
        assert!(s.hits.is_empty());
    }

    #[test]
    fn a_load_that_could_not_start_clears_only_its_own_wait() {
        let mut s = session_with("A", &[]);
        let old = s.navigate("old").unwrap();
        let new = s.navigate("new").unwrap();
        s.load_not_started(old.ticket, "no thread".into());
        assert!(s.loading(), "the newer load is still awaited");
        assert_eq!(s.error, None);
        s.load_not_started(new.ticket, "no thread".into());
        assert!(!s.loading());
        assert_eq!(s.error.as_deref(), Some("no thread"));
    }

    #[test]
    fn only_the_newest_page_request_is_taken() {
        let mut s = session_with("A", &[]);
        let first = s.navigate("first").unwrap();
        let second = s.navigate("second").unwrap();
        assert!(!s.page_answer(first.ticket, page("first")));
        assert!(s.loading());
        assert!(s.page_answer(second.ticket, page("second")));
        assert!(!s.page_answer(second.ticket, page("second")), "an answer is taken once");
        assert_eq!(shown(&s), Some("second"));
    }

    #[test]
    fn a_cleared_search_and_a_search_of_another_archive_are_dropped() {
        let mut s = session_with("A", &[]);
        let job = s.search("  al ").unwrap();
        assert_eq!((job.query.as_str(), s.hits_for.as_str()), ("al", "al"));
        assert!(s.search("   ").is_none());
        assert!(!s.searching());
        assert!(!s.hits_answer(job.ticket, Ok(vec![Hit { path: "Al".into(), title: "Al".into() }])), "the words were cleared");
        assert!(s.hits.is_empty());
        let job = s.search("be").unwrap();
        assert!(!s.hits_answer(Ticket { archive: job.ticket.archive + 1, id: job.ticket.id }, Ok(vec![Hit { path: "x".into(), title: "x".into() }])));
        assert!(s.hits.is_empty());
        s.close();
        assert!(!s.hits_answer(job.ticket, Ok(vec![Hit { path: "x".into(), title: "x".into() }])));
        assert!(s.search("be").is_none(), "nothing open, nothing searched");
    }

    #[test]
    fn a_link_means_an_entry_a_web_address_or_nothing() {
        assert_eq!(follow("A/page", "Other"), Go::Entry("A/Other".to_string()));
        assert_eq!(follow("page", "https://example.org"), Go::External("https://example.org".to_string()));
        assert_eq!(follow("page", "#top"), Go::Nowhere);
        assert_eq!(follow("page", ""), Go::Nowhere);
    }

    #[test]
    fn a_search_hit_leads_to_a_loadable_page() {
        let fake = Fake::new();
        let hits = fake.search("phys", 10).unwrap();
        assert_eq!(hits, vec![Hit { path: "Physics".to_string(), title: "Physics".to_string() }]);
        assert!(load(&fake, &hits[0].path).is_ok());
        assert!(fake.search("zzz", 10).unwrap().is_empty());
    }

    #[test]
    fn opening_an_archive_names_it() {
        let open = Open::new(Arc::new(Fake::new()), Some("Albert_Einstein".to_string()));
        assert_eq!(open.name, "Fake wiki");
        assert_eq!(open.main.as_deref(), Some("Albert_Einstein"));
        assert_eq!(open.history.current(), None);
    }
}
