//! What the screens are and how the reader responds to buttons, kept out of the window code
//! so it can be tested: which overlay is open, the reader's history and search, and the
//! rules that keep stale answers and half-made confirms from doing the wrong thing.

use crate::reader::{Answer, Article, Hit, Request};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

/// Buttons held this frame (controller and keyboard merged).
#[derive(Default, Clone, Copy, Debug)]
pub struct Held {
    pub left: bool,
    pub right: bool,
    pub up: bool,
    pub down: bool,
    pub a: bool,
    pub b: bool,
    /// Run (X, a trigger, or Shift).
    pub x: bool,
    pub y: bool,
    pub lb: bool,
    pub rb: bool,
    pub start: bool,
    pub stick_x: f32,
}

/// One frame of input: what is held, and what was just pressed (arrows repeat when held).
#[derive(Default, Clone, Debug)]
pub struct Input {
    pub held: Held,
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    pub a: bool,
    pub b: bool,
    pub y: bool,
    pub lb: bool,
    pub rb: bool,
    pub start: bool,
    /// Letters typed on a keyboard (only while a search box is open).
    pub typed: Vec<char>,
    pub backspace: bool,
}

/// Keys on the reader's on-screen keyboard; '<' deletes, '_' is a space.
pub const KEYS: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_<";
pub const READER_LINES: usize = 19;
/// Search results shown (and selectable) at once.
pub const MAX_HITS: usize = 12;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Focus {
    Keys,
    Hits,
}

#[derive(Clone, Debug)]
pub struct Search {
    pub query: String,
    pub hits: Vec<Hit>,
    pub sel: usize,
    pub key: usize,
    pub focus: Focus,
    /// The trimmed query the hits belong to.
    pub asked: String,
    /// When the query last changed; searches wait for a short pause in typing.
    pub changed_at: f64,
}

#[derive(Clone, Debug)]
pub struct ReaderView {
    pub book: PathBuf,
    pub book_name: String,
    pub article: Option<Article>,
    pub history: Vec<String>,
    pub scroll: usize,
    pub link: Option<usize>,
    pub error: Option<String>,
    pub search: Option<Search>,
    /// The request whose answer the reader is waiting for; any other answer is dropped.
    pub waiting: Option<u64>,
    /// The page being loaded is a step back: drop the current page from history when it
    /// arrives (not before, so a failed load keeps history intact).
    pub going_back: bool,
    /// Where B goes when there is no page to go back to.
    pub back_to: Box<Overlay>,
}

#[derive(Clone, Debug)]
pub enum Overlay {
    None,
    Card { wing: usize, item: usize, scroll: usize, confirm: bool, msg: Option<String> },
    WingCard { wing: usize },
    Map { sel: usize, letter: Option<char> },
    Reader(Box<ReaderView>),
    /// Search everything (Y in the hall).
    Find(Box<FindView>),
    /// The Tonight board, opened from the lobby.
    Tonight { sel: usize },
}

impl Overlay {
    /// The screen to come back to after the reader: a game card never comes back still
    /// asking "A again to start".
    pub fn for_return(self) -> Overlay {
        match self {
            Overlay::Card { wing, item, scroll, .. } => Overlay::Card { wing, item, scroll, confirm: false, msg: None },
            other => other,
        }
    }
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub fn next_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

impl ReaderView {
    pub fn new(book: PathBuf, book_name: String, back_to: Overlay) -> ReaderView {
        ReaderView { book, book_name, article: None, history: Vec::new(), scroll: 0, link: None, error: None, search: None, waiting: None, going_back: false, back_to: Box::new(back_to.for_return()) }
    }

    pub fn loading(&self) -> bool {
        self.waiting.is_some()
    }

    /// Sends a request and remembers it as the one to wait for.
    pub fn ask(&mut self, req: Request, send: &mut dyn FnMut(u64, Request)) {
        let id = next_id();
        self.waiting = Some(id);
        send(id, req);
    }

    /// An answer from the reading thread. Answers to anything but the newest request are
    /// dropped (a reader closed and reopened, a page left before it loaded).
    pub fn receive(&mut self, id: u64, ans: Answer) {
        if self.waiting != Some(id) {
            return;
        }
        self.waiting = None;
        match ans {
            Answer::Article { book, article } if book == self.book => {
                if self.going_back {
                    self.history.pop();
                }
                self.going_back = false;
                self.error = None;
                self.scroll = 0;
                self.link = None;
                self.search = None;
                if !article.path.is_empty() && self.history.last() != Some(&article.path) {
                    self.history.push(article.path.clone());
                }
                self.article = Some(article);
            }
            Answer::Article { .. } => {}
            Answer::Hits { query, mut hits } => {
                if let Some(s) = self.search.as_mut()
                    && s.query.trim() == query
                {
                    hits.truncate(MAX_HITS);
                    s.hits = hits;
                    s.asked = query;
                    s.sel = 0;
                    if s.hits.is_empty() {
                        s.focus = Focus::Keys;
                    }
                }
            }
            Answer::Failed(e) => {
                self.going_back = false;
                self.error = Some(e);
            }
        }
    }

