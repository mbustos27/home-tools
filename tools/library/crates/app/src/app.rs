//! The window: what is on the drive (flags, search, shelves, filters, a list, details, the drive's numbers) and a reader for the ZIMs in it. All the decisions are in the pure modules (`library_core::browse`,
//! `library_core::flags`, `reader`, `html`) and in the small pure functions here; this file draws them and moves work off the screen thread. The window only reads: it opens files for reading, never
//! writes to the library. A PDF the person clicks is copied to the temp folder and handed to Windows to open.
use crate::html::Page;
use crate::reader::{self, Content, Go, Hit, LoadJob, Loaded, Opened, SearchJob, Session, Ticket};
use crate::theme::{self, Palette};
use crate::{documents, page_view, zim_archive};
use eframe::egui::{self, Align, Color32, FontId, Key, Layout, RichText, Sense, Stroke, Vec2};
use library_core::basis::Basis;
use library_core::browse::{self, Narrow, Sort};
use library_core::flags::human as human_bytes;
use library_core::flags::{self, Severity, Show};
use library_core::shelf::Shelves;
use library_core::titles::Titles;
use library_core::view::{self, Row, State};
use library_sys::reading::{self, Reading};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

/// A library read that takes longer than this ends in an error (UX rule 18); its answer is dropped if it comes later.
const READ_LIMIT: Duration = Duration::from_secs(20);
/// Library reads still running, including ones given up on after `READ_LIMIT`. A read that blocks on a drive that does not answer cannot be stopped, so no new one starts while one is still out:
/// a hung drive costs one stuck thread, not one more every 50 seconds.
static READS_RUNNING: AtomicUsize = AtomicUsize::new(0);

/// Counts a running read; the count goes down when the thread ends, however it ends.
struct RunningRead;

impl RunningRead {
    fn begin() -> RunningRead {
        READS_RUNNING.fetch_add(1, Ordering::SeqCst);
        RunningRead
    }
}

impl Drop for RunningRead {
    fn drop(&mut self) {
        READS_RUNNING.fetch_sub(1, Ordering::SeqCst);
    }
}
/// How strongly a picture from an earlier read is drawn when the latest read failed.
const STALE_OPACITY: f32 = 0.5;
/// The words on the drive tiles when they come from an earlier read.
const LAST_GOOD: &str = " (last good read)";
const LIBRARY_SEARCH: &str = "library-search";
const TITLE_SEARCH: &str = "title-search";

/// What the window was started with.
pub struct Config {
    pub root: PathBuf,
    pub shelves: Option<Shelves>,
    pub titles: Titles,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Library,
    Read,
}

/// Things to do once the library is read, for screenshots and for opening straight into a page.
#[derive(Default)]
pub struct Startup {
    pub tab: Option<Tab>,
    pub select: Option<String>,
    pub query: Option<String>,
    pub sort: Option<Sort>,
    pub shelf: Option<String>,
    pub state: Option<String>,
    pub basis: Option<String>,
    /// A ZIM under the library root, as the manifest spells it (`zim/name.zim`).
    pub open_zim: Option<String>,
    /// Used only with the ZIM `open_zim` names, and dropped when that open fails or is replaced.
    pub page: Option<String>,
    pub search: Option<String>,
    pub screenshot: Option<PathBuf>,
}

enum Msg {
    Read {
        serial: u64,
        result: Result<Reading, String>,
    },
    Opened {
        generation: u64,
        path: PathBuf,
        result: Result<(Arc<dyn reader::Archive>, Option<String>), String>,
    },
    Page {
        ticket: Ticket,
        result: Result<Loaded, String>,
    },
    Hits {
        ticket: Ticket,
        result: Result<Vec<Hit>, String>,
    },
    /// A PDF was handed to Windows, or why not.
    Document {
        name: String,
        result: Result<(), String>,
    },
}

/// The reader's own on-screen state: what is typed and what was clicked. Which answers count is `reader::Session`'s business.
#[derive(Default)]
struct ReaderUi {
    note: Option<String>,
    query: String,
    edited: Option<Instant>,
    /// A link clicked this frame, to open after drawing.
    pending: Option<String>,
}

/// The library reads, one at a time. Each read has a serial and an answer is taken only while its read is the one awaited, so the answer to a read that ran out of time is dropped when it
/// comes. A read that takes longer than `READ_LIMIT` ends in an error. The last good picture is kept, to be drawn dimmed as such.
struct Reads<T> {
    serial: u64,
    awaited: Option<(u64, Instant)>,
    last: Option<T>,
    error: Option<String>,
    /// When the latest read ended (answered, failed or out of time): the half-minute re-read counts from here.
    ended: Instant,
}

impl<T> Reads<T> {
    fn new(now: Instant) -> Reads<T> {
        Reads { serial: 0, awaited: None, last: None, error: None, ended: now }
    }

    /// Starts a read and returns its serial; `None` while one is still awaited.
    fn start(&mut self, now: Instant) -> Option<u64> {
        if self.awaited.is_some() {
            return None;
        }
        self.serial += 1;
        self.awaited = Some((self.serial, now));
        Some(self.serial)
    }

    /// Takes a read's answer; false when it was dropped (it ran out of time, or it is not the read awaited).
    fn answer(&mut self, serial: u64, result: Result<T, String>, now: Instant) -> bool {
        if self.awaited.map(|(s, _)| s) != Some(serial) {
            return false;
        }
        self.awaited = None;
        self.ended = now;
        match result {
            Ok(t) => {
                self.last = Some(t);
                self.error = None;
            }
            Err(e) => self.error = Some(e),
        }
        true
    }

    /// Ends the awaited read when it has run out of time; true when it did.
    fn expire(&mut self, now: Instant) -> bool {
        match self.awaited {
            Some((_, started)) if now.saturating_duration_since(started) >= READ_LIMIT => {
                self.awaited = None;
                self.ended = now;
                self.error = Some(format!("The library read did not finish within {} seconds.", READ_LIMIT.as_secs()));
                true
            }
            _ => false,
        }
    }

    fn loading(&self) -> bool {
        self.awaited.is_some()
    }

    /// The picture on screen is from an earlier read: the latest one failed.
    fn stale(&self) -> bool {
        self.error.is_some() && self.last.is_some()
    }

    /// How long until the awaited read runs out of time.
    fn time_left(&self, now: Instant) -> Option<Duration> {
        self.awaited.map(|(_, started)| READ_LIMIT.saturating_sub(now.saturating_duration_since(started)))
    }
}

/// The line under the header that says how old the picture is. `shown_age` is the age in seconds of the picture on screen, `None` when there is none.
fn stamp(loading: bool, failed: bool, shown_age: Option<u64>) -> String {
    let again = if loading { " Reading again\u{2026}" } else { "" };
    match (shown_age, failed) {
        (None, true) => format!("The read failed.{again}"),
        (None, false) if loading => "Reading the library\u{2026}".to_string(),
        (None, false) => "Nothing read.".to_string(),
        (Some(a), true) => format!("The latest read failed. Showing the read from {}.{again}", age(a)),
        (Some(a), false) if loading => format!("Reading the library\u{2026} Showing the read from {}.", age(a)),
        (Some(a), false) => format!("Read {}. Sizes only; bytes are not re-read here.", age(a)),
    }
}

fn language_name(code: &str) -> Option<&'static str> {
    Some(match code {
        "en" => "English",
        "es" => "Spanish",
        "de" => "German",
        "fr" => "French",
        "it" => "Italian",
        "pt" => "Portuguese",
        "ru" => "Russian",
        "nl" => "Dutch",
        "pl" => "Polish",
        "sv" => "Swedish",
        "ja" => "Japanese",
        "zh" => "Chinese",
        "ko" => "Korean",
        "ar" => "Arabic",
        "he" => "Hebrew",
        "tr" => "Turkish",
        "uk" => "Ukrainian",
        "cs" => "Czech",
        "fi" => "Finnish",
        "da" => "Danish",
        "el" => "Greek",
        "hu" => "Hungarian",
        _ => return None,
    })
}

/// A language and an edition read from a ZIM's file name ("wikipedia_en_all_nopic_2026-06.zim"). Only a code that is a known language counts, so a word in the name is never read as one.
pub fn file_facts(path: &str) -> (Option<&'static str>, Option<String>) {
    let file = path.rsplit('/').next().unwrap_or(path);
    let parts: Vec<&str> = file.trim_end_matches(".zim").split('_').collect();
    let lang = parts
        .iter()
        .skip(1)
        .find_map(|p| language_name(p.split('-').next().unwrap_or("")).filter(|_| p.len() <= 24 && p.chars().all(|c| c.is_ascii_lowercase() || c == '-')));
    let edition = parts.iter().find_map(|p| {
        let (year, month) = (p.get(..4)?, p.get(5..7)?);
        let digits = |t: &str| t.chars().all(|c| c.is_ascii_digit());
        (p.as_bytes().get(4) == Some(&b'-') && digits(year) && digits(month)).then(|| format!("{year}-{month}"))
    });
    (lang, edition)
}

fn age(seconds: u64) -> String {
    match seconds {
        0..=4 => "just now".to_string(),
        5..=89 => format!("{seconds} s ago"),
        90..=5399 => format!("{} min ago", (seconds + 30) / 60),
        _ => format!("{} h ago", (seconds + 1800) / 3600),
    }
}

/// A state's words in the filters and the empty-result sentence.
fn state_label(key: &str) -> &str {
    match key {
        "held" => "Held",
        "missing" => "Missing",
        "changed" => "Size changed",
        "unchecked" => "Could not be checked",
        "unlisted" => "Not listed",
        other => other,
    }
}

/// A rights basis in a reader's words, as the filter shows it.
fn basis_label(value: &str) -> &'static str {
    Basis::parse(value).map_or(view::NO_RIGHTS_LABEL, Basis::label)
}

/// `fetch` sets a download that failed the site's checksum aside under this name: it is not recorded and not to be trusted (the browser page's `.library-bad` check).
fn failed_checksum(path: &str) -> bool {
    path.to_lowercase().ends_with(".library-bad")
}

/// The reason for an open rights question, which stays on the row (UX rule 10); every other note is under Details.
fn open_rights_note(row: &Row) -> Option<&str> {
    (row.basis == Some(Basis::Unknown) && !row.note.trim().is_empty()).then_some(row.note.trim())
}

/// What a search that found nothing names: the words and each filter that is set, so a person can see what to loosen (logic.js `narrowingParts`).
fn narrowing_parts(narrow: &Narrow, shelf_title: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let q = narrow.query.trim();
    if !q.is_empty() {
        parts.push(format!("\u{201c}{q}\u{201d}"));
    }
    if !narrow.shelf.is_empty() {
        parts.push(format!("shelf {}", if shelf_title.is_empty() { narrow.shelf.as_str() } else { shelf_title }));
    }
    if !narrow.state.is_empty() {
        parts.push(format!("state {}", state_label(&narrow.state)));
    }
    if !narrow.basis.is_empty() {
        parts.push(format!("rights {}", basis_label(&narrow.basis)));
    }
    parts
}

/// The sentence for a search and filters that matched nothing.
fn no_match_text(narrow: &Narrow, shelf_title: &str) -> String {
    format!(
        "No item matches {}. Every word must appear in the name, path, shelf, source, note, rights or state.",
        narrowing_parts(narrow, shelf_title).join(" with ")
    )
}

/// The held ZIM that `--open-zim` names: a path inside the library folder as the manifest spells it (`zim/name.zim`; `\` is read as `/`). An absolute path, a drive, `..`, or anything that is
/// not a held ZIM row of this library is refused with a sentence that says why. `rows` is `None` when the library could not be read.
pub fn startup_zim(given: &str, rows: Option<&[Row]>) -> Result<String, String> {
    let spelled = given.trim().replace('\\', "/");
    let rel = spelled.trim_start_matches("./");
    if rel.is_empty() || rel.starts_with('/') || rel.contains(':') || rel.split('/').any(|part| part == "..") {
        return Err(format!("--open-zim takes a path inside the library folder, like zim/name.zim; {given:?} is not one, so nothing was opened."));
    }
    let Some(rows) = rows else {
        return Err(format!("The library could not be read, so {rel} could not be checked and was not opened."));
    };
    let row = rows.iter().find(|r| r.path == rel).or_else(|| rows.iter().find(|r| r.path.eq_ignore_ascii_case(rel)));
    match row {
        None => Err(format!("{rel} is not an item in this library, so it was not opened.")),
        Some(r) if !r.zim => Err(format!("{} is not a ZIM, so it was not opened.", r.path)),
        Some(r) if r.state != State::Held => Err(format!("{} is not held at its recorded size, so it was not opened.", r.path)),
        Some(r) => Ok(r.path.clone()),
    }
}

/// What a screen reader says for a row: its name and what is not plain about it.
fn row_label(row: &Row) -> String {
    let mut parts = vec![row.name.clone()];
    if row.state != State::Held {
        parts.push(state_label(row.state.key()).to_string());
    }
    if failed_checksum(&row.path) {
        parts.push("Failed its checksum".to_string());
    }
    parts.push(view::rights_label(row).to_string());
    parts.push(human_bytes(row.bytes));
    parts.join(", ")
}

fn spawn_read(cfg: &Arc<Config>, tx: &Sender<Msg>, ctx: &egui::Context, serial: u64) {
    let (cfg, tx, ctx) = (cfg.clone(), tx.clone(), ctx.clone());
    let running = RunningRead::begin();
    let failed_tx = tx.clone();
    let spawned = std::thread::Builder::new().spawn(move || {
        let _running = running;
        let manifest = cfg.root.join("manifest.csv");
        // a panic in the read is an answer too, so the window never waits on a thread that is gone
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| reading::read_library(&cfg.root, &manifest, cfg.shelves.as_ref(), &cfg.titles)))
            .unwrap_or_else(|_| Err("the library read stopped unexpectedly".to_string()));
        let _ = tx.send(Msg::Read { serial, result });
        ctx.request_repaint();
    });
    if let Err(e) = spawned {
        let _ = failed_tx.send(Msg::Read { serial, result: Err(format!("could not start reading the library: {e}")) });
    }
}

/// Draws one line of text clipped to `max_width` with an ellipsis, at `pos`.
fn line(painter: &egui::Painter, pos: egui::Pos2, text: &str, font: FontId, color: Color32, max_width: f32) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, color);
    job.wrap.max_width = max_width.max(10.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = painter.layout_job(job);
    painter.galley(pos, galley, color);
}

/// A focus ring on a painted row or card, so a keyboard user sees where they are.
fn focus_ring(painter: &egui::Painter, response: &egui::Response, rect: egui::Rect, pal: &Palette) {
    if response.has_focus() {
        painter.rect_stroke(rect.shrink(1.0), 8.0, Stroke::new(2.0_f32, pal.accent), egui::StrokeKind::Inside);
    }
}

/// A box with a solid scroll bar, so a person can see there is more in it.
fn solid_scroll(ui: &mut egui::Ui) {
    ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
}