    /// One frame of buttons in the reader. Returns true when the reader should close.
    pub fn input(&mut self, inp: &Input, now: f64, send: &mut dyn FnMut(u64, Request)) -> bool {
        if self.search.is_some() {
            return self.search_input(inp, now, send);
        }
        if inp.y {
            self.search = Some(Search { query: String::new(), hits: Vec::new(), sel: 0, key: 0, focus: Focus::Keys, asked: String::new(), changed_at: now });
            return false;
        }
        if inp.b {
            if self.loading() {
                // Wait for the page in flight; a second B must not skip history.
                return false;
            }
            if self.history.len() > 1 {
                let prev = self.history[self.history.len() - 2].clone();
                self.going_back = true;
                let book = self.book.clone();
                self.ask(Request::Load { book, path: prev }, send);
                return false;
            }
            return true;
        }
        let Some(article) = &self.article else { return false };
        let max_scroll = article.lines.len().saturating_sub(READER_LINES);
        if inp.down {
            self.scroll = (self.scroll + 1).min(max_scroll);
            self.link = None;
        }
        if inp.up {
            self.scroll = self.scroll.saturating_sub(1);
            self.link = None;
        }
        if inp.rb {
            self.scroll = (self.scroll + READER_LINES - 2).min(max_scroll);
            self.link = None;
        }
        if inp.lb {
            self.scroll = self.scroll.saturating_sub(READER_LINES - 2);
            self.link = None;
        }
        if inp.right || inp.left {
            let lines = article.link_lines();
            let mut order: Vec<usize> = (0..article.links.len()).collect();
            order.sort_by_key(|k| lines[*k]);
            let on_screen = |k: &usize| lines[*k] >= self.scroll && lines[*k] < self.scroll + READER_LINES;
            let next = match self.link.and_then(|cur| order.iter().position(|k| *k == cur)) {
                Some(p) if inp.right => order.get(p + 1).copied(),
                Some(p) => p.checked_sub(1).map(|q| order[q]),
                None if inp.right => order.iter().copied().find(|k| lines[*k] >= self.scroll),
                None => order.iter().rev().copied().find(on_screen).or(order.iter().rev().copied().find(|k| lines[*k] < self.scroll)),
            };
            if let Some(k) = next {
                self.link = Some(k);
                let l = lines[k];
                if l < self.scroll {
                    self.scroll = l;
                } else if l >= self.scroll + READER_LINES {
                    self.scroll = (l + 1).saturating_sub(READER_LINES).min(max_scroll);
                }
            }
        }
        if inp.a
            && let Some(k) = self.link
            && let Some(p) = article.links.get(k).cloned()
        {
            let book = self.book.clone();
            self.ask(Request::Load { book, path: p }, send);
        }
        false
    }