pub struct App {
    cfg: Arc<Config>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    tab: Tab,
    reads: Reads<Reading>,
    narrow: Narrow,
    sort: Sort,
    selected: Option<String>,
    session: Session,
    reader: ReaderUi,
    startup: Startup,
    frames: u32,
    settled_at: Option<u32>,
    shot_asked: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, cfg: Config, startup: Startup) -> App {
        theme::install_fonts(&cc.egui_ctx);
        theme::style(&cc.egui_ctx);
        let (tx, rx) = channel();
        let cfg = Arc::new(cfg);
        let now = Instant::now();
        let mut reads = Reads::new(now);
        if let Some(serial) = reads.start(now) {
            spawn_read(&cfg, &tx, &cc.egui_ctx, serial);
        }
        let narrow = Narrow {
            query: startup.query.clone().unwrap_or_default(),
            shelf: startup.shelf.clone().unwrap_or_default(),
            state: startup.state.clone().unwrap_or_default(),
            basis: startup.basis.clone().unwrap_or_default(),
        };
        App {
            cfg,
            tx,
            rx,
            tab: startup.tab.unwrap_or(Tab::Library),
            reads,
            narrow,
            sort: startup.sort.unwrap_or_default(),
            selected: startup.select.clone(),
            session: Session::default(),
            reader: ReaderUi::default(),
            startup,
            frames: 0,
            settled_at: None,
            shot_asked: false,
        }
    }

    fn refresh(&mut self, ctx: &egui::Context) {
        if READS_RUNNING.load(Ordering::SeqCst) > 0 && !self.reads.loading() {
            // the last read is still stuck on the drive; its time ran out and the window said so
            return;
        }
        if let Some(serial) = self.reads.start(Instant::now()) {
            spawn_read(&self.cfg, &self.tx, ctx, serial);
        }
    }

    // ---- messages from the worker threads ----

    fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Read { serial, result } => {
                    let good = result.is_ok();
                    if self.reads.answer(serial, result, Instant::now()) {
                        if good && let Some(r) = &self.reads.last {
                            browse::reconcile(&mut self.narrow, &view::facets(&r.view));
                        }
                        self.run_startup(ctx);
                    }
                }
                Msg::Opened { generation, path, result } => match self.session.opened(generation, &path, result) {
                    Opened::Ready { main } => {
                        self.reader = ReaderUi::default();
                        self.tab = Tab::Read;
                        if let Some(p) = self.startup.page.take().or(main) {
                            self.navigate(&p, ctx);
                        }
                        if let Some(q) = self.startup.search.take() {
                            self.reader.query = q;
                            self.reader.edited = Some(Instant::now() - Duration::from_secs(1));
                        }
                    }
                    Opened::Failed => self.drop_startup_reader(),
                    Opened::Dropped => {}
                },
                Msg::Page { ticket, result } => {
                    self.session.page_answer(ticket, result);
                }
                Msg::Hits { ticket, result } => {
                    self.session.hits_answer(ticket, result);
                }
                Msg::Document { name, result } => {
                    self.reader.note = Some(match result {
                        Ok(()) => format!("Opened {name} in your PDF program."),
                        Err(e) => e,
                    });
                }
            }
        }
        if self.reads.expire(Instant::now()) {
            self.run_startup(ctx);
        }
    }

    /// `--page` and `--search` belong to the `--open-zim` open only: dropped when it fails or another open replaces it.
    fn drop_startup_reader(&mut self) {
        self.startup.page = None;
        self.startup.search = None;
    }

    fn run_startup(&mut self, ctx: &egui::Context) {
        let Some(given) = self.startup.open_zim.take() else { return };
        match startup_zim(&given, self.reads.last.as_ref().map(|r| r.view.rows.as_slice())) {
            Ok(rel) => {
                let full = self.cfg.root.join(rel.replace('/', "\\"));
                self.open_zim(full, true, ctx);
                // the opening line, and an error if the open fails, are on the Read tab
                self.tab = Tab::Read;
            }
            Err(e) => {
                eprintln!("{e}");
                self.session.error = Some(e);
                self.tab = Tab::Read;
                self.drop_startup_reader();
            }
        }
    }

    // ---- the reader's actions ----

    fn open_zim(&mut self, path: PathBuf, from_startup: bool, ctx: &egui::Context) {
        if !from_startup {
            self.drop_startup_reader();
        }
        let generation = self.session.open(path.clone());
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let result = std::panic::catch_unwind(|| zim_archive::open(&path)).unwrap_or_else(|_| Err("opening the file stopped unexpectedly".to_string()));
            let _ = tx.send(Msg::Opened { generation, path, result });
            ctx.request_repaint();
        });
    }

    fn spawn_load(&mut self, job: Option<LoadJob>, ctx: &egui::Context) {
        let Some(LoadJob { ticket, archive, path }) = job else { return };
        self.reader.note = None;
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        // reading and parsing an article recurses through its HTML: give the thread room, so a deeply nested page cannot overflow its stack
        let spawned = std::thread::Builder::new().stack_size(32 * 1024 * 1024).spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| reader::load(archive.as_ref(), &path)))
                .unwrap_or_else(|_| Err("reading the page stopped unexpectedly".to_string()));
            let _ = tx.send(Msg::Page { ticket, result });
            ctx.request_repaint();
        });
        if let Err(e) = spawned {
            self.session.load_not_started(ticket, format!("could not start reading the page: {e}"));
        }
    }

    /// Copies a PDF out of the archive and lets Windows open it, off the screen thread.
    fn open_document(&mut self, path: &str, ctx: &egui::Context) {
        let Some(archive) = self.session.open.as_ref().map(|o| o.archive.clone()) else { return };
        let name = path.rsplit('/').next().unwrap_or(path).to_string();
        self.reader.note = Some(format!("Opening {name}\u{2026}"));
        let (tx, ctx, path) = (self.tx.clone(), ctx.clone(), path.to_string());
        std::thread::spawn(move || {
            let copy = || {
                let raw = archive.read(&path)?.ok_or_else(|| format!("{path} is not in this archive"))?;
                let file = documents::save_copy(&documents::copies_dir(), &archive.name(), &raw.path, &raw.bytes)?;
                std::process::Command::new("explorer.exe").arg(&file).spawn().map(drop).map_err(|e| format!("Windows could not open {}: {e}", file.display()))
            };
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(copy)).unwrap_or_else(|_| Err("reading the document stopped unexpectedly".to_string()));
            let _ = tx.send(Msg::Document { name, result });
            ctx.request_repaint();
        });
    }

    fn navigate(&mut self, path: &str, ctx: &egui::Context) {
        if documents::is_pdf(path) {
            self.open_document(path, ctx);
            return;
        }
        let job = self.session.navigate(path);
        self.spawn_load(job, ctx);
    }

    fn go_history(&mut self, back: bool, ctx: &egui::Context) {
        let job = self.session.step(back);
        self.spawn_load(job, ctx);
    }

    fn search(&mut self, ctx: &egui::Context) {
        let Some(SearchJob { ticket, archive, query }) = self.session.search(&self.reader.query) else { return };
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| archive.search(&query, 60)))
                .unwrap_or_else(|_| Err("the search stopped unexpectedly".to_string()));
            let _ = tx.send(Msg::Hits { ticket, result });
            ctx.request_repaint();
        });
    }

    fn close_reader(&mut self) {
        self.session.close();
        self.reader = ReaderUi::default();
        self.drop_startup_reader();
    }

    // ---- the keyboard ----

    /// "/" puts the cursor in the search box of the tab on screen; Alt+Left and Alt+Right go back and forward in the reader. Not while a search box has the cursor: there "/" is typed.
    fn keys(&mut self, ctx: &egui::Context) {
        let focused = ctx.memory(|m| m.focused());
        let typing = [LIBRARY_SEARCH, TITLE_SEARCH].iter().any(|id| focused == Some(egui::Id::new(*id)));
        if typing {
            return;
        }
        let slash = ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Text(t) if t == "/")));
        if slash {
            let target = match self.tab {
                Tab::Library if self.reads.last.is_some() => Some(LIBRARY_SEARCH),
                Tab::Read if self.session.open.is_some() => Some(TITLE_SEARCH),
                _ => None,
            };
            if let Some(id) = target {
                ctx.memory_mut(|m| m.request_focus(egui::Id::new(id)));
            }
        }
        if self.tab == Tab::Read && self.session.open.is_some() {
            let (back, fwd) = ctx.input(|i| (i.modifiers.alt && i.key_pressed(Key::ArrowLeft), i.modifiers.alt && i.key_pressed(Key::ArrowRight)));
            if back || fwd {
                self.go_history(back, ctx);
            }
        }
    }

    // ---- drawing ----

    fn header(&mut self, ctx: &egui::Context, pal: &Palette) {
        egui::TopBottomPanel::top("header").show(ctx, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Offline library").font(theme::bold(21.0)).color(ui.visuals().strong_text_color()));
                ui.add_space(12.0);
                ui.selectable_value(&mut self.tab, Tab::Library, "Library");
                ui.selectable_value(&mut self.tab, Tab::Read, "Read");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add_enabled(!self.reads.loading(), egui::Button::new("Refresh")).clicked() {
                        self.refresh(ctx);
                    }
                    let shown_age = self.reads.last.as_ref().map(|r| now().saturating_sub(r.epoch));
                    let failed = self.reads.error.is_some();
                    let text = stamp(self.reads.loading(), failed, shown_age);
                    ui.add(egui::Label::new(RichText::new(text).small().color(if failed { pal.bad } else { pal.muted })).truncate());
                });
            });
            ui.add(egui::Label::new(RichText::new(self.cfg.root.display().to_string()).small().monospace().color(pal.muted)).truncate());
            ui.add_space(4.0);
        });
    }

    fn banner(&self, ui: &mut egui::Ui, pal: &Palette) {
        if let Some(e) = &self.reads.error {
            egui::Frame::new().fill(pal.bad_bg).stroke(Stroke::new(1.0_f32, pal.bad)).corner_radius(8).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                let tail = if self.reads.last.is_some() { "The picture below is the last good read." } else { "Nothing could be listed." };
                let stop = if e.trim_end().ends_with(['.', '?', '!']) { "" } else { "." };
                ui.label(RichText::new(format!("{}{stop} {tail}", e.trim_end())).color(pal.bad));
            });
            ui.add_space(6.0);
        }
    }

    fn library_tab(&mut self, ctx: &egui::Context, pal: &Palette) {
        let stale = self.reads.stale();
        // the drive's numbers
        if let Some(r) = &self.reads.last {
            let tiles = flags::tiles(&r.view, r.items, r.free, &r.unreadable);
            egui::TopBottomPanel::bottom("drive").show(ctx, |ui| {
                if stale {
                    ui.set_opacity(STALE_OPACITY);
                }
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    for t in &tiles {
                        let (fg, bg) = match t.kind {
                            flags::Kind::Plain => (ui.visuals().text_color(), ui.visuals().faint_bg_color),
                            flags::Kind::Warn => (pal.warn, pal.warn_bg),
                            flags::Kind::Bad => (pal.bad, pal.bad_bg),
                        };
                        egui::Frame::new().fill(bg).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 4)).show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.label(RichText::new(&t.value).font(theme::bold(17.0)).color(fg));
                                let label = if stale { format!("{}{LAST_GOOD}", t.label) } else { t.label.clone() };
                                ui.label(RichText::new(label).small().color(pal.muted));
                            });
                        });
                    }
                });
                ui.add_space(4.0);
            });
        }
        // the details of the chosen row
        let selected = self.selected.clone().and_then(|p| self.reads.last.as_ref().and_then(|r| r.view.rows.iter().find(|row| row.path == p).cloned()));
        if let Some(row) = &selected {
            let mut read = false;
            let width = (ctx.available_rect().width() * 0.36).clamp(260.0, 340.0);
            egui::SidePanel::right("details").resizable(true).default_width(width).min_width(240.0).show(ctx, |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    self.details(ui, row, pal, stale, &mut read);
                });
            });
            if read {
                let full = self.cfg.root.join(row.path.replace('/', "\\"));
                self.open_zim(full, false, ctx);
                self.tab = Tab::Read;
            }
        }
        egui::CentralPanel::default().show(ctx, |ui| {
            self.banner(ui, pal);
            if self.reads.last.is_none() {
                if self.reads.loading() {
                    ui.add_space(30.0);
                    ui.vertical_centered(|ui| {
                        ui.spinner();
                        ui.label("Reading the library\u{2026}");
                    });
                }
                return;
            }
            if stale {
                ui.set_opacity(STALE_OPACITY);
            }
            self.flag_box(ui, pal);
            self.search_box(ui, pal);
            // the shelf doors, the filters and the items scroll together, under a search box that stays put: the list always has the rest of the height
            ui.scope(|ui| {
                solid_scroll(ui);
                egui::ScrollArea::vertical().id_salt("list").auto_shrink([false, false]).show(ui, |ui| {
                    self.doors_and_filters(ui, pal);
                    self.list(ui, pal);
                });
            });
        });
    }

    /// The flags, in a box that takes at most a quarter of the height and scrolls, so the search and the list are always on screen.
    fn flag_box(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        let Some(r) = self.reads.last.as_ref() else { return };
        let list = flags::flags(&r.view, &r.unreadable, &r.partials);
        if list.is_empty() {
            return;
        }
        let cap = (ui.available_height() * 0.25).max(64.0);
        let mut show: Option<Show> = None;
        ui.scope(|ui| {
            solid_scroll(ui);
            egui::ScrollArea::vertical().id_salt("flags").max_height(cap).auto_shrink([false, true]).show(ui, |ui| {
                for f in &list {
                    let (fg, bg) = if f.severity == Severity::Bad { (pal.bad, pal.bad_bg) } else { (pal.warn, pal.warn_bg) };
                    egui::Frame::new().fill(bg).stroke(Stroke::new(1.0_f32, fg)).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(f.tag).font(theme::bold(14.0)).color(fg));
                            ui.label(f.text.as_str());
                            if let Some(s) = f.show
                                && ui.button("Show").clicked()
                            {
                                show = Some(s);
                            }
                        });
                    });
                    ui.add_space(2.0);
                }
            });
        });
        if let Some(s) = show {
            self.narrow.clear();
            match s {
                Show::State(k) => self.narrow.state = k.to_string(),
                Show::Basis(b) => self.narrow.basis = b.to_string(),
            }
        }
        ui.add_space(4.0);
    }

    fn search_box(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        ui.horizontal(|ui| {
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.narrow.query)
                    .id(egui::Id::new(LIBRARY_SEARCH))
                    .hint_text("Search name, path, shelf, source, note, rights, state")
                    .desired_width(ui.available_width() - 64.0),
            );
            if (edit.has_focus() || edit.lost_focus()) && ui.input(|i| i.key_pressed(Key::Escape)) {
                self.narrow.query.clear();
            }
            if edit.gained_focus() {
                edit.scroll_to_me(None);
            }
            if ui.add_enabled(!self.narrow.query.is_empty(), egui::Button::new("Clear")).clicked() {
                self.narrow.query.clear();
            }
        });
        ui.label(
            RichText::new("Searches this list, and every word must match. To search inside a book or Wikipedia, open it and use its own search box. / goes to this box; Esc clears it.")
                .small()
                .color(pal.muted),
        );
    }

    fn doors_and_filters(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        let Some(r) = self.reads.last.as_ref() else { return };
        let facets = view::facets(&r.view);
        // shelves as buttons
        ui.horizontal_wrapped(|ui| {
            let all = self.narrow.shelf.is_empty();
            if ui.add(egui::Button::new(RichText::new(format!("All shelves\n{} items", flags::num(r.view.rows.len() as u64))).strong()).selected(all)).clicked()
            {
                self.narrow.shelf.clear();
            }
            for f in &facets.shelf {
                let title = shelf_title(r, &f.value);
                let bytes: u64 = r.view.shelves.iter().find(|s| s.shelf == f.value).map_or(0, |s| s.bytes);
                let chosen = self.narrow.shelf == f.value;
                let text = format!("{title}\n{} \u{b7} {}", flags::plural(f.count as u64, "item", "items"), human_bytes(bytes));
                if ui.add(egui::Button::new(RichText::new(text).strong()).selected(chosen)).clicked() {
                    self.narrow.shelf = if chosen { String::new() } else { f.value.clone() };
                }
            }
        });
        if !self.narrow.shelf.is_empty()
            && let Some(about) = self.cfg.titles.get(&self.narrow.shelf).map(|t| t.about.clone()).filter(|a| !a.is_empty())
        {
            ui.label(RichText::new(about).color(pal.muted));
        }
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("state")
                .selected_text(if self.narrow.state.is_empty() { "All states".to_string() } else { state_label(&self.narrow.state).to_string() })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.narrow.state, String::new(), "All states");
                    for f in &facets.state {
                        ui.selectable_value(&mut self.narrow.state, f.value.clone(), format!("{} ({})", state_label(&f.value), f.count));
                    }
                });
            egui::ComboBox::from_id_salt("basis")
                .selected_text(if self.narrow.basis.is_empty() { "All rights".to_string() } else { basis_label(&self.narrow.basis).to_string() })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.narrow.basis, String::new(), "All rights");
                    for f in &facets.basis {
                        ui.selectable_value(&mut self.narrow.basis, f.value.clone(), format!("{} ({})", basis_label(&f.value), f.count));
                    }
                });
            egui::ComboBox::from_id_salt("sort").selected_text(self.sort.label()).show_ui(ui, |ui| {
                for s in Sort::ALL {
                    ui.selectable_value(&mut self.sort, s, s.label());
                }
            });
        });
    }

    fn list(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        let Some(r) = self.reads.last.as_ref() else { return };
        let order = browse::shelf_order(&r.view);
        let picked = browse::visible(&r.view, &self.narrow, self.sort, &order);
        let total = r.view.rows.len();
        let text = if total == 0 {
            "No items.".to_string()
        } else if self.narrow.is_empty() {
            flags::plural(total as u64, "item", "items") + "."
        } else {
            format!(
                "{} of {} match{}.",
                flags::num(picked.len() as u64),
                flags::plural(total as u64, "item", "items"),
                if self.narrow.query.trim().is_empty() { String::new() } else { format!(" \u{201c}{}\u{201d}", self.narrow.query.trim()) }
            )
        };
        ui.label(RichText::new(text).small().color(pal.muted));
        if picked.is_empty() {
            let mut clear = false;
            egui::Frame::new().stroke(Stroke::new(1.0_f32, pal.line)).corner_radius(8).inner_margin(egui::Margin::same(12)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if total == 0 {
                    ui.label("The manifest lists no items and the library folder holds no other files. To record files that are in it:");
                    ui.label(
                        RichText::new(format!("library add . --root \"{}\" --source <address> --basis <basis> --apply", self.cfg.root.display())).monospace(),
                    );
                } else {
                    ui.label(no_match_text(&self.narrow, &shelf_title(r, &self.narrow.shelf)));
                    clear = ui.button("Clear search and filters").clicked();
                }
            });
            if clear {
                self.narrow.clear();
            }
            return;
        }
        let rows = &r.view.rows;
        let mut clicked: Option<String> = None;
        // every row is laid out (so Tab walks the whole list and the scroll bar is true), but only the rows on screen are drawn
        for &i in &picked {
            let row = &rows[i];
            let note = open_rights_note(row);
            let row_h = if note.is_some() { 86.0 } else { 68.0 };
            let width = ui.available_width();
            let (rect, response) = ui.allocate_exact_size(Vec2::new(width, row_h), Sense::click());
            let chosen = self.selected.as_deref() == Some(row.path.as_str());
            let label = row_label(row);
            response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, chosen, label.clone()));
            if response.gained_focus() {
                response.scroll_to_me(None);
            }
            if response.clicked() {
                clicked = Some(row.path.clone());
            }
            if !ui.is_rect_visible(rect) {
                continue;
            }
            let bg = if chosen {
                ui.visuals().selection.bg_fill.gamma_multiply(0.5)
            } else if response.hovered() {
                ui.visuals().widgets.hovered.bg_fill
            } else {
                ui.visuals().faint_bg_color
            };
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 8.0, bg);
            let bad_file = failed_checksum(&row.path);
            let stripe = match row.state {
                _ if bad_file => Some(pal.bad),
                State::Missing | State::SizeChanged { .. } | State::Unchecked => Some(pal.bad),
                State::Unlisted => Some(pal.warn),
                State::Held => None,
            };
            if let Some(c) = stripe {
                painter.rect_filled(egui::Rect::from_min_size(rect.min, Vec2::new(5.0, rect.height())), 3.0, c);
            }
            let x = rect.left() + 14.0;
            let size_text = match row.state {
                State::SizeChanged { found } => format!("{} on disk, {} recorded", human_bytes(found), human_bytes(row.bytes)),
                _ => human_bytes(row.bytes),
            };
            let size_w = if matches!(row.state, State::SizeChanged { .. }) { 230.0 } else { 150.0 };
            line(&painter, egui::pos2(x, rect.top() + 7.0), &row.name, theme::bold(15.5), ui.visuals().strong_text_color(), width - size_w - 40.0);
            line(&painter, egui::pos2(rect.right() - size_w - 10.0, rect.top() + 9.0), &size_text, FontId::proportional(13.0), pal.muted, size_w);
            // state, a failed checksum, rights, shelf, kind
            let mut meta: Vec<(&str, Color32)> = Vec::new();
            if row.state != State::Held {
                meta.push((state_label(row.state.key()), if row.state == State::Unlisted { pal.warn } else { pal.bad }));
            }
            if bad_file {
                meta.push(("Failed its checksum", pal.bad));
            }
            let open_rights = matches!(row.basis, None | Some(Basis::Unknown));
            meta.push((view::rights_label(row), if open_rights { pal.warn } else { pal.muted }));
            let mut x2 = x;
            for (text, color) in meta {
                line(&painter, egui::pos2(x2, rect.top() + 31.0), text, FontId::proportional(13.0), color, 260.0);
                x2 += painter.layout_no_wrap(text.to_string(), FontId::proportional(13.0), color).size().x + 16.0;
            }
            let shelf = if row.shelf_title.is_empty() { row.shelf.as_str() } else { row.shelf_title.as_str() };
            let kind = if row.zim {
                let (lang, edition) = file_facts(&row.path);
                format!(
                    "{shelf}  \u{b7}  ZIM{}{}",
                    lang.map_or(String::new(), |l| format!(" \u{b7} {l}")),
                    edition.map_or(String::new(), |e| format!(" \u{b7} {e}"))
                )
            } else {
                shelf.to_string()
            };
            line(&painter, egui::pos2(x2, rect.top() + 31.0), &kind, FontId::proportional(13.0), pal.muted, (rect.right() - x2 - 10.0).max(40.0));
            line(&painter, egui::pos2(x, rect.top() + 51.0), &row.path, FontId::monospace(12.0), pal.muted, width - 28.0);
            if let Some(n) = note {
                line(&painter, egui::pos2(x, rect.top() + 68.0), n, FontId::proportional(13.0), pal.warn, width - 28.0);
            }
            focus_ring(&painter, &response, rect, pal);
        }
        if let Some(p) = clicked {
            self.selected = Some(p);
        }
    }

    fn details(&self, ui: &mut egui::Ui, row: &Row, pal: &Palette, stale: bool, read: &mut bool) {
        if stale {
            ui.add_space(6.0);
            ui.label(RichText::new("From the last good read: the latest read failed.").color(pal.bad));
            ui.set_opacity(STALE_OPACITY);
        }
        ui.add_space(8.0);
        ui.label(RichText::new(&row.name).font(theme::bold(18.0)).color(ui.visuals().strong_text_color()));
        ui.label(RichText::new(row.path.as_str()).monospace().small().color(pal.muted));
        ui.add_space(6.0);
        if failed_checksum(&row.path) {
            ui.label(RichText::new("Failed its checksum: a download set aside by fetch. It is not recorded and its bytes are not trusted.").color(pal.bad));
        }
        let full = self.cfg.root.join(row.path.replace('/', "\\"));
        if row.zim && row.state == State::Held {
            if self.session.opening() == Some(full.as_path()) {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Opening\u{2026}");
                });
            } else if stale {
                ui.add_enabled(false, egui::Button::new("Read in the app"));
                ui.label(RichText::new("Not opened while the latest read has failed.").color(pal.bad));
            } else if ui.add(egui::Button::new(RichText::new("Read in the app").strong().color(pal.accent_ink)).fill(pal.accent)).clicked() {
                *read = true;
            }
        } else if row.zim {
            ui.label(RichText::new("This ZIM is not held at its recorded size, so it cannot be read.").color(pal.bad));
        } else {
            ui.label(RichText::new("The app reads ZIM files; this item is not one.").color(pal.muted));
        }
        if ui.button("Copy path").clicked() {
            ui.ctx().copy_text(row.path.clone());
        }
        ui.add_space(8.0);
        let field = |ui: &mut egui::Ui, k: &str, v: String| {
            if v.is_empty() {
                return;
            }
            ui.label(RichText::new(k).small().color(pal.muted));
            ui.add(egui::Label::new(v).wrap());
            ui.add_space(4.0);
        };
        let shelf = if row.shelf_title.is_empty() { row.shelf.clone() } else { format!("{} ({})", row.shelf_title, row.shelf) };
        field(ui, "Shelf", shelf);
        field(
            ui,
            "Rights",
            if row.basis.is_none() { "None recorded (the file is not in the manifest)".to_string() } else { view::rights_label(row).to_string() },
        );
        field(ui, "Source", row.source.clone());
        field(ui, "Rights checked", row.checked.map_or(String::new(), |d| d.to_string()));
        field(ui, "Added", row.added.map_or(String::new(), |d| d.to_string()));
        field(ui, "Recorded SHA-256", row.sha256.clone().map_or(String::new(), |h| format!("{h}\n(the bytes are not re-read here)")));
        let bytes = match row.state {
            State::SizeChanged { found } => format!("{} bytes on disk; {} recorded", flags::num(found), flags::num(row.bytes)),
            _ => format!("{} bytes", flags::num(row.bytes)),
        };
        field(ui, "Size", bytes);
        field(ui, "Note", row.note.clone());
    }

    // ---- the reader ----

    fn opening_line(&self, ui: &mut egui::Ui) {
        if let Some(p) = self.session.opening() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!("Opening {}\u{2026}", p.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned())));
            });
        }
    }

    fn read_tab(&mut self, ctx: &egui::Context, pal: &Palette) {
        if self.session.open.is_none() {
            egui::CentralPanel::default().show(ctx, |ui| self.picker(ui, ctx, pal));
            return;
        }
        let mut go_back = false;
        let mut go_forward = false;
        let mut go_home = false;
        let mut close = false;
        egui::TopBottomPanel::top("reader-bar").show(ctx, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let open = self.session.open.as_ref();
                let (can_back, can_fwd, has_main) = open.map_or((false, false, false), |o| (o.history.can_back(), o.history.can_forward(), o.main.is_some()));
                go_back = ui.add_enabled(can_back, egui::Button::new("\u{25c0} Back")).on_hover_text("Alt+Left").clicked();
                go_forward = ui.add_enabled(can_fwd, egui::Button::new("Forward \u{25b6}")).on_hover_text("Alt+Right").clicked();
                go_home = ui.add_enabled(has_main, egui::Button::new("Home")).clicked();
                ui.label(RichText::new(open.map_or(String::new(), |o| o.name.clone())).font(theme::bold(15.0)).color(ui.visuals().strong_text_color()));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close = ui.button("Close").clicked();
                    self.opening_line(ui);
                });
            });
            ui.add_space(4.0);
        });
        if go_back {
            self.go_history(true, ctx);
        }
        if go_forward {
            self.go_history(false, ctx);
        }
        if go_home && let Some(main) = self.session.open.as_ref().and_then(|o| o.main.clone()) {
            self.navigate(&main, ctx);
        }
        if close {
            self.close_reader();
            return;
        }
        // title search
        let mut chosen: Option<String> = None;
        let mut cleared = false;
        egui::SidePanel::left("search").resizable(true).default_width(300.0).min_width(220.0).show(ctx, |ui| {
            ui.add_space(6.0);
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.reader.query).id(egui::Id::new(TITLE_SEARCH)).hint_text("Search titles").desired_width(f32::INFINITY),
            );
            if edit.changed() {
                self.reader.edited = Some(Instant::now());
            }
            if (edit.has_focus() || edit.lost_focus()) && ui.input(|i| i.key_pressed(Key::Escape)) && !self.reader.query.is_empty() {
                self.reader.query.clear();
                cleared = true;
            }
            ui.label(
                RichText::new(if self.session.open.as_ref().is_some_and(|o| !o.archive.documents().is_empty()) {
                    "Finds documents by any word in the title or description. / goes to this box; Esc clears it."
                } else {
                    "Finds titles that start with what you type. Searching inside articles is not available. / goes to this box; Esc clears it."
                })
                .small()
                .color(pal.muted),
            );
            ui.add_space(4.0);
            if self.session.searching() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Searching\u{2026}").small().color(pal.muted));
                });
            } else if let Some(e) = &self.session.search_error {
                ui.label(RichText::new(format!("The search failed: {e}")).color(pal.bad));
            } else if !self.session.hits_for.is_empty() && self.session.hits.is_empty() {
                ui.label(format!("Nothing found for \u{201c}{}\u{201d}.", self.session.hits_for));
            }
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                for h in &self.session.hits {
                    if ui.add(egui::Button::new(h.title.as_str()).frame(false).wrap()).clicked() {
                        chosen = Some(h.path.clone());
                    }
                }
            });
        });
        if cleared {
            self.reader.edited = None;
            self.search(ctx);
        }
        if let Some(p) = chosen {
            self.navigate(&p, ctx);
        }
        if let Some(at) = self.reader.edited
            && at.elapsed() >= Duration::from_millis(250)
        {
            self.reader.edited = None;
            if self.reader.query.trim() != self.session.hits_for {
                self.search(ctx);
            }
        } else if self.reader.edited.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        // the article
        let mut link: Option<String> = None;
        egui::CentralPanel::default().show(ctx, |ui| {
            if let Some(e) = &self.session.error {
                egui::Frame::new().fill(pal.bad_bg).stroke(Stroke::new(1.0_f32, pal.bad)).corner_radius(8).inner_margin(egui::Margin::same(10)).show(
                    ui,
                    |ui| {
                        ui.label(RichText::new(e.as_str()).color(pal.bad));
                    },
                );
                ui.add_space(6.0);
            }
            if let Some(n) = &self.reader.note {
                ui.label(RichText::new(n.as_str()).color(pal.warn));
            }
            if self.session.loading() && self.session.page.is_none() {
                ui.vertical_centered(|ui| {
                    ui.add_space(30.0);
                    ui.spinner();
                });
                return;
            }
            let Some(loaded) = self.session.page.as_ref() else {
                ui.vertical_centered(|ui| {
                    ui.add_space(40.0);
                    ui.label(RichText::new("Search a title on the left, or press Home.").color(pal.muted));
                });
                return;
            };
            if self.session.loading() {
                ui.label(RichText::new("Loading\u{2026}").small().color(pal.muted));
            }
            let (title, path) = (loaded.title.clone(), loaded.path.clone());
            egui::ScrollArea::vertical().id_salt(("article", self.session.page_serial)).auto_shrink([false, false]).show(ui, |ui| {
                ui.set_max_width(ui.available_width().min(900.0));
                match &loaded.content {
                    Content::Page(page) => {
                        link = draw_page(ui, page, &title, pal);
                    }
                    Content::Text(text) => {
                        ui.label(RichText::new(title.as_str()).heading());
                        ui.add(egui::Label::new(RichText::new(text.as_str()).monospace()).wrap());
                    }
                    Content::Other { mime, bytes } => {
                        ui.label(RichText::new(title.as_str()).heading());
                        ui.label(format!("This entry is {mime} ({}). The reader shows text and pages, not this kind of file.", human_bytes(*bytes as u64)));
                    }
                }
            });
            if let Some(href) = link {
                match reader::follow(&path, &href) {
                    Go::Entry(p) => {
                        self.reader.pending = Some(p);
                    }
                    Go::External(url) => self.reader.note = Some(format!("{url} is a web address. This app is offline and does not open it.")),
                    Go::Nowhere => {}
                }
            }
        });
        if let Some(p) = self.reader.pending.take() {
            self.navigate(&p, ctx);
        }
    }

    fn picker(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, pal: &Palette) {
        ui.add_space(8.0);
        ui.label(RichText::new("Read").font(theme::bold(21.0)).color(ui.visuals().strong_text_color()));
        self.banner(ui, pal);
        if let Some(e) = &self.session.error {
            ui.label(RichText::new(e.as_str()).color(pal.bad));
        }
        self.opening_line(ui);
        let stale = self.reads.stale();
        let Some(r) = &self.reads.last else {
            if self.reads.loading() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Reading the library\u{2026}");
                });
            }
            return;
        };
        let mut zims: Vec<&Row> = r.view.rows.iter().filter(|row| row.zim && row.state == State::Held).collect();
        zims.sort_by_key(|row| std::cmp::Reverse(row.bytes));
        if zims.is_empty() {
            ui.label("No ZIM file is held at its recorded size, so there is nothing to read.");
            return;
        }
        if stale {
            ui.label(RichText::new("These are the ZIMs of the last good read. None is opened while the latest read has failed.").color(pal.bad));
            ui.set_opacity(STALE_OPACITY);
        } else {
            ui.label(RichText::new("Pick a ZIM to read. It opens in this window: no other program is needed and nothing is written.").color(pal.muted));
        }
        ui.add_space(6.0);
        let mut open: Option<PathBuf> = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for row in zims {
                let (lang, edition) = file_facts(&row.path);
                let sub = [lang.map(str::to_string), edition, Some(human_bytes(row.bytes))].into_iter().flatten().collect::<Vec<_>>().join("  \u{b7}  ");
                let width = ui.available_width().min(680.0);
                let sense = if stale { Sense::hover() } else { Sense::click() };
                let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 56.0), sense);
                let label = format!("{}, {sub}", row.name);
                response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, !stale, label.clone()));
                if response.gained_focus() {
                    response.scroll_to_me(None);
                }
                let bg = if response.hovered() && !stale { ui.visuals().widgets.hovered.bg_fill } else { ui.visuals().faint_bg_color };
                let painter = ui.painter_at(rect);
                painter.rect_filled(rect, 8.0, bg);
                line(&painter, egui::pos2(rect.left() + 14.0, rect.top() + 8.0), &row.name, theme::bold(16.0), ui.visuals().strong_text_color(), width - 28.0);
                line(&painter, egui::pos2(rect.left() + 14.0, rect.top() + 33.0), &sub, FontId::proportional(13.0), pal.muted, width - 28.0);
                focus_ring(&painter, &response, rect, pal);
                ui.add_space(4.0);
                if !stale && response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    open = Some(self.cfg.root.join(row.path.replace('/', "\\")));
                }
            }
        });
        if let Some(p) = open {
            self.open_zim(p, false, ctx);
        }
    }

    fn screenshot(&mut self, ctx: &egui::Context) {
        let Some(path) = self.startup.screenshot.clone() else { return };
        self.frames += 1;
        let ready = !self.reads.loading()
            && self.session.opening().is_none()
            && !self.session.loading()
            && !self.session.searching()
            && self.reader.edited.is_none()
            && self.startup.open_zim.is_none()
            && self.startup.page.is_none()
            && self.startup.search.is_none();
        if !ready {
            self.settled_at = None;
            return;
        }
        let since = *self.settled_at.get_or_insert(self.frames);
        if self.frames - since >= 8 && !self.shot_asked {
            self.shot_asked = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
        }
        let image = ctx.input(|i| i.events.iter().find_map(|e| if let egui::Event::Screenshot { image, .. } = e { Some(image.clone()) } else { None }));
        if let Some(image) = image {
            let [w, h] = image.size;
            let mut bytes = Vec::with_capacity(w * h * 4);
            for p in &image.pixels {
                bytes.extend_from_slice(&[p.r(), p.g(), p.b(), p.a()]);
            }
            let saved = image::save_buffer(&path, &bytes, w as u32, h as u32, image::ColorType::Rgba8);
            if let Err(e) = saved {
                eprintln!("could not save the screenshot {}: {e}", path.display());
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else {
            ctx.request_repaint();
        }
    }
}

/// A shelf's reader-facing title (its id when the titles file does not name it).
fn shelf_title(r: &Reading, shelf: &str) -> String {
    r.view.rows.iter().find(|row| row.shelf == shelf).map(|row| row.shelf_title.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| shelf.to_string())
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn draw_page(ui: &mut egui::Ui, page: &Page, title: &str, pal: &Palette) -> Option<String> {
    // a page that has no heading of its own gets its title on top
    if !page.blocks.iter().any(|b| matches!(b, crate::html::Block::Heading(1, _))) {
        ui.label(RichText::new(title).font(theme::bold(28.0)).color(ui.visuals().strong_text_color()));
        ui.separator();
    }
    page_view::show(ui, page, pal, 15.5)
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let pal = theme::palette(ctx.style().visuals.dark_mode);
        self.poll(ctx);
        if self.startup.select.is_some() && self.reads.last.is_some() {
            self.selected = self.startup.select.take();
        }
        self.header(ctx, &pal);
        match self.tab {
            Tab::Library => self.library_tab(ctx, &pal),
            Tab::Read => self.read_tab(ctx, &pal),
        }
        self.keys(ctx);
        self.screenshot(ctx);
        // keep the numbers fresh without a click: a quiet re-read every half minute
        if !self.reads.loading() && self.startup.screenshot.is_none() && self.reads.ended.elapsed() >= Duration::from_secs(30) {
            self.refresh(ctx);
        }
        let wake = self.reads.time_left(Instant::now()).map_or(Duration::from_secs(5), |left| left.min(Duration::from_secs(5)) + Duration::from_millis(50));
        ctx.request_repaint_after(wake);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_language_and_an_edition_are_read_from_a_zim_file_name_only_when_they_are_really_there() {
        assert_eq!(file_facts("zim/wikipedia_en_all_nopic_2026-06.zim"), (Some("English"), Some("2026-06".to_string())));
        assert_eq!(file_facts("zim/gutenberg_es_all_2026-02.zim"), (Some("Spanish"), Some("2026-02".to_string())));
        assert_eq!(file_facts("zim/wikipedia_en-simple_all_nopic_2026-09.zim"), (Some("English"), Some("2026-09".to_string())));
        assert_eq!(file_facts("zim/terraria.wiki.gg_en_all_2026-07a.zim"), (Some("English"), Some("2026-07".to_string())));
        // words that look like codes are not languages
        assert_eq!(file_facts("zim/the_big_book_2026-01.zim"), (None, Some("2026-01".to_string())));
        assert_eq!(file_facts("zim/wikipedia_all_maxi_2026-06.zim").0, None);
        assert_eq!(file_facts("books/state-and-revolution.epub"), (None, None));
        assert_eq!(file_facts(""), (None, None));
    }

    #[test]
    fn odd_file_names_do_not_panic() {
        for name in [
            "\u{65e5}\u{672c}\u{8a9e}_\u{65e5}\u{672c}.zim",
            "a_b\u{e9}-12_.zim",
            "____",
            "2026-",
            "-----",
            "x_20\u{e9}6-06.zim",
            "\u{1F600}\u{1F600}\u{1F600}-01.zim",
            "a_\u{e9}\u{e9}\u{e9}-\u{e9}\u{e9}\u{e9}_b",
        ] {
            let _ = file_facts(name);
        }
    }

    #[test]
    fn age_steps_from_seconds_to_hours() {
        assert_eq!(age(0), "just now");
        assert_eq!(age(4), "just now");
        assert_eq!(age(30), "30 s ago");
        assert_eq!(age(120), "2 min ago");
        assert_eq!(age(7200), "2 h ago");
    }

    // ---- the library reads ----

    #[test]
    fn a_read_that_runs_out_of_time_ends_in_an_error_and_its_late_answer_is_dropped() {
        let t0 = Instant::now();
        let mut reads: Reads<&str> = Reads::new(t0);
        let first = reads.start(t0).unwrap();
        assert!(reads.answer(first, Ok("good"), t0));
        let slow = reads.start(t0).unwrap();
        assert_eq!(reads.start(t0), None, "one read at a time");
        assert!(!reads.expire(t0 + READ_LIMIT - Duration::from_millis(1)), "not yet out of time");
        assert!(reads.loading());
        assert!(reads.expire(t0 + READ_LIMIT));
        assert!(!reads.loading(), "Refresh is offered again");
        assert!(reads.stale(), "the picture is the last good one, marked as such");
        assert!(reads.error.as_deref().unwrap().contains("20 seconds"));
        // the hung read answers at last: dropped, the error stays
        assert!(!reads.answer(slow, Ok("late"), t0 + READ_LIMIT * 2));
        assert_eq!((reads.last, reads.error.is_some()), (Some("good"), true));
        // a new read starts with a new serial and is taken
        let next = reads.start(t0 + READ_LIMIT * 2).unwrap();
        assert_ne!(next, slow);
        assert!(!reads.answer(slow, Ok("late"), t0 + READ_LIMIT * 2), "the old serial still does not count");
        assert!(reads.answer(next, Ok("fresh"), t0 + READ_LIMIT * 2));
        assert_eq!((reads.last, reads.error.as_deref(), reads.stale()), (Some("fresh"), None, false));
    }

    #[test]
    fn a_failed_read_after_a_good_one_keeps_the_picture_but_marks_it_stale() {
        let t0 = Instant::now();
        let mut reads: Reads<&str> = Reads::new(t0);
        let s = reads.start(t0).unwrap();
        assert!(reads.answer(s, Ok("good"), t0));
        assert!(!reads.stale());
        let s = reads.start(t0).unwrap();
        assert!(reads.answer(s, Err("locked".into()), t0));
        assert!(reads.stale());
        assert_eq!(reads.last, Some("good"));
        // a first read that fails is not stale: there is no picture at all
        let mut first: Reads<&str> = Reads::new(t0);
        let s = first.start(t0).unwrap();
        assert!(first.answer(s, Err("no manifest".into()), t0));
        assert!(!first.stale() && first.last.is_none() && first.error.is_some());
        assert_eq!(first.time_left(t0), None);
    }

    #[test]
    fn the_stamp_says_a_read_failed_and_keeps_the_age_visible_while_reading() {
        assert_eq!(stamp(false, true, None), "The read failed.");
        assert_eq!(stamp(true, true, None), "The read failed. Reading again\u{2026}");
        assert_eq!(stamp(true, false, None), "Reading the library\u{2026}");
        assert!(stamp(true, false, Some(180)).contains("3 min ago"), "the age of the picture on screen stays visible while reading");
        assert!(stamp(true, true, Some(180)).contains("failed") && stamp(true, true, Some(180)).contains("3 min ago"));
        assert!(stamp(false, false, Some(0)).starts_with("Read just now."));
        for loading in [false, true] {
            for failed in [false, true] {
                for shown in [None, Some(10)] {
                    let s = stamp(loading, failed, shown);
                    assert!(!s.contains("yet"), "{s}");
                    assert_eq!(s.contains("failed"), failed, "{s}");
                }
            }
        }
    }

    // ---- rows ----

    fn row(path: &str, basis: Option<Basis>, note: &str, state: State) -> Row {
        Row {
            path: path.into(),
            name: path.rsplit('/').next().unwrap_or(path).into(),
            shelf: "zim".into(),
            shelf_title: String::new(),
            rank: None,
            bytes: 10,
            basis,
            source: String::new(),
            note: note.into(),
            state,
            zim: path.ends_with(".zim"),
            checked: None,
            added: None,
            sha256: None,
        }
    }

    #[test]
    fn a_file_set_aside_by_fetch_is_marked_as_failing_its_checksum() {
        assert!(failed_checksum("zim/other.zim.library-bad"));
        assert!(failed_checksum("zim/OTHER.ZIM.LIBRARY-BAD"));
        assert!(!failed_checksum("zim/other.zim"));
        assert!(!failed_checksum("zim/new.zim.library-part"));
        assert!(!failed_checksum("zim/library-bad.txt"));
        let bad = row("zim/other.zim.library-bad", None, "", State::Unlisted);
        assert!(row_label(&bad).contains("Failed its checksum"));
    }

    #[test]
    fn only_an_open_rights_question_keeps_its_note_on_the_row() {
        assert_eq!(open_rights_note(&row("a.zim", Some(Basis::Unknown), " terms not found ", State::Held)), Some("terms not found"));
        assert_eq!(open_rights_note(&row("a.zim", Some(Basis::Unknown), "  ", State::Held)), None);
        assert_eq!(open_rights_note(&row("a.zim", Some(Basis::Cc0), "edition 2026", State::Held)), None);
        assert_eq!(open_rights_note(&row("a.zim", None, "x", State::Unlisted)), None);
    }

    #[test]
    fn an_empty_result_names_the_words_and_every_filter_that_is_set() {
        let n = Narrow { query: "  whale ".into(), shelf: "novels".into(), state: "missing".into(), basis: "unknown".into() };
        let text = no_match_text(&n, "Novels shelf");
        assert!(text.starts_with("No item matches \u{201c}whale\u{201d} with shelf Novels shelf with state Missing with rights "), "{text}");
        assert!(text.contains(basis_label("unknown")), "{text}");
        assert_eq!(narrowing_parts(&Narrow { state: "unchecked".into(), ..Narrow::default() }, ""), vec!["state Could not be checked"]);
        assert_eq!(narrowing_parts(&Narrow { shelf: "zim".into(), ..Narrow::default() }, ""), vec!["shelf zim"], "a shelf with no title shows its id");
        assert!(narrowing_parts(&Narrow { query: "  ".into(), ..Narrow::default() }, "").is_empty());
    }

    #[test]
    fn open_zim_names_a_held_zim_inside_the_library_and_nothing_else() {
        let rows = vec![
            row("zim/wiki_en_2026-06.zim", Some(Basis::CcBySa), "", State::Held),
            row("zim/gone.zim", Some(Basis::CcBySa), "", State::Missing),
            row("books/a.epub", Some(Basis::Cc0), "", State::Held),
            row("zim/new.zim.library-part", None, "", State::Unlisted),
        ];
        let ok = |given: &str| startup_zim(given, Some(&rows));
        assert_eq!(ok("zim/wiki_en_2026-06.zim").as_deref(), Ok("zim/wiki_en_2026-06.zim"));
        assert_eq!(ok("zim\\wiki_en_2026-06.zim").as_deref(), Ok("zim/wiki_en_2026-06.zim"), "a Windows separator is read as /");
        assert_eq!(ok("./ZIM/Wiki_en_2026-06.zim").as_deref(), Ok("zim/wiki_en_2026-06.zim"), "spelled as the manifest spells it");
        for outside in
            ["C:\\Users\\x\\w.zim", "/zim/wiki_en_2026-06.zim", "\\\\server\\share\\w.zim", "..\\outside\\w.zim", "zim/../../w.zim", "D:zim/w.zim", "", "  "]
        {
            let e = ok(outside).unwrap_err();
            assert!(e.contains("inside the library folder"), "{outside:?}: {e}");
        }
        assert!(ok("zim/gone.zim").unwrap_err().contains("not held"));
        assert!(ok("books/a.epub").unwrap_err().contains("not a ZIM"));
        assert!(ok("zim/new.zim.library-part").unwrap_err().contains("not a ZIM"));
        assert!(ok("zim/other.zim").unwrap_err().contains("not an item"));
        assert!(startup_zim("zim/wiki_en_2026-06.zim", None).unwrap_err().contains("could not be read"));
    }
}