    fn search_input(&mut self, inp: &Input, now: f64, send: &mut dyn FnMut(u64, Request)) -> bool {
        let book = self.book.clone();
        let loading = self.loading();
        let s = self.search.as_mut().expect("search is open");
        if inp.b {
            self.search = None;
            return self.article.is_none();
        }
        let mut changed = false;
        for c in &inp.typed {
            s.query.push(*c);
            changed = true;
        }
        if inp.backspace && s.query.pop().is_some() {
            changed = true;
        }
        match s.focus {
            Focus::Keys => {
                if inp.left {
                    s.key = (s.key + KEYS.len() - 1) % KEYS.len();
                }
                if inp.right {
                    s.key = (s.key + 1) % KEYS.len();
                }
                if inp.down && !s.hits.is_empty() {
                    s.focus = Focus::Hits;
                }
                if inp.a {
                    match KEYS.as_bytes()[s.key] {
                        b'<' => {
                            s.query.pop();
                        }
                        b'_' => s.query.push(' '),
                        c => s.query.push(c.to_ascii_lowercase() as char),
                    }
                    changed = true;
                }
            }
            Focus::Hits => {
                if inp.up {
                    if s.sel == 0 {
                        s.focus = Focus::Keys;
                    } else {
                        s.sel -= 1;
                    }
                }
                if inp.down && s.sel + 1 < s.hits.len().min(MAX_HITS) {
                    s.sel += 1;
                }
            }
        }
        if changed {
            s.changed_at = now;
        }
        let open_hit = (inp.a && s.focus == Focus::Hits) || (inp.start && !s.hits.is_empty());
        if open_hit {
            if let Some(h) = s.hits.get(s.sel).cloned() {
                self.ask(Request::Load { book, path: h.path }, send);
            }
            return false;
        }
        let q = s.query.trim().to_string();
        if !q.is_empty() && q != s.asked && now - s.changed_at > 0.25 && !loading {
            s.asked = q.clone();
            self.ask(Request::Search { book, query: q }, send);
        }
        false
    }
}

/// First letters of a wing's titles after its front row, A to Z ('#' for digits).
pub fn letters(titles: &[String], front: usize) -> Vec<char> {
    let mut out: Vec<char> = titles
        .iter()
        .skip(front)
        .map(|t| {
            let c = t.chars().find(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase()).unwrap_or('#');
            if c.is_ascii_digit() { '#' } else { c }
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// First row to show so `sel` stays on screen in a list of `n` showing `rows` at once.
pub fn window_start(sel: usize, n: usize, rows: usize) -> usize {
    if n <= rows { 0 } else { sel.saturating_sub(rows - 1).min(n - rows) }
}

// ------------------------------------------------------------------ search everything

/// Results shown for a search across the museum (a Wikipedia row may follow).
pub const MAX_FOUND: usize = 11;

/// How well a title matches: lower is better; None when some query word is missing.
pub fn match_score(title: &str, query: &str) -> Option<u8> {
    let t = title.to_ascii_lowercase();
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return None;
    }
    if !q.split_whitespace().all(|w| t.contains(w)) {
        return None;
    }
    Some(if t == q {
        0
    } else if t.starts_with(&q) {
        1
    } else if t.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w.starts_with(q.split_whitespace().next().unwrap_or(""))) {
        2
    } else {
        3
    })
}

/// Everything in the museum whose title matches, best first (ties keep museum order).
pub fn find(titles: &[Vec<String>], query: &str) -> Vec<(usize, usize)> {
    let mut hits: Vec<(u8, usize, usize)> = Vec::new();
    for (wi, items) in titles.iter().enumerate() {
        for (ii, t) in items.iter().enumerate() {
            if let Some(sc) = match_score(t, query) {
                hits.push((sc, wi, ii));
            }
        }
    }
    hits.sort();
    hits.into_iter().take(MAX_FOUND).map(|(_, w, i)| (w, i)).collect()
}

#[derive(Clone, Debug)]
pub struct FindView {
    pub query: String,
    pub key: usize,
    pub focus: Focus,
    pub sel: usize,
    pub results: Vec<(usize, usize)>,
    /// Whether "Search Wikipedia" is offered as the last row.
    pub wiki: bool,
}

/// What a press in the search box asks the museum to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FindStep {
    Stay,
    Close,
    Open(usize, usize),
    ReadWiki(String),
}

impl FindView {
    pub fn new(wiki: bool) -> FindView {
        FindView { query: String::new(), key: 0, focus: Focus::Keys, sel: 0, results: Vec::new(), wiki }
    }

    /// Rows in the results list, the Wikipedia row included.
    pub fn rows(&self) -> usize {
        self.results.len() + usize::from(self.wiki && !self.query.trim().is_empty())
    }

    pub fn input(&mut self, inp: &Input, titles: &[Vec<String>]) -> FindStep {
        if inp.b {
            return FindStep::Close;
        }
        let mut changed = false;
        for c in &inp.typed {
            self.query.push(*c);
            changed = true;
        }
        if inp.backspace && self.query.pop().is_some() {
            changed = true;
        }
        match self.focus {
            Focus::Keys => {
                if inp.left {
                    self.key = (self.key + KEYS.len() - 1) % KEYS.len();
                }
                if inp.right {
                    self.key = (self.key + 1) % KEYS.len();
                }
                if inp.down && self.rows() > 0 {
                    self.focus = Focus::Hits;
                    self.sel = 0;
                }
                if inp.a {
                    match KEYS.as_bytes()[self.key] {
                        b'<' => {
                            self.query.pop();
                        }
                        b'_' => self.query.push(' '),
                        c => self.query.push(c.to_ascii_lowercase() as char),
                    }
                    changed = true;
                }
            }
            Focus::Hits => {
                if inp.up {
                    if self.sel == 0 {
                        self.focus = Focus::Keys;
                    } else {
                        self.sel -= 1;
                    }
                }
                if inp.down && self.sel + 1 < self.rows() {
                    self.sel += 1;
                }
            }
        }
        if changed {
            self.results = find(titles, &self.query);
            self.sel = 0;
            if self.rows() == 0 {
                self.focus = Focus::Keys;
            }
        }
        let pick = (inp.a && self.focus == Focus::Hits) || (inp.start && self.rows() > 0);
        if pick {
            return match self.results.get(self.sel) {
                Some(&(w, i)) => FindStep::Open(w, i),
                None if self.wiki => FindStep::ReadWiki(self.query.trim().to_string()),
                None => FindStep::Stay,
            };
        }
        FindStep::Stay
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::layout;

    fn view() -> ReaderView {
        ReaderView::new(PathBuf::from("w.zim"), "Wikipedia".into(), Overlay::None)
    }

    fn page(path: &str, links: &[&str]) -> Answer {
        let body: String = links.iter().map(|l| format!("<p><a href=\"{l}\">{l}</a></p>")).collect();
        Answer::Article { book: PathBuf::from("w.zim"), article: layout(&format!("<html><body>{body}</body></html>"), path, path, 400) }
    }

    fn press(f: impl FnOnce(&mut Input)) -> Input {
        let mut i = Input::default();
        f(&mut i);
        i
    }

    #[test]
    fn map_letters_skip_the_front_row_and_sort() {
        let t: Vec<String> = ["Hades", "Bayonetta", "celeste", "Animal Well", "1942", "Celeste 2"].iter().map(|s| s.to_string()).collect();
        assert_eq!(letters(&t, 2), vec!['#', 'A', 'C'], "front row (Hades, Bayonetta) left out; A to Z");
        assert!(letters(&t, 6).is_empty());
    }

    #[test]
    fn long_lists_scroll_to_keep_the_selection_visible() {
        assert_eq!(window_start(0, 5, 8), 0);
        assert_eq!(window_start(9, 12, 8), 2);
        assert_eq!(window_start(11, 12, 8), 4);
        assert_eq!(window_start(3, 12, 8), 0);
        assert!(match_score("Zelda", "...").is_none() || match_score("Zelda", "...") == Some(3), "punctuation-only query does not panic");
    }

    #[test]
    fn search_ranks_exact_then_prefix_then_words() {
        let titles = vec![vec!["The Legend of Zelda".to_string(), "Zelda II".into(), "Celeste".into()], vec!["Zelda".into(), "Wikipedia English".into()]];
        assert_eq!(find(&titles, "zelda"), vec![(1, 0), (0, 1), (0, 0)]);
        assert_eq!(find(&titles, "legend zelda"), vec![(0, 0)], "every word must be there");
        assert!(find(&titles, "   ").is_empty());
        assert_eq!(find(&titles, "wiki"), vec![(1, 1)]);
    }

    #[test]
    fn search_box_types_finds_and_opens() {
        let titles = vec![vec!["Celeste".to_string(), "Hades".into()]];
        let mut f = FindView::new(true);
        let typed = press(|i| i.typed = "hade".chars().collect());
        assert_eq!(f.input(&typed, &titles), FindStep::Stay);
        assert_eq!(f.results, vec![(0, 1)]);
        assert_eq!(f.rows(), 2, "one result and the Wikipedia row");
        f.input(&press(|i| i.down = true), &titles);
        assert_eq!(f.input(&press(|i| i.a = true), &titles), FindStep::Open(0, 1));
        f.input(&press(|i| i.down = true), &titles);
        assert_eq!(f.input(&press(|i| i.a = true), &titles), FindStep::ReadWiki("hade".into()));
        assert_eq!(f.input(&press(|i| i.b = true), &titles), FindStep::Close);
        let mut none = FindView::new(false);
        none.input(&press(|i| i.typed = "zzz".chars().collect()), &titles);
        assert_eq!(none.rows(), 0);
        assert_eq!(none.input(&press(|i| i.start = true), &titles), FindStep::Stay);
    }

    #[test]
    fn late_answers_are_dropped() {
        let mut v = view();
        let mut sent = Vec::new();
        v.ask(Request::Load { book: v.book.clone(), path: "A".into() }, &mut |id, _| sent.push(id));
        v.ask(Request::Load { book: v.book.clone(), path: "B".into() }, &mut |id, _| sent.push(id));
        v.receive(sent[0], page("A", &[]));
        assert!(v.article.is_none(), "the older request's answer is ignored");
        v.receive(sent[1], page("B", &[]));
        assert_eq!(v.article.as_ref().unwrap().path, "B");
        assert_eq!(v.history, vec!["B"]);
    }

    #[test]
    fn back_pops_history_only_when_the_page_arrives() {
        let mut v = view();
        let mut last = 0;
        for p in ["A", "B"] {
            v.ask(Request::Load { book: v.book.clone(), path: p.into() }, &mut |id, _| last = id);
            v.receive(last, page(p, &[]));
        }
        assert_eq!(v.history, vec!["A", "B"]);
        let b = press(|i| i.b = true);
        assert!(!v.input(&b, 0.0, &mut |id, _| last = id));
        assert_eq!(v.history, vec!["A", "B"], "nothing dropped before the page loads");
        assert!(!v.input(&b, 0.0, &mut |_, _| panic!("a second B while loading sends nothing")));
        v.receive(last, Answer::Failed("x".into()));
        assert_eq!(v.history, vec!["A", "B"], "a failed back keeps history");
        v.input(&b, 0.0, &mut |id, _| last = id);
        v.receive(last, page("A", &[]));
        assert_eq!(v.history, vec!["A"]);
        assert!(v.input(&b, 0.0, &mut |_, _| {}), "B on the first page closes the reader");
    }

    #[test]
    fn search_results_match_a_trimmed_query_and_are_capped() {
        let mut v = view();
        v.input(&press(|i| i.y = true), 0.0, &mut |_, _| {});
        let mut asked = None;
        v.input(&press(|i| i.typed = "zelda ".chars().collect()), 1.0, &mut |_, _| {});
        v.input(&Input::default(), 2.0, &mut |id, r| {
            if let Request::Search { query, .. } = r {
                asked = Some((id, query));
            }
        });
        let (id, q) = asked.expect("a search was sent after the pause");
        assert_eq!(q, "zelda");
        let hits = (0..40).map(|i| Hit { title: format!("Zelda {i}"), path: format!("Z{i}") }).collect();
        v.receive(id, Answer::Hits { query: q, hits });
        let s = v.search.as_ref().unwrap();
        assert_eq!(s.hits.len(), MAX_HITS, "trailing space no longer hides results; list capped");
        // Down walks the results but never past the last one shown.
        let down = press(|i| i.down = true);
        for _ in 0..30 {
            v.input(&down, 3.0, &mut |_, _| {});
        }
        assert_eq!(v.search.as_ref().unwrap().sel, MAX_HITS - 1);
    }

    #[test]
    fn links_step_in_order_and_a_opens_the_selected_one() {
        let mut v = view();
        let mut last = 0;
        v.ask(Request::Load { book: v.book.clone(), path: "P".into() }, &mut |id, _| last = id);
        v.receive(last, page("P", &["One", "Two", "Three"]));
        let right = press(|i| i.right = true);
        v.input(&right, 0.0, &mut |_, _| {});
        v.input(&right, 0.0, &mut |_, _| {});
        let mut opened = None;
        v.input(&press(|i| i.a = true), 0.0, &mut |_, r| {
            if let Request::Load { path, .. } = r {
                opened = Some(path);
            }
        });
        assert_eq!(opened.as_deref(), Some("Two"));
    }

    #[test]
    fn coming_back_from_the_reader_cancels_a_pending_confirm() {
        let card = Overlay::Card { wing: 1, item: 2, scroll: 3, confirm: true, msg: Some("Runs eden.exe".into()) };
        let v = ReaderView::new(PathBuf::from("w.zim"), "W".into(), card);
        match *v.back_to {
            Overlay::Card { confirm, msg, scroll, .. } => {
                assert!(!confirm, "a single A after the reader must not start the game");
                assert!(msg.is_none());
                assert_eq!(scroll, 3);
            }
            _ => panic!(),
        }
    }

    #[test]
    fn scrolling_stays_in_bounds_for_short_and_empty_pages() {
        let mut v = view();
        let mut last = 0;
        v.ask(Request::Load { book: v.book.clone(), path: "S".into() }, &mut |id, _| last = id);
        v.receive(last, page("S", &[]));
        for f in [|i: &mut Input| i.down = true, |i: &mut Input| i.rb = true, |i: &mut Input| i.up = true, |i: &mut Input| i.lb = true] {
            v.input(&press(f), 0.0, &mut |_, _| {});
            assert_eq!(v.scroll, 0);
        }
    }
}
