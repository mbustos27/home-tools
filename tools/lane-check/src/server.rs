//! The local window: a page and a small JSON API on 127.0.0.1 only, plus a
//! quiet watcher that notices either game starting: the League client by
//! its lockfile, Deadlock by its name in the list of processes.
//!
//! No lock is held while the League client or CommunityDragon is asked for
//! anything, except the two that exist for exactly that: `Shared::auto`
//! (one rune write at a time) and `Shared::scout` (one scouting step at a
//! time, others get the last answer). `Shared::app` is only ever held for
//! a moment, so the page stays quick while a slow request is under way.
//!
//! Icons not yet on disk and everything for the Deadlock side may wait for
//! the network. Those answers are made on a short-lived thread of their
//! own, never on a request worker, so `/api/state` always has a worker.
//! The player's own record in champion select is read the same way, once
//! per champion select, and the page update never waits for it.
//!
//! Threads at rest: this one, two more request workers and the watcher,
//! plus the five the HTTP server keeps (one accepting, four waiting), one
//! more per connection a browser holds open, and the one that sleeps behind
//! the notification area icon (`tray`). Every other thread here ends with
//! its piece of work.

use crate::images::{self, Icon, Miss, Target};
use crate::lcu::{find_lock, HttpLcu, Lcu, Lock};
use crate::scout::{self, Mine, Scout};
use crate::state::{apply_page, auto_apply, build_state, Auto};
use crate::statics::{self, Statics};
use crate::games::{self, Deadlock};
use crate::Config;
use serde_json::{json, Value};
use std::borrow::Cow;
use std::collections::HashMap;
use std::io::Read;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant, SystemTime};
use tiny_http::{Header, Method, Request, Response, Server};

const PAGE: &str = include_str!("page.html");
const RETRY_AFTER_FAILURE: Duration = Duration::from_secs(60);
/// Rune data in memory is loaded again once it is this old, so a program
/// that runs for weeks still follows new patches.
const REFRESH_AFTER: Duration = Duration::from_secs(24 * 60 * 60);
const WATCH_EVERY: Duration = Duration::from_secs(3);
const MAX_BODY: u64 = 4096;
const SCOUT_BUDGET: usize = 2;
/// Threads that answer requests, the calling thread included. One slow
/// request (a lookup, a scouting step) leaves two for the page.
const WORKERS: usize = 3;
/// Answers that may wait for the network, at once. More than this get
/// "busy" at once; the page asks again on its next draw.
const MAX_SLOW: usize = 8;
/// An icon the host answered for without a picture is not asked for again
/// for this long; one that got no answer at all, for the shorter time.
/// The player's own games and mastery are read once per champion select.
/// A copy this old is from an earlier one (the page was not open in
/// between to see it end) and is read again.
const MINE_KEEP: Duration = Duration::from_secs(5 * 60);
/// After a read that failed, the next try waits this long.
const MINE_RETRY: Duration = Duration::from_secs(20);
/// How long after the last piece of heavier work (data loaded, an icon
/// fetched, a lookup) unused memory is handed back to Windows.
const SETTLE_AFTER: Duration = Duration::from_secs(20);
const ICON_RETRY_AFTER_REFUSAL: Duration = Duration::from_secs(60 * 60);
const ICON_RETRY_AFTER_NO_ANSWER: Duration = Duration::from_secs(60);
const MAX_ICON_FAILURES: usize = 512;
const MAX_DEADLOCK_PATH: usize = 200;
const MAX_DEADLOCK_QUERY: usize = 1024;
/// A match number in `/api/match?id=` has at most this many digits.
const MAX_MATCH_DIGITS: usize = 12;
/// A read of the client that fails does not undo "connected" while the
/// same client answered this recently: one slow or dropped answer (the
/// client is busy while a game loads or ends) would otherwise show as
/// "Client starting" until the next good one. Two answers that time out
/// take 12 seconds.
const CONNECTED_GRACE: Duration = Duration::from_secs(15);
/// How long after "stopped" was answered the program ends.
const QUIT_AFTER: Duration = Duration::from_millis(300);
const NO_STORE: &str = "no-store";
/// An icon never changes under its id, so the browser may keep it a week.
const KEEP_A_WEEK: &str = "public, max-age=604800";
const CLIENT_CLOSED: &str = "The League client is not running.";
const STILL_LOADING: &str = "Rune data is still loading.";
const NAMES_LOADING: &str = "Champion names are still loading. Try again in a moment.";
const NOT_THIS_WINDOW: &str = "Not this window.";

/// Only answer requests addressed to this window, so another site cannot
/// reach it through a name that points at 127.0.0.1.
pub fn host_ok(host: Option<&str>, port: u16) -> bool {
    matches!(host, Some(h) if h == format!("127.0.0.1:{port}") || h == format!("localhost:{port}"))
}

/// Writes need the page's own marker header (a cross-site form cannot set
/// it) and, when the browser names an origin, it must be this window.
pub fn write_ok(marker: Option<&str>, origin: Option<&str>, port: u16) -> bool {
    let origin_ok = match origin {
        None => true,
        Some(o) => o == format!("http://127.0.0.1:{port}") || o == format!("http://localhost:{port}"),
    };
    marker == Some("1") && origin_ok
}

/// Browsers say where a request comes from. Another site can fire a request
/// here without reading the answer, and even that would make this window
/// ask the League client things, so it is refused. No header at all is a
/// tool such as curl, which is not a website.
pub fn fetch_site_ok(fetch_site: Option<&str>) -> bool {
    matches!(fetch_site, None | Some("same-origin") | Some("none"))
}

static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
static PAGE_SEEN_MS: AtomicU64 = AtomicU64::new(0);
/// When heavier work last happened, or 0 when memory was handed back since.
static BUSY_MS: AtomicU64 = AtomicU64::new(0);

/// Heavier work just happened: it leaves pages behind that are not needed
/// again soon (network and encryption code, buffers, freed data).
fn note_busy() {
    BUSY_MS.store(now_ms(), Ordering::Relaxed);
}

/// `busy` is 0 when nothing happened since memory was last handed back.
pub fn settle_due(busy: u64, now: u64) -> bool {
    busy != 0 && now.saturating_sub(busy) >= SETTLE_AFTER.as_millis() as u64
}

/// Once things have been quiet for a while, hands unused memory back, one
/// time. The page's own updates do not count as work, so this also happens
/// while the window is open.
fn settle() {
    let busy = BUSY_MS.load(Ordering::Relaxed);
    if settle_due(busy, now_ms()) && BUSY_MS.compare_exchange(busy, 0, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
        release_unused_memory();
    }
}

/// Asks Windows to take back the pages this process is not using right
/// now. Nothing is lost: a page that is needed again comes back the moment
/// it is touched. What stays is what the watcher and the page updates
/// really use.
fn release_unused_memory() {
    #[cfg(windows)]
    {
        extern "system" {
            fn GetCurrentProcess() -> isize;
            fn SetProcessWorkingSetSize(process: isize, minimum: usize, maximum: usize) -> i32;
        }
        // SAFETY: both functions take plain values; the handle is this
        // process's own pseudo handle, and both sizes at their maximum is
        // the documented way to ask for the working set to be emptied.
        unsafe {
            SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
        }
    }
}

fn now_ms() -> u64 {
    START.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

/// The page just asked for state, so a window is open and visible.
fn page_seen() {
    PAGE_SEEN_MS.store(now_ms(), Ordering::Relaxed);
}

fn page_seen_within(window: Duration) -> bool {
    seen_within(PAGE_SEEN_MS.load(Ordering::Relaxed), now_ms(), window)
}

/// `seen` is 0 when the page has never asked.
pub fn seen_within(seen: u64, now: u64, window: Duration) -> bool {
    seen != 0 && now.saturating_sub(seen) <= window.as_millis() as u64
}

/// What a request is, decided from its first lines alone.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Route {
    Page,
    State,
    Scout,
    Lookup,
    Apply,
    /// `/api/match?id=N`: one finished League game, by its number.
    Match(u64),
    /// `/img/{game}/{kind}/{id}`: an icon, from disk or fetched once.
    Image,
    /// `/api/dl/...`: the Deadlock side.
    Deadlock,
    /// Stops lane-check. Asked for by the page's own button only.
    Quit,
    /// 400: a known path asked for in a way that makes no sense.
    BadRequest,
    /// 403: not addressed to this window, or not sent by its page.
    Refused,
    /// 404.
    NotFound,
}

pub struct Head<'a> {
    pub method: &'a Method,
    pub path: &'a str,
    /// What follows the `?`, or nothing.
    pub query: &'a str,
    pub host: Option<&'a str>,
    pub origin: Option<&'a str>,
    pub marker: Option<&'a str>,
    pub fetch_site: Option<&'a str>,
    pub port: u16,
}

pub fn route(head: &Head) -> Route {
    if !host_ok(head.host, head.port) || !fetch_site_ok(head.fetch_site) {
        return Route::Refused;
    }
    // Anything that is not a plain read needs the page's marker.
    if *head.method != Method::Get && !write_ok(head.marker, head.origin, head.port) {
        return Route::Refused;
    }
    match (head.method, head.path) {
        (Method::Get, "/") => Route::Page,
        (Method::Get, "/api/state") => Route::State,
        (Method::Get, "/api/scout") => Route::Scout,
        (Method::Post, "/api/lookup") => Route::Lookup,
        (Method::Post, "/api/runes/apply") => Route::Apply,
        (Method::Post, "/api/quit") => Route::Quit,
        (Method::Get, "/api/match") => match_id(head.query).map_or(Route::BadRequest, Route::Match),
        // Checked against fixed lists here, before any file or network.
        (Method::Get, path) if images::parse(path).is_some() => Route::Image,
        (Method::Get, path) if deadlock_path_ok(path) => Route::Deadlock,
        _ => Route::NotFound,
    }
}

/// The match number in `id=N`: one to twelve digits and nothing else.
fn match_id(query: &str) -> Option<u64> {
    let digits = query.strip_prefix("id=")?;
    if digits.is_empty() || digits.len() > MAX_MATCH_DIGITS || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// `/api/dl/` and then plain words and slashes. Which of those exist is
/// for the Deadlock side to say; nothing odd gets that far.
fn deadlock_path_ok(path: &str) -> bool {
    path.strip_prefix("/api/dl/").is_some_and(|rest| {
        !rest.is_empty() && path.len() <= MAX_DEADLOCK_PATH && !rest.contains("//") && rest.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'/'))
    })
}

/// The window opens by itself only at the moment a game appears (the
/// League client, or Deadlock), and only when neither `--no-open` nor
/// `open_with_game = false` says no.
pub fn should_open(was_open: bool, is_open: bool, open_allowed: bool, open_with_game: Option<bool>) -> bool {
    !was_open && is_open && open_allowed && open_with_game != Some(false)
}

#[derive(Debug, PartialEq)]
enum Reuse {
    Keep,
    Replace,
    Drop,
}

/// What to do with the cached client connection, given the lockfile now.
/// Each side is (port, token); the token is only compared, never shown.
fn reuse(cached: Option<(u16, &str)>, found: Option<(u16, &str)>) -> Reuse {
    match (cached, found) {
        (_, None) => Reuse::Drop,
        (Some(a), Some(b)) if a == b => Reuse::Keep,
        _ => Reuse::Replace,
    }
}

/// One connection to the client, kept while its lockfile stays the same.
/// No `Debug` on purpose: it holds the token.
struct Conn {
    port: u16,
    token: String,
    lcu: Arc<HttpLcu>,
}

/// Returns whether the connection changed (a different client, or none).
fn refresh(conn: &mut Option<Conn>, lock: Option<Lock>) -> bool {
    let cached = conn.as_ref().map(|c| (c.port, c.token.as_str()));
    let found = lock.as_ref().map(|l| (l.port, l.token.as_str()));
    match reuse(cached, found) {
        Reuse::Keep => false,
        Reuse::Drop => conn.take().is_some(),
        Reuse::Replace => {
            *conn = lock.map(|l| Conn { lcu: Arc::new(HttpLcu::new(&l)), port: l.port, token: l.token });
            true
        }
    }
}

/// Whether to start loading rune data now. `loaded_age` is None when there
/// is no copy in memory; `since_failure` is None when the last load worked.
fn load_due(loading: bool, loaded_age: Option<Duration>, since_failure: Option<Duration>) -> bool {
    if loading || since_failure.is_some_and(|d| d < RETRY_AFTER_FAILURE) {
        return false;
    }
    loaded_age.is_none_or(|age| age >= REFRESH_AFTER)
}

enum Loaded {
    Ready(Arc<Statics>),
    Loading,
    Failed(String),
}

/// Rune data in memory. It is loaded on a thread of its own while the
/// client is open, and let go when the client closes.
#[derive(Default)]
struct StaticsCache {
    loaded: Option<(Arc<Statics>, SystemTime)>,
    failed: Option<(Instant, String)>,
    loading: bool,
}

impl StaticsCache {
    fn due(&self, now: SystemTime) -> bool {
        // A clock that went backwards counts as old: loading again is cheap.
        let age = self.loaded.as_ref().map(|(_, at)| now.duration_since(*at).unwrap_or(Duration::MAX));
        load_due(self.loading, age, self.failed.as_ref().map(|(at, _)| at.elapsed()))
    }

    /// Never waits. An older copy keeps being used while a newer one loads,
    /// and when loading the newer one fails.
    fn now(&self) -> Loaded {
        match (&self.loaded, &self.failed) {
            (Some((statics, _)), _) => Loaded::Ready(statics.clone()),
            (None, Some((_, why))) => Loaded::Failed(why.clone()),
            (None, None) => Loaded::Loading,
        }
    }

    fn finish(&mut self, result: Result<Statics, String>, client_open: bool, now: SystemTime) {
        self.loading = false;
        match result {
            Ok(statics) if client_open => {
                self.loaded = Some((Arc::new(statics), now));
                self.failed = None;
            }
            // The client closed meanwhile: nothing is kept in memory.
            Ok(_) => {}
            Err(e) => self.failed = Some((Instant::now(), e)),
        }
    }

    fn forget(&mut self) {
        self.loaded = None;
        self.failed = None;
    }
}

/// The player's own last games and mastery, for "your record on this
/// champion" in champion select. Read on a thread of its own, once per
/// champion select, and then asked about any champion from memory, so
/// hovering through champions and the page's updates add no requests.
#[derive(Default)]
struct MineCache {
    /// Goes up whenever the cache is emptied, so a read that started
    /// before cannot fill it afterwards.
    epoch: u64,
    loading: bool,
    loaded: Option<(Arc<Mine>, Instant)>,
    failed: Option<Instant>,
}

impl MineCache {
    /// Champion select ended, or the client changed.
    fn forget(&mut self) {
        if self.loading || self.loaded.is_some() || self.failed.is_some() {
            *self = MineCache { epoch: self.epoch + 1, ..MineCache::default() };
        }
    }

    /// The copy to use now, if there is one, and whether the caller is to
    /// start a read (it is then marked as under way). Never waits.
    fn ask(&mut self, now: Instant) -> (Option<Arc<Mine>>, bool) {
        if self.loaded.as_ref().is_some_and(|(_, at)| now.saturating_duration_since(*at) >= MINE_KEEP) {
            self.forget();
        }
        let have = self.loaded.as_ref().map(|(mine, _)| mine.clone());
        let failed_recently = self.failed.is_some_and(|at| now.saturating_duration_since(at) < MINE_RETRY);
        let start = have.is_none() && !self.loading && !failed_recently;
        self.loading |= start;
        (have, start)
    }

    /// The read that started at `epoch` ended. A result for a cache that
    /// was emptied meanwhile is thrown away.
    fn finish(&mut self, epoch: u64, result: Option<Mine>, now: Instant) {
        if epoch != self.epoch {
            return;
        }
        self.loading = false;
        match result {
            Some(mine) => {
                self.loaded = Some((Arc::new(mine), now));
                self.failed = None;
            }
            None => self.failed = Some(now),
        }
    }
}

/// What the window and the watcher share and change. Held for a moment
/// only, never while waiting for the client or the network.
struct App {
    statics: StaticsCache,
    conn: Option<Conn>,
    /// Goes up whenever the client closes or a different one appears, so
    /// work that started with the old one can tell and throw its result away.
    generation: u64,
    client_was_open: bool,
    /// Deadlock as the watcher last saw it. The page's updates read this
    /// copy; they never look for the game themselves.
    deadlock: Deadlock,
    /// Copy of `Auto::last_message`, so the page never waits for a rune write.
    auto_last: Option<String>,
    /// The last scouting answer, for a request that arrives while another
    /// one is still asking the client.
    scout_last: Option<Value>,
    /// Icons that could not be fetched, by cache file name, and until
    /// when they are not asked for again. Small, and bounded.
    icon_failures: HashMap<String, Instant>,
    /// The player's own record, for the champion select under way.
    mine: MineCache,
    /// The last state this client answered for, and when. See [`CONNECTED_GRACE`].
    state_last: Option<(Instant, Value)>,
    /// Who is signed in to this client, once it was read.
    puuid: Option<String>,
}

impl App {
    /// Follows the lockfile. With the client closed nothing stays in memory.
    fn sync(&mut self, lock: Option<Lock>) -> Option<Arc<HttpLcu>> {
        if refresh(&mut self.conn, lock) {
            self.generation += 1;
            self.scout_last = None;
            self.mine.forget();
            self.state_last = None;
            self.puuid = None;
        }
        if self.conn.is_none() {
            self.statics.forget();
        }
        self.conn.as_ref().map(|c| c.lcu.clone())
    }

    /// Keeps what the watcher just saw of both games, and says whether one
    /// of them appeared since its last look and the window may open for it.
    fn note_games(&mut self, client_open: bool, deadlock: Deadlock, open_allowed: bool, open_with_game: Option<bool>) -> bool {
        let league = should_open(self.client_was_open, client_open, open_allowed, open_with_game);
        let other = should_open(self.deadlock.running, deadlock.running, open_allowed, open_with_game);
        self.client_was_open = client_open;
        self.deadlock = deadlock;
        league || other
    }
}

type Fetch = Box<dyn Fn(&str) -> Result<String, String> + Send + Sync>;
type FetchImage = Box<dyn Fn(&str) -> images::Answer + Send + Sync>;
type Probe = Box<dyn Fn() -> Deadlock + Send + Sync>;
type OwnerGone = Box<dyn Fn() -> bool + Send + Sync>;

struct Settings {
    /// Whether the League client's lockfile was left behind by a client
    /// that no longer runs. Asked by the watcher only, and only while
    /// there is a lockfile. Tests put a fake here.
    owner_gone: OwnerGone,
    league_dir: Option<String>,
    auto_apply: bool,
    open_allowed: bool,
    open_with_game: Option<bool>,
    port: u16,
    cache_dir: PathBuf,
    /// Looks for Deadlock: once at start and once per look of the watcher,
    /// never for a request. Tests put a fake here.
    probe: Probe,
    /// Gets one rune data file. Tests put a fake here.
    fetch: Fetch,
    /// Gets one icon: status and body. Tests put a fake here.
    fetch_image: FetchImage,
}

struct Shared {
    settings: Settings,
    app: Mutex<App>,
    /// Held across a whole rune write (by hand or automatic), so the two
    /// never mix. Take it before `app`, never after.
    auto: Mutex<Auto>,
    /// Requests only ever try this lock. Take it before `app`, never after.
    scout: Mutex<Option<Scout>>,
    /// Answers under way on threads of their own, at most [`MAX_SLOW`].
    slow: AtomicUsize,
    /// The port in a lockfile that was left behind by a client that is
    /// gone, as the watcher last found it, or 0. A lockfile that names
    /// this port counts as no lockfile.
    left_behind: AtomicU32,
}

/// The lockfile as the watcher sees it: None when there is none, and also
/// when the client that wrote it no longer runs (it crashed, or was ended,
/// and could not remove its lockfile). Such a file would otherwise read as
/// a client that is forever starting.
fn watched_lock(shared: &Shared) -> Option<Lock> {
    let lock = find_lock(shared.settings.league_dir.as_deref());
    let left_behind = lock.as_ref().filter(|_| (shared.settings.owner_gone)()).map(|lock| lock.port);
    shared.left_behind.store(left_behind.map_or(0, u32::from), Ordering::Relaxed);
    lock.filter(|_| left_behind.is_none())
}

/// The lockfile as a request sees it: read now, and believed unless the
/// watcher found this very one left behind. A client that starts writes a
/// new port, so it is believed at once.
fn believed_lock(shared: &Shared) -> Option<Lock> {
    find_lock(shared.settings.league_dir.as_deref()).filter(|lock| u32::from(lock.port) != shared.left_behind.load(Ordering::Relaxed))
}

/// A panic elsewhere must not take the window down with it.
fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn try_locked<T>(mutex: &Mutex<T>) -> Option<MutexGuard<'_, T>> {
    match mutex.try_lock() {
        Ok(guard) => Some(guard),
        Err(TryLockError::Poisoned(e)) => Some(e.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    }
}

fn statics_now(shared: &Shared) -> Loaded {
    locked(&shared.app).statics.now()
}

fn statics_result(shared: &Shared) -> Result<Arc<Statics>, String> {
    match statics_now(shared) {
        Loaded::Ready(statics) => Ok(statics),
        Loaded::Loading => Err(STILL_LOADING.to_string()),
        Loaded::Failed(why) => Err(why),
    }
}

/// Starts loading rune data on its own thread when the client is open and
/// there is no copy, or the copy is a day old. Returns at once.
fn ensure_statics(shared: &Arc<Shared>) {
    {
        let mut app = locked(&shared.app);
        if app.conn.is_none() || !app.statics.due(SystemTime::now()) {
            return;
        }
        app.statics.loading = true;
    }
    let finish = |shared: &Shared, result: Result<Statics, String>| {
        let mut app = locked(&shared.app);
        let client_open = app.conn.is_some();
        app.statics.finish(result, client_open, SystemTime::now());
    };
    let theirs = shared.clone();
    let spawned = std::thread::Builder::new().name("statics".to_string()).spawn(move || {
        let load = || statics::load_or_fetch(&theirs.settings.cache_dir, SystemTime::now(), &*theirs.settings.fetch);
        let result = catch_unwind(AssertUnwindSafe(load)).unwrap_or_else(|_| Err("the rune data could not be read".to_string()));
        finish(&theirs, result);
        note_busy();
    });
    if let Err(e) = spawned {
        finish(shared, Err(format!("cannot start loading the rune data: {e}")));
    }
}

fn forget_scout(shared: &Shared) {
    // When a step is under way it sees the new generation and forgets by itself.
    if let Some(mut cache) = try_locked(&shared.scout) {
        *cache = None;
    }
    locked(&shared.app).scout_last = None;
}

fn publish_auto(shared: &Shared, auto: &Auto) {
    let mut app = locked(&shared.app);
    if app.auto_last != auto.last_message {
        app.auto_last = auto.last_message.clone();
    }
}

/// One look at both games: the League client's lockfile and, for Deadlock,
/// the list of process names. With both closed this is a small local file
/// read and one list from Windows, and nothing else: no network.
fn tick(shared: &Arc<Shared>) {
    let settings = &shared.settings;
    let lock = watched_lock(shared);
    let deadlock = (settings.probe)();
    let (lcu, open) = {
        let mut app = locked(&shared.app);
        let open = app.note_games(lock.is_some(), deadlock, settings.open_allowed, settings.open_with_game);
        (app.sync(lock), open)
    };
    // A window that is already showing asks for state every 2 seconds:
    // do not open a second one on top of it.
    if open && !page_seen_within(Duration::from_secs(10)) {
        crate::open_in_browser(&format!("http://127.0.0.1:{}/", settings.port));
    }
    let Some(lcu) = lcu else { return forget_scout(shared) };
    // Loaded as soon as the client appears, so the first champion select
    // does not wait for it.
    ensure_statics(shared);
    // Not while rune data is still loading: a lock-in is handled once, and
    // handling it now would only record "still loading".
    if settings.auto_apply && !matches!(statics_now(shared), Loaded::Loading) {
        let mut auto = locked(&shared.auto);
        auto_apply(&*lcu, &mut auto, &|| statics_result(shared));
        publish_auto(shared, &auto);
    }
}

fn header<'a>(request: &'a Request, name: &'static str) -> Option<&'a str> {
    request.headers().iter().find(|h| h.field.equiv(name)).map(|h| h.value.as_str())
}

struct Reply {
    status: u16,
    content_type: Cow<'static, str>,
    body: Vec<u8>,
    /// The `Cache-Control` value: [`NO_STORE`] for everything but icons.
    cache: &'static str,
}

impl Reply {
    fn text(status: u16, body: &str) -> Reply {
        Reply { status, content_type: "text/plain".into(), body: body.into(), cache: NO_STORE }
    }

    fn json(status: u16, value: Value) -> Reply {
        Reply::json_text(status, value.to_string())
    }

    fn json_text(status: u16, body: String) -> Reply {
        Reply { status, content_type: "application/json".into(), body: body.into_bytes(), cache: NO_STORE }
    }

    fn not_found() -> Reply {
        Reply::text(404, "Not found.")
    }

    fn image(content_type: Cow<'static, str>, body: Vec<u8>) -> Reply {
        Reply { status: 200, content_type, body, cache: KEEP_A_WEEK }
    }

    fn broken() -> Reply {
        Reply::json(500, json!({"error": "Something went wrong inside lane-check."}))
    }

    /// 200 with the value, or 409 with the reason.
    fn result(result: Result<Value, String>) -> Reply {
        match result {
            Ok(value) => Reply::json(200, value),
            Err(e) => Reply::json(409, json!({"error": e})),
        }
    }
}

fn respond(request: Request, reply: Reply) {
    let mut response = Response::from_data(reply.body).with_status_code(reply.status);
    let mut headers = vec![("Content-Type", &*reply.content_type), ("Cache-Control", reply.cache), ("X-Content-Type-Options", "nosniff")];
    if reply.content_type.starts_with("image/") {
        // A picture opened on its own, whatever is inside it, runs nothing.
        headers.push(("Content-Security-Policy", "default-src 'none'; sandbox"));
    }
    for (name, value) in headers {
        if let Ok(h) = Header::from_bytes(name.as_bytes(), value.as_bytes()) {
            response.add_header(h);
        }
    }
    let _ = request.respond(response);
}

fn body_json(request: &mut Request) -> Value {
    let mut body = String::new();
    let _ = request.as_reader().take(MAX_BODY).read_to_string(&mut body);
    serde_json::from_str(&body).unwrap_or(Value::Null)
}

/// The client as it is now. It can close and reopen with a new port and
/// token, so the lockfile (a tiny local file) is read for each request; the
/// connection itself is kept while the lockfile says the same thing.
fn client(shared: &Arc<Shared>) -> (Option<Arc<HttpLcu>>, u64) {
    let lock = believed_lock(shared);
    let (lcu, generation) = {
        let mut app = locked(&shared.app);
        (app.sync(lock), app.generation)
    };
    if lcu.is_some() {
        ensure_statics(shared);
    }
    (lcu, generation)
}

fn finish_mine(shared: &Shared, epoch: u64, result: Option<Mine>) {
    locked(&shared.app).mine.finish(epoch, result, Instant::now());
}

/// The player's own record on `champion`, from memory. The first ask in a
/// champion select starts the read on a thread of its own and answers None;
/// so does every ask until that read is done. No lock is held while the
/// client is asked, and this never waits for it.
fn your_record<L: Lcu + Send + Sync + 'static>(shared: &Arc<Shared>, lcu: &Arc<L>, champion: i64) -> Option<Value> {
    let (have, start, epoch) = {
        let mut app = locked(&shared.app);
        let (have, start) = app.mine.ask(Instant::now());
        (have, start, app.mine.epoch)
    };
    if start {
        let (theirs, lcu) = (shared.clone(), lcu.clone());
        let spawned = std::thread::Builder::new().name("your record".to_string()).spawn(move || {
            let result = catch_unwind(AssertUnwindSafe(|| scout::mine(&*lcu))).unwrap_or(None);
            finish_mine(&theirs, epoch, result);
            note_busy();
        });
        if spawned.is_err() {
            finish_mine(shared, epoch, None);
        }
    }
    have.map(|mine| mine.on(champion))
}

/// What to show after a read of the client. A client that answered is
/// shown as it is, and remembered. One that did not answer just now, but
/// did within [`CONNECTED_GRACE`], is shown as it last answered. `kept`
/// only ever holds an answer of the client that is open now.
fn settled(fresh: Value, kept: &mut Option<(Instant, Value)>, now: Instant) -> Value {
    match fresh["client"].as_str() {
        Some("connected") => {
            *kept = Some((now, fresh.clone()));
            fresh
        }
        Some("starting") => match kept {
            Some((at, last)) if now.saturating_duration_since(*at) < CONNECTED_GRACE => last.clone(),
            _ => {
                *kept = None;
                fresh
            }
        },
        _ => fresh,
    }
}

fn state(shared: &Arc<Shared>) -> Value {
    let (lcu, generation) = client(shared);
    let you = |champion: i64| lcu.as_ref().and_then(|lcu| your_record(shared, lcu, champion));
    state_from(shared, lcu.as_deref().map(|l| l as &dyn Lcu), generation, &you)
}

/// `generation` is the one `lcu` was handed out under.
fn state_from(shared: &Shared, lcu: Option<&dyn Lcu>, generation: u64, you: &dyn Fn(i64) -> Option<Value>) -> Value {
    let mut state = build_state(lcu, &|| statics_result(shared), you);
    // The client named a phase and it is not champion select: the record
    // kept for the last one is let go. An unanswered read changes nothing.
    if state["phase"].as_str().is_some_and(|phase| phase != "ChampSelect") {
        locked(&shared.app).mine.forget();
    }
    if lcu.is_some() {
        let mut app = locked(&shared.app);
        // Not when the client closed or changed while it was being asked.
        if app.generation == generation {
            state = settled(state, &mut app.state_last, Instant::now());
        }
    }
    // Both from memory: the watcher keeps them, nothing is looked up here.
    let (last, deadlock) = {
        let app = locked(&shared.app);
        (app.auto_last.clone(), app.deadlock)
    };
    let lol_running = state["client"].as_str().is_some_and(|client| client != "closed");
    if let Some(map) = state.as_object_mut() {
        map.insert("auto".to_string(), json!({"on": shared.settings.auto_apply, "last": last}));
        map.insert("games".to_string(), games::games_json(lol_running, deadlock));
    }
    state
}

fn scout_step(shared: &Arc<Shared>) -> Value {
    let waiting = || json!({"active": false});
    let (lcu, generation) = client(shared);
    let Some(lcu) = lcu else {
        forget_scout(shared);
        return waiting();
    };
    let statics = match statics_now(shared) {
        Loaded::Ready(statics) => Some(statics),
        // The page asks again in a moment, and then has the champion names.
        Loaded::Loading => return waiting(),
        Loaded::Failed(_) => None,
    };
    let Some(mut cache) = try_locked(&shared.scout) else {
        // Another request is asking the client right now: same answer as last time.
        return locked(&shared.app).scout_last.clone().unwrap_or_else(waiting);
    };
    let value = scout::step(&*lcu, &mut cache, SCOUT_BUDGET, &|id| champion_name(statics.as_deref(), id));
    let mut app = locked(&shared.app);
    if app.generation != generation {
        // The client closed or changed while this ran.
        *cache = None;
        return waiting();
    }
    app.scout_last = cache.is_some().then(|| value.clone());
    value
}

fn champion_name(statics: Option<&Statics>, id: i64) -> String {
    match statics {
        Some(s) => s.champion(id),
        None => format!("#{id}"),
    }
}

fn lookup(shared: &Arc<Shared>, body: &Value) -> Result<Value, String> {
    let id = body.get("id").and_then(Value::as_str).unwrap_or("");
    let (lcu, _) = client(shared);
    let lcu = lcu.ok_or(CLIENT_CLOSED)?;
    let statics = match statics_now(shared) {
        Loaded::Ready(statics) => Some(statics),
        Loaded::Loading => return Err(NAMES_LOADING.to_string()),
        Loaded::Failed(_) => None,
    };
    scout::lookup(&*lcu, id, &|id| champion_name(statics.as_deref(), id))
}

/// The signed-in player's id, to mark their row in a match. Read from the
/// client once and kept while that client stays open. No lock is held
/// while the client is asked.
fn viewer(shared: &Shared, lcu: &dyn Lcu, generation: u64) -> Option<String> {
    if let Some(puuid) = locked(&shared.app).puuid.clone() {
        return Some(puuid);
    }
    let puuid = scout::own_puuid(lcu)?;
    let mut app = locked(&shared.app);
    if app.generation == generation {
        app.puuid = Some(puuid.clone());
    }
    Some(puuid)
}

fn failed(status: u16, why: &str) -> Reply {
    Reply::json(status, json!({"error": why}))
}

/// One finished game. 409 while the client is closed or the champion names
/// are still loading (the same as a lookup), 502 when the match cannot be had.
fn match_reply(shared: &Arc<Shared>, id: u64) -> Reply {
    let (lcu, generation) = client(shared);
    let Some(lcu) = lcu else { return failed(409, CLIENT_CLOSED) };
    match statics_now(shared) {
        Loaded::Ready(statics) => match_from(shared, &*lcu, &statics, generation, id),
        Loaded::Loading => failed(409, NAMES_LOADING),
        Loaded::Failed(why) => failed(502, &why),
    }
}

fn match_from(shared: &Shared, lcu: &dyn Lcu, statics: &Statics, generation: u64, id: u64) -> Reply {
    let viewer = viewer(shared, lcu, generation);
    match scout::match_detail(lcu, statics, id, viewer.as_deref()) {
        Ok(detail) => Reply::json(200, detail),
        Err(why) => failed(502, &why),
    }
}

fn apply(shared: &Arc<Shared>, body: &Value) -> Result<Value, String> {
    let index = body.get("index").and_then(Value::as_u64).and_then(|i| usize::try_from(i).ok()).ok_or("Which rune page?")?;
    // The champion the page showed: the write is refused if it changed since.
    let champion = body.get("champion").and_then(Value::as_str);
    let (lcu, _) = client(shared);
    let lcu = lcu.ok_or(CLIENT_CLOSED)?;
    let statics = statics_result(shared)?;
    let mut auto = locked(&shared.auto);
    let sentence = apply_page(&*lcu, &statics, index, champion)?;
    // The watcher must not put its own page over this choice.
    auto.note_manual(&*lcu);
    publish_auto(shared, &auto);
    Ok(json!({"applied": sentence}))
}

fn image_dir(shared: &Shared) -> PathBuf {
    shared.settings.cache_dir.join("img")
}

/// Where a League icon is fetched from. Champion and rank icons need no
/// game data; the others need it loaded, and are None until it is.
fn icon_url(shared: &Shared, icon: &Icon) -> Option<String> {
    if let Some(url) = icon.fixed_url() {
        return Some(url);
    }
    let Loaded::Ready(statics) = statics_now(shared) else { return None };
    let path = match *icon {
        Icon::Perk(id) => statics.perk_icon(id.into()),
        Icon::Style(id) => statics.style_icon(id.into()),
        Icon::Spell(id) => statics.spell_icon(id.into()),
        Icon::Champion(_) | Icon::Rank(_) => None,
    };
    images::asset_url(path?)
}

fn icon_failed_recently(shared: &Shared, icon: &Icon) -> bool {
    let mut app = locked(&shared.app);
    let name = icon.file();
    match app.icon_failures.get(&name) {
        Some(until) if Instant::now() < *until => true,
        Some(_) => {
            app.icon_failures.remove(&name);
            false
        }
        None => false,
    }
}

fn note_icon_failure(shared: &Shared, icon: &Icon, miss: Miss) {
    let wait = match miss {
        Miss::NotAPicture => ICON_RETRY_AFTER_REFUSAL,
        Miss::NoAnswer => ICON_RETRY_AFTER_NO_ANSWER,
    };
    let now = Instant::now();
    let mut app = locked(&shared.app);
    if app.icon_failures.len() >= MAX_ICON_FAILURES {
        app.icon_failures.retain(|_, until| now < *until);
    }
    if app.icon_failures.len() >= MAX_ICON_FAILURES {
        app.icon_failures.clear();
    }
    app.icon_failures.insert(icon.file(), now + wait);
}

/// An answer that may wait for the network. Made on a thread of its own.
#[derive(Debug, PartialEq)]
enum Slow {
    Icon { icon: Icon, url: String },
    DeadlockImage { kind: String, id: String },
    DeadlockApi { path: String, query: String },
    /// One finished League game, asked of the client.
    Match { id: u64 },
}

/// Either the answer, made at once from memory, disk and the League
/// client, or the work that still has to be done for it.
enum Plan {
    Ready(Reply),
    Slow(Slow),
}

/// An icon from disk is answered at once, and so is one that cannot be
/// had (failed a moment ago, or its address is not known yet): no network
/// either way. Only a first fetch is slow.
fn plan_image(path: &str, shared: &Shared) -> Plan {
    match images::parse(path) {
        None => Plan::Ready(Reply::not_found()),
        Some(Target::Deadlock { kind, id }) => Plan::Slow(Slow::DeadlockImage { kind: kind.to_string(), id: id.to_string() }),
        Some(Target::Lol(icon)) => {
            if let Some((content_type, bytes)) = images::read_cached(&image_dir(shared), &icon) {
                return Plan::Ready(Reply::image(content_type.into(), bytes));
            }
            if icon_failed_recently(shared, &icon) {
                return Plan::Ready(Reply::not_found());
            }
            match icon_url(shared, &icon) {
                Some(url) => Plan::Slow(Slow::Icon { icon, url }),
                None => Plan::Ready(Reply::not_found()),
            }
        }
    }
}

fn plan(found: Route, path: &str, query: &str, body: &Value, shared: &Arc<Shared>) -> Plan {
    match found {
        Route::Image => plan_image(path, shared),
        Route::Deadlock if query.len() > MAX_DEADLOCK_QUERY => Plan::Ready(Reply::json(404, json!({"error": "Not found."}))),
        Route::Deadlock => Plan::Slow(Slow::DeadlockApi { path: path.to_string(), query: query.to_string() }),
        Route::Match(id) => Plan::Slow(Slow::Match { id }),
        _ => Plan::Ready(answer(found, path.starts_with("/api/"), body, shared)),
    }
}

/// Does the slow work. No lock is held while the network or the League
/// client is asked.
fn run_slow(slow: Slow, shared: &Arc<Shared>) -> Reply {
    match slow {
        Slow::Match { id } => match_reply(shared, id),
        Slow::Icon { icon, url } => match images::fetch_and_cache(&image_dir(shared), &icon, &url, &*shared.settings.fetch_image) {
            Ok((content_type, bytes)) => Reply::image(content_type.into(), bytes),
            Err(miss) => {
                note_icon_failure(shared, &icon, miss);
                Reply::not_found()
            }
        },
        Slow::DeadlockImage { kind, id } => match crate::deadlock::image(&kind, &id, &shared.settings.cache_dir) {
            Some((content_type, bytes)) if content_type.starts_with("image/") => Reply::image(content_type.into(), bytes),
            _ => Reply::not_found(),
        },
        Slow::DeadlockApi { path, query } => match crate::deadlock::api(&path, &query, &shared.settings.cache_dir) {
            Some((status, body)) => Reply::json_text(status, body),
            None => Reply::json(404, json!({"error": "Not found."})),
        },
    }
}

/// Takes one of the [`MAX_SLOW`] places, or says there is none.
fn take_slow_place(slow: &AtomicUsize) -> bool {
    if slow.fetch_add(1, Ordering::SeqCst) < MAX_SLOW {
        return true;
    }
    slow.fetch_sub(1, Ordering::SeqCst);
    false
}

/// Answers on a thread of its own, so the request worker is free again
/// at once. The thread ends with the answer; nothing stays behind.
fn hand_off(request: Request, slow: Slow, shared: &Arc<Shared>) {
    if !take_slow_place(&shared.slow) {
        let busy = "Busy. Try again in a moment.";
        let reply = if matches!(slow, Slow::DeadlockApi { .. } | Slow::Match { .. }) { failed(503, busy) } else { Reply::text(503, busy) };
        return respond(request, reply);
    }
    let theirs = shared.clone();
    let spawned = std::thread::Builder::new().name("slow answer".to_string()).spawn(move || {
        let reply = catch_unwind(AssertUnwindSafe(|| run_slow(slow, &theirs))).unwrap_or_else(|_| Reply::broken());
        theirs.slow.fetch_sub(1, Ordering::SeqCst);
        respond(request, reply);
        note_busy();
    });
    if spawned.is_err() {
        // The request went with the thread that never started; the
        // server closes it with an error of its own.
        shared.slow.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Ends the program a moment from now, so that an answer already on its
/// way still gets out. The one way lane-check stops itself: the page's
/// Quit button and the notification area icon's Quit both come here. The
/// icon is taken away first; nothing else needs tidying, since every file
/// lane-check writes is written whole before it is put in place.
pub fn quit() {
    let stop = || {
        std::thread::sleep(QUIT_AFTER);
        crate::tray::remove();
        std::process::exit(0);
    };
    if std::thread::Builder::new().name("quit".to_string()).spawn(stop).is_err() {
        crate::tray::remove();
        std::process::exit(0);
    }
}

fn answer(found: Route, api: bool, body: &Value, shared: &Arc<Shared>) -> Reply {
    match found {
        Route::Page => Reply { status: 200, content_type: "text/html; charset=utf-8".into(), body: PAGE.into(), cache: NO_STORE },
        Route::Refused if api => Reply::json(403, json!({"error": NOT_THIS_WINDOW})),
        Route::Refused => Reply::text(403, NOT_THIS_WINDOW),
        Route::BadRequest => failed(400, "Not a request this window understands."),
        // Icons, matches and the Deadlock side are planned in `plan`, never answered here.
        Route::NotFound | Route::Image | Route::Deadlock | Route::Match(_) => Reply::not_found(),
        Route::State => {
            page_seen();
            Reply::json(200, state(shared))
        }
        Route::Scout => Reply::json(200, scout_step(shared)),
        Route::Lookup => Reply::result(lookup(shared, body)),
        Route::Apply => Reply::result(apply(shared, body)),
        Route::Quit => {
            // Answer first, then stop.
            quit();
            Reply::json(200, json!({"stopped": true}))
        }
    }
}

fn handle(mut request: Request, shared: &Arc<Shared>) {
    let url = request.url().to_string();
    let (path, query) = url.split_once('?').unwrap_or((&url, ""));
    let found = route(&Head {
        method: request.method(),
        path,
        query,
        host: header(&request, "Host"),
        origin: header(&request, "Origin"),
        marker: header(&request, "X-Lane-Check"),
        fetch_site: header(&request, "Sec-Fetch-Site"),
        port: shared.settings.port,
    });
    let body = if matches!(found, Route::Lookup | Route::Apply) { body_json(&mut request) } else { Value::Null };
    if matches!(found, Route::Page | Route::Lookup | Route::Apply | Route::Image | Route::Deadlock | Route::Match(_)) {
        note_busy();
    }
    // A panic while answering costs this one request, not the thread.
    let planned = catch_unwind(AssertUnwindSafe(|| plan(found, path, query, &body, shared))).unwrap_or_else(|_| Plan::Ready(Reply::broken()));
    match planned {
        Plan::Ready(reply) => respond(request, reply),
        Plan::Slow(slow) => hand_off(request, slow, shared),
    }
}

fn work(server: &Server, shared: &Arc<Shared>) {
    for request in server.incoming_requests() {
        handle(request, shared);
    }
}

/// `open_allowed` false means the window never opens by
/// itself, not at start and not when a game starts.
pub fn serve(config: &Config, port: u16, cache_dir: PathBuf, open_allowed: bool) -> Result<(), String> {
    let server = Arc::new(Server::http(("127.0.0.1", port)).map_err(|e| format!("cannot open 127.0.0.1:{port}: {e}"))?);
    let league_dir = config.league_dir.clone();
    let settings = Settings {
        owner_gone: Box::new(move || games::league_lock_left_behind(league_dir.as_deref())),
        league_dir: config.league_dir.clone(),
        auto_apply: config.auto_apply != Some(false),
        open_allowed,
        open_with_game: config.open_with_game(),
        port,
        cache_dir,
        probe: Box::new(games::deadlock),
        fetch: Box::new(statics::fetch_file),
        fetch_image: Box::new(images::fetch),
    };
    // Starting while a game is already open must not open a second tab:
    // the League client is looked at here, Deadlock in `Shared::new`.
    let shared = Arc::new(Shared::new(settings, false));
    let client_was_open = watched_lock(&shared).is_some();
    locked(&shared.app).client_was_open = client_was_open;
    // Starting up counts as work: what it leaves behind goes back too.
    note_busy();
    // Only now that the port is ours: a second copy never shows an icon.
    if config.tray != Some(false) {
        crate::tray::start(port);
    }

    {
        let shared = shared.clone();
        std::thread::Builder::new()
            .name("watcher".to_string())
            .spawn(move || loop {
                std::thread::sleep(WATCH_EVERY);
                // A panic in one look must not end the watching.
                let _ = catch_unwind(AssertUnwindSafe(|| tick(&shared)));
                settle();
            })
            .map_err(|e| format!("cannot start the game watcher: {e}"))?;
    }
    for n in 1..WORKERS {
        let (server, shared) = (server.clone(), shared.clone());
        std::thread::Builder::new()
            .name(format!("worker {n}"))
            .spawn(move || work(&server, &shared))
            .map_err(|e| format!("cannot start a request worker: {e}"))?;
    }
    work(&server, &shared);
    Ok(())
}

impl Shared {
    fn new(settings: Settings, client_was_open: bool) -> Shared {
        let deadlock = (settings.probe)();
        Shared {
            settings,
            app: Mutex::new(App {
                statics: StaticsCache::default(),
                conn: None,
                generation: 0,
                client_was_open,
                deadlock,
                auto_last: None,
                scout_last: None,
                icon_failures: HashMap::new(),
                mine: MineCache::default(),
                state_last: None,
                puuid: None,
            }),
            auto: Mutex::new(Auto::default()),
            scout: Mutex::new(None),
            slow: AtomicUsize::new(0),
            left_behind: AtomicU32::new(0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    const PORT: u16 = 8790;
    const HOST: &str = "127.0.0.1:8790";
    const ORIGIN: &str = "http://127.0.0.1:8790";
    const ROUTES: [(Method, &str, Route); 12] = [
        (Method::Get, "/", Route::Page),
        (Method::Get, "/api/state", Route::State),
        (Method::Get, "/api/scout", Route::Scout),
        (Method::Post, "/api/lookup", Route::Lookup),
        (Method::Post, "/api/runes/apply", Route::Apply),
        (Method::Post, "/api/quit", Route::Quit),
        (Method::Get, "/img/lol/champion/266", Route::Image),
        (Method::Get, "/img/lol/perk/8010", Route::Image),
        (Method::Get, "/img/lol/rank/gold", Route::Image),
        (Method::Get, "/img/dl/hero/13", Route::Image),
        (Method::Get, "/api/dl/heroes", Route::Deadlock),
        (Method::Get, "/api/dl/player/123/matches", Route::Deadlock),
    ];

    /// A request as the page itself sends it.
    fn from_page<'a>(method: &'a Method, path: &'a str) -> Head<'a> {
        Head { method, path, query: "", host: Some(HOST), origin: Some(ORIGIN), marker: Some("1"), fetch_site: Some("same-origin"), port: PORT }
    }

    #[test]
    fn a_match_is_asked_for_by_a_number_of_up_to_twelve_digits() {
        let asked = |query: &'static str| route(&Head { query, ..from_page(&Method::Get, "/api/match") });
        for (query, id) in [("id=1", 1), ("id=0", 0), ("id=5123456789", 5_123_456_789), ("id=007", 7), ("id=999999999999", 999_999_999_999)] {
            assert_eq!(asked(query), Route::Match(id), "{query}");
        }
        // Anything else is refused here, before the client is asked anything.
        for query in ["", "id", "id=", "id=1234567890123", "id=-1", "id=+1", "id=1.5", "id=1e3", "id=abc", "id=1&x=2", "x=2&id=1", "id=1&id=2", "ID=1", "id=1 ", "id=%31", "id=\u{661}", "game=1"] {
            assert_eq!(asked(query), Route::BadRequest, "{query:?}");
        }
        // A read like the others: no marker needed, but only from this window.
        assert_eq!(route(&Head { query: "id=1", marker: None, origin: None, fetch_site: None, ..from_page(&Method::Get, "/api/match") }), Route::Match(1));
        for query in ["id=1", "id=x"] {
            assert_eq!(route(&Head { query, host: Some("evil.example:8790"), ..from_page(&Method::Get, "/api/match") }), Route::Refused);
            assert_eq!(route(&Head { query, fetch_site: Some("cross-site"), ..from_page(&Method::Get, "/api/match") }), Route::Refused);
            assert_eq!(route(&Head { query, ..from_page(&Method::Post, "/api/match") }), Route::NotFound);
            assert_eq!(route(&Head { query, ..from_page(&Method::Get, "/api/match/") }), Route::NotFound);
        }
        // Other paths do not mind a query.
        assert_eq!(route(&Head { query: "id=x", ..from_page(&Method::Get, "/api/state") }), Route::State);
    }

    #[test]
    fn a_bad_match_number_is_a_400_and_a_good_one_is_slow_work() {
        let dir = tempfile::tempdir().unwrap();
        let release = Arc::new(AtomicBool::new(false));
        let gate = release.clone();
        let shared = shared(dir.path(), Box::new(move |file| {
            while !gate.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            sample_file(file)
        }));
        let ask = |query: &'static str| {
            let found = route(&Head { query, ..from_page(&Method::Get, "/api/match") });
            plan(found, "/api/match", query, &Value::Null, &shared)
        };
        let reply = ready(ask("id=nope"));
        assert_eq!((reply.status, &*reply.content_type, text(&reply).contains("\"error\"")), (400, "application/json", true));
        // Never on a request worker: the client is asked on a thread of its own.
        assert_eq!(slow(ask("id=9001")), Slow::Match { id: 9001 });
        // With the client closed that thread says so, as the other League routes do.
        let reply = run_slow(Slow::Match { id: 9001 }, &shared);
        assert_eq!((reply.status, text(&reply)), (409, json!({"error": CLIENT_CLOSED}).to_string().as_str()));
        // The client is open and the champion names are not there yet.
        client_opens(dir.path());
        let reply = match_reply(&shared, 9001);
        assert_eq!((reply.status, text(&reply).contains(NAMES_LOADING)), (409, true));
        release.store(true, Ordering::SeqCst);
    }

    #[test]
    fn a_match_marks_the_signed_in_player_and_asks_who_that_is_once() {
        let dir = tempfile::tempdir().unwrap();
        let shared = shared(dir.path(), Box::new(sample_file));
        let (client, statics) = (CountingClient::new(), statics::tests::sample());
        client.hold.store(true, Ordering::SeqCst);
        let (theirs, lcu) = (shared.clone(), client.clone());
        let first = std::thread::spawn(move || match_from(&theirs, &*lcu, &statics::tests::sample(), 0, 9001));
        wait_until("the client is being asked", || client.asked() == 1);
        // No lock is held while the client is asked.
        assert!(shared.app.try_lock().is_ok() && shared.auto.try_lock().is_ok() && shared.scout.try_lock().is_ok());
        client.hold.store(false, Ordering::SeqCst);
        let reply = first.join().unwrap();
        let detail: Value = serde_json::from_str(text(&reply)).unwrap();
        assert_eq!(reply.status, 200, "{detail}");
        let players = |team: usize| detail["teams"][team]["players"].as_array().unwrap().clone();
        assert_eq!((players(0).len(), players(1).len()), (1, 1));
        assert_eq!((&players(0)[0]["you"], &players(0)[0]["name"]), (&json!(true), &json!("Me#NA1")));
        assert!(players(1)[0].get("you").is_none());
        // Who is signed in was asked once; the next match asks for the match only.
        assert_eq!(*client.asked.lock().unwrap(), ["/lol-summoner/v1/current-summoner", "/lol-match-history/v1/games/9001"]);
        assert_eq!(match_from(&shared, &*client, &statics, 0, 9001).status, 200);
        assert_eq!(client.asked(), 3);
        // A match the client does not have: 502 with the reason.
        let reply = match_from(&shared, &*client, &statics, 0, 9002);
        let said: Value = serde_json::from_str(text(&reply)).unwrap();
        assert_eq!(reply.status, 502);
        assert!(said["error"].as_str().is_some_and(|why| !why.is_empty()), "{said}");
        // Another client appears: who is signed in there is asked again,
        // and an answer for the old one is not kept.
        locked(&shared.app).sync(Some(Lock { port: 4000, token: "pw".to_string() }));
        assert!(locked(&shared.app).puuid.is_none());
        assert_eq!(match_from(&shared, &*client, &statics, 0, 9001).status, 200);
        assert!(locked(&shared.app).puuid.is_none());
        assert_eq!(match_from(&shared, &*client, &statics, 1, 9001).status, 200);
        assert_eq!(locked(&shared.app).puuid.as_deref(), Some("me-1"));
    }

    /// A client that is connected, and answers or not as the test says.
    struct Flaky {
        answers: AtomicBool,
        phase: Mutex<&'static str>,
    }

    impl Lcu for Flaky {
        fn get(&self, path: &str) -> Result<(u16, String), String> {
            if !self.answers.load(Ordering::SeqCst) {
                return Err("no answer".to_string());
            }
            match path {
                "/lol-gameflow/v1/gameflow-phase" => Ok((200, format!("\"{}\"", self.phase.lock().unwrap()))),
                "/lol-summoner/v1/current-summoner" => Ok((200, r#"{"gameName":"Me","tagLine":"NA1","summonerLevel":30}"#.to_string())),
                _ => Ok((404, "{}".to_string())),
            }
        }
        fn post(&self, path: &str, _: &str) -> Result<(u16, String), String> {
            panic!("reading the state never writes: POST {path}")
        }
        fn put(&self, path: &str, _: &str) -> Result<(u16, String), String> {
            panic!("reading the state never writes: PUT {path}")
        }
        fn patch(&self, path: &str, _: &str) -> Result<(u16, String), String> {
            panic!("reading the state never writes: PATCH {path}")
        }
    }

    #[test]
    fn one_unanswered_read_does_not_turn_a_connected_client_into_a_starting_one() {
        let dir = tempfile::tempdir().unwrap();
        let shared = shared(dir.path(), Box::new(sample_file));
        let client = Flaky { answers: AtomicBool::new(false), phase: Mutex::new("Lobby") };
        let read = |generation: u64| state_from(&shared, Some(&client), generation, &|_| None);
        // A client that has not answered yet is starting.
        assert_eq!(read(0)["client"], "starting");
        client.answers.store(true, Ordering::SeqCst);
        let good = read(0);
        assert_eq!((&good["client"], &good["phase"], &good["summoner"]["name"]), (&json!("connected"), &json!("Lobby"), &json!("Me")));
        // It stops answering (busy, or the kept connection was dropped):
        // still connected, as it last answered, and both games still named.
        client.answers.store(false, Ordering::SeqCst);
        for _ in 0..3 {
            let kept = read(0);
            assert_eq!(kept, good);
            assert_eq!(kept["games"]["lol"]["running"], true);
        }
        // It answers again: what it says now, not the copy.
        *client.phase.lock().unwrap() = "Matchmaking";
        client.answers.store(true, Ordering::SeqCst);
        assert_eq!(read(0)["phase"], "Matchmaking");
        // Silent for longer than the grace: starting, and the copy is gone.
        client.answers.store(false, Ordering::SeqCst);
        if let Some((at, _)) = locked(&shared.app).state_last.as_mut() {
            *at -= CONNECTED_GRACE;
        }
        assert_eq!(read(0)["client"], "starting");
        assert!(locked(&shared.app).state_last.is_none());
        // A different client (it was closed and opened again) starts from
        // nothing: what the old one said is not shown for the new one.
        client.answers.store(true, Ordering::SeqCst);
        assert_eq!(read(0)["client"], "connected");
        locked(&shared.app).sync(Some(Lock { port: 4000, token: "pw".to_string() }));
        client.answers.store(false, Ordering::SeqCst);
        assert_eq!(read(1)["client"], "starting");
        // An answer that belongs to the old client is not kept for the new one.
        client.answers.store(true, Ordering::SeqCst);
        assert_eq!(read(0)["client"], "connected");
        assert!(locked(&shared.app).state_last.is_none());
        // Closed is closed at once, whatever was kept.
        assert_eq!(state_from(&shared, None, 1, &|_| None)["client"], "closed");
    }

    #[test]
    fn a_lockfile_left_behind_by_a_client_that_is_gone_reads_as_closed() {
        let dir = tempfile::tempdir().unwrap();
        let (gone, asked) = (Arc::new(AtomicBool::new(true)), Arc::new(AtomicUsize::new(0)));
        let (is_gone, count) = (gone.clone(), asked.clone());
        let owner_gone: OwnerGone = Box::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
            is_gone.load(Ordering::SeqCst)
        });
        let shared = shared_with_owner(dir.path(), Box::new(sample_file), no_icons(), Box::new(Deadlock::default), owner_gone);
        // No lockfile: nobody is asked whether its client is gone.
        tick(&shared);
        assert_eq!(asked.load(Ordering::SeqCst), 0);
        // A lockfile whose client is gone: closed, for the watcher (no
        // window opens, nothing is loaded) and for every request, at once.
        client_opens(dir.path());
        let looks = |open_allowed: bool| {
            let lock = watched_lock(&shared);
            locked(&shared.app).note_games(lock.is_some(), Deadlock::default(), open_allowed, None)
        };
        assert!(!looks(true));
        tick(&shared);
        let start = Instant::now();
        let now = state(&shared);
        assert_eq!((&now["client"], &now["games"]["lol"]["running"]), (&json!("closed"), &json!(false)));
        assert_eq!(scout_step(&shared), json!({"active": false}));
        assert_eq!(lookup(&shared, &json!({"id": "A#B"})).unwrap_err(), CLIENT_CLOSED);
        assert_eq!(match_reply(&shared, 1).status, 409);
        assert!(start.elapsed() < Duration::from_secs(1), "nothing is asked of a client that is gone");
        let app = locked(&shared.app);
        assert!(app.conn.is_none() && !app.statics.loading && app.statics.loaded.is_none() && !app.client_was_open);
        drop(app);
        // Requests never ask about the client's process themselves.
        assert_eq!(asked.load(Ordering::SeqCst), 2);
        // The client starts: it writes a new port, which a request believes
        // at once, before the watcher's next look.
        std::fs::write(dir.path().join("lockfile"), "LeagueClient:9:4001:pw:https").unwrap();
        gone.store(false, Ordering::SeqCst);
        assert!(client(&shared).0.is_some());
        // And the watcher sees a client that just appeared: the window may open.
        assert!(looks(true));
        assert_eq!(shared.left_behind.load(Ordering::Relaxed), 0);
        // The same port again in a later lockfile is believed too.
        std::fs::write(dir.path().join("lockfile"), "LeagueClient:9:4000:pw:https").unwrap();
        assert!(client(&shared).0.is_some());
    }

    #[test]
    fn the_kept_answer_is_used_only_for_a_client_that_just_answered() {
        let now = Instant::now();
        let (connected, starting, closed) = (json!({"client": "connected", "phase": "Lobby"}), json!({"client": "starting"}), json!({"client": "closed"}));
        let mut kept = None;
        assert_eq!(settled(starting.clone(), &mut kept, now), starting);
        assert_eq!(settled(connected.clone(), &mut kept, now), connected);
        assert_eq!(settled(starting.clone(), &mut kept, now + CONNECTED_GRACE - Duration::from_millis(1)), connected);
        assert!(kept.is_some());
        assert_eq!(settled(starting.clone(), &mut kept, now + CONNECTED_GRACE), starting);
        assert!(kept.is_none());
        // Each good answer starts the time again.
        settled(connected.clone(), &mut kept, now);
        settled(connected.clone(), &mut kept, now + CONNECTED_GRACE);
        assert_eq!(settled(starting.clone(), &mut kept, now + CONNECTED_GRACE * 2 - Duration::from_millis(1)), connected);
        assert_eq!(settled(closed.clone(), &mut kept, now), closed);
    }

    #[test]
    fn only_this_window_is_answered() {
        assert!(host_ok(Some("127.0.0.1:8790"), 8790));
        assert!(host_ok(Some("localhost:8790"), 8790));
        for bad in [None, Some("127.0.0.1:8791"), Some("evil.example:8790"), Some("127.0.0.1"), Some("127.0.0.1:8790.evil.example")] {
            assert!(!host_ok(bad, 8790), "{bad:?}");
        }
    }

    #[test]
    fn writes_need_the_marker_and_a_matching_origin() {
        assert!(write_ok(Some("1"), Some("http://127.0.0.1:8790"), 8790));
        assert!(write_ok(Some("1"), None, 8790));
        assert!(!write_ok(None, Some("http://127.0.0.1:8790"), 8790));
        assert!(!write_ok(Some("1"), Some("https://evil.example"), 8790));
        assert!(!write_ok(Some("1"), Some("http://127.0.0.1:9999"), 8790));
    }

    #[test]
    fn the_page_reaches_every_route() {
        for (method, path, expected) in &ROUTES {
            assert_eq!(route(&from_page(method, path)), *expected, "{path}");
            // A tool such as curl sends no Sec-Fetch-Site; a typed address sends "none".
            for fetch_site in [None, Some("none")] {
                assert_eq!(route(&Head { fetch_site, ..from_page(method, path) }), *expected, "{path} {fetch_site:?}");
            }
        }
        // A read needs neither the marker nor an origin.
        assert_eq!(route(&Head { marker: None, origin: None, ..from_page(&Method::Get, "/api/state") }), Route::State);
    }

    #[test]
    fn every_route_is_refused_with_a_bad_host() {
        for (method, path, _) in &ROUTES {
            for host in [None, Some("evil.example:8790"), Some("127.0.0.1:8791"), Some("127.0.0.1")] {
                assert_eq!(route(&Head { host, ..from_page(method, path) }), Route::Refused, "{path} {host:?}");
            }
        }
    }

    #[test]
    fn every_route_is_refused_from_another_site() {
        for (method, path, _) in &ROUTES {
            for fetch_site in ["cross-site", "same-site", "", "Same-Origin"] {
                assert_eq!(route(&Head { fetch_site: Some(fetch_site), ..from_page(method, path) }), Route::Refused, "{path} {fetch_site:?}");
            }
        }
    }

    #[test]
    fn writes_are_refused_without_the_marker_or_with_a_foreign_origin() {
        for path in ["/api/lookup", "/api/runes/apply", "/api/quit"] {
            let page = || from_page(&Method::Post, path);
            assert_eq!(route(&Head { marker: None, ..page() }), Route::Refused, "{path}");
            assert_eq!(route(&Head { marker: Some("0"), ..page() }), Route::Refused, "{path}");
            assert_eq!(route(&Head { origin: Some("https://evil.example"), ..page() }), Route::Refused, "{path}");
            assert_eq!(route(&Head { origin: Some("http://127.0.0.1:9999"), ..page() }), Route::Refused, "{path}");
            // Also with nothing said about where it comes from.
            assert_eq!(route(&Head { marker: None, origin: None, fetch_site: None, ..page() }), Route::Refused, "{path}");
        }
    }

    #[test]
    fn unknown_paths_and_wrong_methods_are_not_found() {
        for (method, path) in [
            (Method::Get, "/nope"),
            (Method::Get, "/api"),
            (Method::Get, "/api/state/"),
            (Method::Get, "/api/lookup"),
            (Method::Get, "/api/runes/apply"),
            (Method::Post, "/api/state"),
            (Method::Post, "/"),
            (Method::Put, "/api/runes/apply"),
            (Method::Get, ""),
            // Icons: only the fixed games and kinds, digits, known tiers.
            (Method::Get, "/img/lol/champion/../../x"),
            (Method::Get, "/img/lol/champion/abc"),
            (Method::Get, "/img/lol/champion/1234567890"),
            (Method::Get, "/img/lol/champion/266/"),
            (Method::Get, "/img/lol/item/1001"),
            (Method::Get, "/img/lol/rank/wood"),
            (Method::Get, "/img/tft/champion/1"),
            (Method::Get, "/img/dl/hero/..%2Fx"),
            (Method::Get, "/img/dl/hero/a.b"),
            (Method::Get, "/img/"),
            (Method::Get, "/img"),
            (Method::Post, "/img/lol/champion/266"),
            // The Deadlock side: plain words below /api/dl/ only.
            (Method::Get, "/api/dl"),
            (Method::Get, "/api/dl/"),
            (Method::Get, "/api/dl/../state"),
            (Method::Get, "/api/dl/a//b"),
            (Method::Get, "/api/dl/a.json"),
            (Method::Get, "/api/dl/a%2Fb"),
            (Method::Get, "/api/dl/a b"),
            (Method::Get, "/api/dlx/heroes"),
            (Method::Post, "/api/dl/heroes"),
        ] {
            assert_eq!(route(&from_page(&method, path)), Route::NotFound, "{method} {path}");
        }
        let long = format!("/api/dl/{}", "a".repeat(MAX_DEADLOCK_PATH));
        assert_eq!(route(&from_page(&Method::Get, &long)), Route::NotFound);
        // A bad host is refused before the path is even looked at.
        assert_eq!(route(&Head { host: Some("evil.example"), ..from_page(&Method::Get, "/nope") }), Route::Refused);
    }

    #[test]
    fn page_has_no_outside_resources() {
        assert!(!PAGE.contains("http://") && !PAGE.contains("https://"));
        assert!(!PAGE.contains("innerHTML"));
    }

    #[test]
    fn window_opens_only_when_the_client_appears() {
        // Closed, now open: once.
        assert!(should_open(false, true, true, None));
        assert!(should_open(false, true, true, Some(true)));
        // Already open (also: lane-check started while the client was open),
        // still closed, or just closed: never.
        assert!(!should_open(true, true, true, None));
        assert!(!should_open(false, false, true, None));
        assert!(!should_open(true, false, true, None));
        // --no-open, or the setting, turns it off.
        assert!(!should_open(false, true, false, None));
        assert!(!should_open(false, true, false, Some(true)));
        assert!(!should_open(false, true, true, Some(false)));
    }

    #[test]
    fn window_opens_once_when_either_game_appears() {
        let dir = tempfile::tempdir().unwrap();
        let shared = shared(dir.path(), Box::new(sample_file));
        let (off, installed, running) = (Deadlock::default(), Deadlock::new(false, true), Deadlock::new(true, true));
        let mut app = locked(&shared.app);
        // Nothing runs, or Deadlock is only installed: no window.
        assert!(!app.note_games(false, off, true, None));
        assert!(!app.note_games(false, installed, true, None));
        // Deadlock starts: once, exactly as for the League client.
        assert!(app.note_games(false, running, true, None));
        assert!(!app.note_games(false, running, true, None));
        // The League client starts while Deadlock runs: once more.
        assert!(app.note_games(true, running, true, None));
        assert!(!app.note_games(true, running, true, None));
        // Deadlock closes and starts again while the client stays open.
        assert!(!app.note_games(true, installed, true, None));
        assert!(app.note_games(true, running, true, Some(true)));
        // Both appear in the same look: one window.
        assert!(!app.note_games(false, installed, true, None));
        assert!(app.note_games(true, running, true, None));
        // --no-open, or the setting, turns it off for both games, and what
        // was seen is still kept: turning up later is not "just started".
        for (allowed, setting) in [(false, None), (false, Some(true)), (true, Some(false))] {
            assert!(!app.note_games(false, installed, true, None));
            assert!(!app.note_games(true, running, allowed, setting), "{allowed} {setting:?}");
            assert!(!app.note_games(true, running, true, None));
            assert!(app.client_was_open && app.deadlock == running);
        }
    }

    /// A look for Deadlock that says what the test last put in, and counts
    /// how often it was asked.
    fn fake_games(seen: &Arc<Mutex<Deadlock>>, looks: &Arc<AtomicUsize>) -> Probe {
        let (seen, looks) = (seen.clone(), looks.clone());
        Box::new(move || {
            looks.fetch_add(1, Ordering::SeqCst);
            *seen.lock().unwrap()
        })
    }

    fn no_icons() -> FetchImage {
        Box::new(|url| panic!("no icon is fetched in this test: {url}"))
    }

    #[test]
    fn state_names_both_games_and_never_looks_for_them_itself() {
        let dir = tempfile::tempdir().unwrap();
        let (seen, looks) = (Arc::new(Mutex::new(Deadlock::new(false, true))), Arc::new(AtomicUsize::new(0)));
        let shared = shared_with_games(dir.path(), Box::new(sample_file), no_icons(), fake_games(&seen, &looks));
        // Known from the start, before the watcher's first look.
        assert_eq!(looks.load(Ordering::SeqCst), 1);
        let games = |shared: &Arc<Shared>| state(shared)["games"].clone();
        assert_eq!(games(&shared), json!({"lol": {"running": false}, "deadlock": {"running": false, "installed": true}}));
        // Deadlock starts. The page sees it after the watcher's next look.
        *seen.lock().unwrap() = Deadlock::new(true, true);
        assert_eq!(games(&shared)["deadlock"]["running"], false);
        tick(&shared);
        assert_eq!(games(&shared), json!({"lol": {"running": false}, "deadlock": {"running": true, "installed": true}}));
        // The League client appears too: both, side by side. (What listens
        // behind this lockfile hangs up at once, so the client counts as
        // starting. With nothing listening at all, Windows takes two
        // seconds to say so, for each of the reads below.)
        client_opens_and_hangs_up(dir.path());
        tick(&shared);
        let state_now = state(&shared);
        assert_eq!(state_now["client"], "starting");
        assert_eq!(state_now["games"], json!({"lol": {"running": true}, "deadlock": {"running": true, "installed": true}}));
        // What was there before is still there.
        assert_eq!(state_now["auto"], json!({"on": false, "last": null}));
        // However often the page updates, only the watcher looks.
        for _ in 0..20 {
            state(&shared);
        }
        assert_eq!(looks.load(Ordering::SeqCst), 3);
        // Both close.
        *seen.lock().unwrap() = Deadlock::new(false, true);
        std::fs::remove_file(dir.path().join("lockfile")).unwrap();
        tick(&shared);
        assert_eq!(games(&shared), json!({"lol": {"running": false}, "deadlock": {"running": false, "installed": true}}));
        for _ in 0..20 {
            answer(Route::State, true, &Value::Null, &shared);
        }
        assert_eq!(looks.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn a_game_already_running_at_start_does_not_count_as_just_started() {
        let dir = tempfile::tempdir().unwrap();
        let (seen, looks) = (Arc::new(Mutex::new(Deadlock::new(true, true))), Arc::new(AtomicUsize::new(0)));
        let shared = shared_with_games(dir.path(), Box::new(sample_file), no_icons(), fake_games(&seen, &looks));
        let mut app = locked(&shared.app);
        assert!(app.deadlock.running);
        assert!(!app.note_games(false, Deadlock::new(true, true), true, None));
    }

    #[test]
    fn connection_is_kept_only_while_the_lockfile_is_unchanged() {
        assert_eq!(reuse(Some((4000, "a")), Some((4000, "a"))), Reuse::Keep);
        assert_eq!(reuse(Some((4000, "a")), Some((4001, "a"))), Reuse::Replace);
        assert_eq!(reuse(Some((4000, "a")), Some((4000, "b"))), Reuse::Replace);
        assert_eq!(reuse(None, Some((4000, "a"))), Reuse::Replace);
        assert_eq!(reuse(Some((4000, "a")), None), Reuse::Drop);
        assert_eq!(reuse(None, None), Reuse::Drop);
    }

    #[test]
    fn refresh_follows_the_lockfile() {
        let lock = |port: u16, token: &str| Some(Lock { port, token: token.to_string() });
        let mut conn = None;
        assert!(refresh(&mut conn, lock(4000, "a")));
        assert_eq!(conn.as_ref().map(|c| c.port), Some(4000));
        assert!(!refresh(&mut conn, lock(4000, "a")));
        assert_eq!(conn.as_ref().map(|c| (c.port, c.token.as_str())), Some((4000, "a")));
        // The client restarted: new port and token.
        assert!(refresh(&mut conn, lock(4001, "b")));
        assert_eq!(conn.as_ref().map(|c| (c.port, c.token.as_str())), Some((4001, "b")));
        // The client closed.
        assert!(refresh(&mut conn, None));
        assert!(conn.is_none());
        assert!(!refresh(&mut conn, None));
    }

    #[test]
    fn rune_data_is_loaded_when_missing_or_a_day_old() {
        let (hour, never) = (Duration::from_secs(3600), None);
        assert!(load_due(false, None, never));
        assert!(!load_due(false, Some(hour), never));
        assert!(!load_due(false, Some(hour * 24 - Duration::from_secs(1)), never));
        assert!(load_due(false, Some(hour * 24), never));
        // One load at a time.
        assert!(!load_due(true, None, never));
        assert!(!load_due(true, Some(hour * 48), never));
        // After a failure, wait a minute before the next try.
        assert!(!load_due(false, None, Some(Duration::from_secs(59))));
        assert!(load_due(false, None, Some(Duration::from_secs(60))));
        assert!(!load_due(false, Some(hour * 48), Some(Duration::from_secs(5))));
    }

    /// A window for tests: the "client" is a lockfile in `dir` (nothing
    /// listens there, and with auto-apply off nothing is asked of it), rune
    /// data comes from `fetch`.
    fn shared_with_icons(dir: &Path, fetch: Fetch, fetch_image: FetchImage) -> Arc<Shared> {
        shared_with_games(dir, fetch, fetch_image, Box::new(Deadlock::default))
    }

    /// The same, with a fake in place of the look for Deadlock.
    fn shared_with_games(dir: &Path, fetch: Fetch, fetch_image: FetchImage, probe: Probe) -> Arc<Shared> {
        shared_with_owner(dir, fetch, fetch_image, probe, Box::new(|| false))
    }

    /// The same, with a fake in place of "is the lockfile's client gone".
    fn shared_with_owner(dir: &Path, fetch: Fetch, fetch_image: FetchImage, probe: Probe, owner_gone: OwnerGone) -> Arc<Shared> {
        let settings = Settings {
            owner_gone,
            league_dir: dir.to_str().map(str::to_string),
            auto_apply: false,
            open_allowed: false,
            open_with_game: Some(false),
            port: PORT,
            cache_dir: dir.join("cache"),
            probe,
            fetch,
            fetch_image,
        };
        Arc::new(Shared::new(settings, false))
    }

    fn shared(dir: &Path, fetch: Fetch) -> Arc<Shared> {
        shared_with_icons(dir, fetch, no_icons())
    }

    fn text(reply: &Reply) -> &str {
        std::str::from_utf8(&reply.body).unwrap()
    }

    /// An icon fetch that counts the addresses it is asked for and gives
    /// the same answer every time.
    fn icons(asked: &Arc<Mutex<Vec<String>>>, answer: Result<(u16, Vec<u8>), String>) -> FetchImage {
        let asked = asked.clone();
        Box::new(move |url| {
            asked.lock().unwrap().push(url.to_string());
            answer.clone()
        })
    }

    fn planned(shared: &Arc<Shared>, path: &str) -> Plan {
        let found = route(&from_page(&Method::Get, path));
        plan(found, path, "", &Value::Null, shared)
    }

    fn ready(plan: Plan) -> Reply {
        match plan {
            Plan::Ready(reply) => reply,
            Plan::Slow(slow) => panic!("expected an answer at once, got {slow:?}"),
        }
    }

    fn slow(plan: Plan) -> Slow {
        match plan {
            Plan::Slow(slow) => slow,
            Plan::Ready(reply) => panic!("expected slow work, got {}", reply.status),
        }
    }

    const PNG: &[u8] = images::tests::PNG;
    const CHAMPION_URL: &str = "https://raw.communitydragon.org/latest/plugins/rcp-be-lol-game-data/global/default/v1/champion-icons/266.png";

    #[test]
    fn an_icon_is_fetched_once_off_the_worker_and_then_served_from_disk() {
        let dir = tempfile::tempdir().unwrap();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let shared = shared_with_icons(dir.path(), Box::new(sample_file), icons(&asked, Ok((200, PNG.to_vec()))));
        // Not on disk: the worker only plans the fetch, it does not make it.
        let work = slow(planned(&shared, "/img/lol/champion/266"));
        assert_eq!(work, Slow::Icon { icon: Icon::Champion(266), url: CHAMPION_URL.to_string() });
        assert!(asked.lock().unwrap().is_empty());
        let reply = run_slow(work, &shared);
        assert_eq!((reply.status, &*reply.content_type, reply.cache, &reply.body[..]), (200, "image/png", KEEP_A_WEEK, PNG));
        assert!(dir.path().join("cache/img/lol/champion/266.img").is_file());
        // From now on: at once, from disk, no fetch.
        for _ in 0..3 {
            let reply = ready(planned(&shared, "/img/lol/champion/266"));
            assert_eq!((reply.status, &*reply.content_type, reply.cache, &reply.body[..]), (200, "image/png", KEEP_A_WEEK, PNG));
        }
        assert_eq!(*asked.lock().unwrap(), vec![CHAMPION_URL.to_string()]);
        // Rank crests work the same way, with the client closed and no rune data.
        let work = slow(planned(&shared, "/img/lol/rank/gold"));
        assert!(matches!(&work, Slow::Icon { icon: Icon::Rank("gold"), url } if url.ends_with("/ranked-mini-crests/gold.png")));
        assert_eq!(run_slow(work, &shared).status, 200);
        assert_eq!(ready(planned(&shared, "/img/lol/rank/gold")).status, 200);
        assert_eq!(asked.lock().unwrap().len(), 2);
    }

    #[test]
    fn an_icon_that_cannot_be_had_is_a_404_and_is_not_asked_for_again_soon() {
        for (answer, wait) in [
            (Ok((404, b"<html>not found</html>".to_vec())), ICON_RETRY_AFTER_REFUSAL),
            (Ok((200, b"<html>busy</html>".to_vec())), ICON_RETRY_AFTER_REFUSAL),
            (Err("offline".to_string()), ICON_RETRY_AFTER_NO_ANSWER),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let asked = Arc::new(Mutex::new(Vec::new()));
            let shared = shared_with_icons(dir.path(), Box::new(sample_file), icons(&asked, answer));
            let reply = run_slow(slow(planned(&shared, "/img/lol/champion/266")), &shared);
            assert_eq!((reply.status, reply.cache), (404, NO_STORE));
            // Nothing was kept, and the next asks are answered without the network.
            assert!(!dir.path().join("cache/img/lol/champion/266.img").exists());
            for _ in 0..3 {
                assert_eq!(ready(planned(&shared, "/img/lol/champion/266")).status, 404);
            }
            assert_eq!(asked.lock().unwrap().len(), 1);
            // Another icon is not held back by this one.
            slow(planned(&shared, "/img/lol/champion/1"));
            // Once the wait is over it is tried again.
            let until = locked(&shared.app).icon_failures["lol/champion/266.img"];
            let left = until.saturating_duration_since(Instant::now());
            assert!(left <= wait && left > wait - Duration::from_secs(5), "{left:?}");
            locked(&shared.app).icon_failures.insert("lol/champion/266.img".to_string(), Instant::now());
            slow(planned(&shared, "/img/lol/champion/266"));
            assert!(locked(&shared.app).icon_failures.is_empty());
        }
    }

    #[test]
    fn the_list_of_failed_icons_stays_small() {
        let dir = tempfile::tempdir().unwrap();
        let shared = shared(dir.path(), Box::new(sample_file));
        for id in 0..(MAX_ICON_FAILURES as u32 * 2 + 10) {
            note_icon_failure(&shared, &Icon::Champion(id), Miss::NotAPicture);
            assert!(locked(&shared.app).icon_failures.len() <= MAX_ICON_FAILURES);
        }
        assert!(icon_failed_recently(&shared, &Icon::Champion(MAX_ICON_FAILURES as u32 * 2 + 9)));
    }

    #[test]
    fn rune_and_spell_icons_need_rune_data_and_are_a_quick_404_without_it() {
        let dir = tempfile::tempdir().unwrap();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let shared = shared_with_icons(dir.path(), Box::new(sample_file), icons(&asked, Ok((200, PNG.to_vec()))));
        let paths = ["/img/lol/perk/8010", "/img/lol/style/8000", "/img/lol/spell/4"];
        // Client closed, nothing loaded: 404 at once, nothing remembered, no network.
        for path in paths {
            assert_eq!(ready(planned(&shared, path)).status, 404, "{path}");
        }
        assert!(locked(&shared.app).icon_failures.is_empty());
        // The client opens and the rune data loads: the same asks now work.
        client_opens(dir.path());
        tick(&shared);
        wait_until("rune data is ready", || is_ready(&shared));
        let base = "https://raw.communitydragon.org/latest/plugins/rcp-be-lol-game-data/global/default/";
        let tails = ["v1/perk-images/styles/precision/conqueror/conqueror.png", "v1/perk-images/styles/7201_precision.png", "data/spells/icons2d/summoner_flash.png"];
        for (path, tail) in paths.iter().zip(tails) {
            let work = slow(planned(&shared, path));
            assert!(matches!(&work, Slow::Icon { url, .. } if *url == format!("{base}{tail}")), "{work:?}");
            assert_eq!(run_slow(work, &shared).status, 200);
        }
        // An id the data does not have, one without a path, and one whose
        // path is not a plain path below the assets folder: 404, no network.
        for path in ["/img/lol/perk/1", "/img/lol/perk/8473", "/img/lol/style/8400", "/img/lol/spell/14", "/img/lol/spell/8010"] {
            assert_eq!(ready(planned(&shared, path)).status, 404, "{path}");
        }
        assert_eq!(asked.lock().unwrap().len(), 3);
        // The client closes and the rune data goes: what is on disk still serves.
        std::fs::remove_file(dir.path().join("lockfile")).unwrap();
        tick(&shared);
        assert!(!is_ready(&shared));
        for path in paths {
            assert_eq!(ready(planned(&shared, path)).status, 200, "{path}");
        }
        assert_eq!(asked.lock().unwrap().len(), 3);
    }

    #[test]
    fn no_lock_is_held_and_state_still_answers_while_an_icon_is_fetched() {
        let dir = tempfile::tempdir().unwrap();
        let (entered, release) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (inside, gate) = (entered.clone(), release.clone());
        let shared = shared_with_icons(
            dir.path(),
            Box::new(sample_file),
            Box::new(move |_| {
                inside.store(true, Ordering::SeqCst);
                while !gate.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Ok((200, PNG.to_vec()))
            }),
        );
        let work = slow(planned(&shared, "/img/lol/champion/266"));
        let theirs = shared.clone();
        let fetching = std::thread::spawn(move || run_slow(work, &theirs).status);
        wait_until("the fetch is under way", || entered.load(Ordering::SeqCst));
        // The fetch is stuck. Every lock is free, and the page gets its answers.
        assert!(shared.app.try_lock().is_ok() && shared.auto.try_lock().is_ok() && shared.scout.try_lock().is_ok());
        let start = Instant::now();
        assert_eq!(ready(planned(&shared, "/api/state")).status, 200);
        assert_eq!(ready(planned(&shared, "/api/scout")).status, 200);
        assert_eq!(ready(planned(&shared, "/img/lol/perk/8010")).status, 404);
        assert!(start.elapsed() < Duration::from_secs(2));
        release.store(true, Ordering::SeqCst);
        assert_eq!(fetching.join().unwrap(), 200);
    }

    #[test]
    fn deadlock_requests_are_always_planned_as_slow_work() {
        let dir = tempfile::tempdir().unwrap();
        let shared = shared(dir.path(), Box::new(sample_file));
        assert_eq!(slow(planned(&shared, "/img/dl/hero/13")), Slow::DeadlockImage { kind: "hero".to_string(), id: "13".to_string() });
        // The query goes through as it was sent.
        let found = route(&from_page(&Method::Get, "/api/dl/heroes"));
        let work = slow(plan(found, "/api/dl/heroes", "rank=gold&patch=1", &Value::Null, &shared));
        assert_eq!(work, Slow::DeadlockApi { path: "/api/dl/heroes".to_string(), query: "rank=gold&patch=1".to_string() });
        // An absurd query is refused before the Deadlock side sees it.
        let long = "q".repeat(MAX_DEADLOCK_QUERY + 1);
        assert_eq!(ready(plan(found, "/api/dl/heroes", &long, &Value::Null, &shared)).status, 404);
    }

    #[test]
    fn only_so_many_slow_answers_run_at_once() {
        let places = AtomicUsize::new(0);
        for _ in 0..MAX_SLOW {
            assert!(take_slow_place(&places));
        }
        assert!(!take_slow_place(&places));
        assert!(!take_slow_place(&places));
        assert_eq!(places.load(Ordering::SeqCst), MAX_SLOW);
        places.fetch_sub(1, Ordering::SeqCst);
        assert!(take_slow_place(&places));
    }

    #[test]
    fn a_slow_answer_is_handed_off_and_gives_its_place_back() {
        let dir = tempfile::tempdir().unwrap();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let shared = shared_with_icons(dir.path(), Box::new(sample_file), icons(&asked, Ok((200, PNG.to_vec()))));
        let request = || -> Request { tiny_http::TestRequest::new().with_path("/img/lol/champion/266").into() };
        hand_off(request(), slow(planned(&shared, "/img/lol/champion/266")), &shared);
        wait_until("the icon is on disk and the place is free", || {
            dir.path().join("cache/img/lol/champion/266.img").is_file() && shared.slow.load(Ordering::SeqCst) == 0
        });
        // With every place taken nothing is fetched: the answer is "busy".
        shared.slow.store(MAX_SLOW, Ordering::SeqCst);
        hand_off(request(), Slow::Icon { icon: Icon::Champion(1), url: CHAMPION_URL.to_string() }, &shared);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!((shared.slow.load(Ordering::SeqCst), asked.lock().unwrap().len()), (MAX_SLOW, 1));
    }

    /// A client that counts what it is asked and can be held up. It
    /// refuses every write: reading your record never makes one.
    struct CountingClient {
        asked: Mutex<Vec<String>>,
        hold: AtomicBool,
        /// False: the match list does not come.
        games: AtomicBool,
    }

    impl CountingClient {
        fn new() -> Arc<CountingClient> {
            Arc::new(CountingClient { asked: Mutex::new(Vec::new()), hold: AtomicBool::new(false), games: AtomicBool::new(true) })
        }
        fn asked(&self) -> usize {
            self.asked.lock().unwrap().len()
        }
    }

    impl Lcu for CountingClient {
        fn get(&self, path: &str) -> Result<(u16, String), String> {
            self.asked.lock().unwrap().push(path.to_string());
            while self.hold.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            let body = if path == "/lol-summoner/v1/current-summoner" {
                r#"{"puuid":"me-1"}"#
            } else if path == "/lol-match-history/v1/games/9001" {
                r#"{"participants":[{"participantId":1,"teamId":100,"championId":266,"stats":{"win":true,"kills":3,"goldEarned":9000}},{"participantId":2,"teamId":200,"championId":1,"stats":{"win":false,"kills":1,"goldEarned":7000}}],"participantIdentities":[{"participantId":1,"player":{"puuid":"me-1","gameName":"Me","tagLine":"NA1"}},{"participantId":2,"player":{"puuid":"other-2","gameName":"Them","tagLine":"EUW"}}]}"#
            } else if path == "/lol-match-history/v1/games/9002" {
                return Ok((404, "{}".to_string()));
            } else if path.starts_with("/lol-match-history/") && self.games.load(Ordering::SeqCst) {
                r#"{"games":{"games":[{"participants":[{"championId":266,"stats":{"win":true}}]},{"participants":[{"championId":1,"stats":{"win":false}}]}]}}"#
            } else if path.starts_with("/lol-champion-mastery/") {
                r#"[{"championId":266,"championLevel":7,"championPoints":123456}]"#
            } else {
                return Ok((404, "{}".to_string()));
            };
            Ok((200, body.to_string()))
        }
        fn post(&self, path: &str, _: &str) -> Result<(u16, String), String> {
            panic!("reading your record never writes: POST {path}")
        }
        fn put(&self, path: &str, _: &str) -> Result<(u16, String), String> {
            panic!("reading your record never writes: PUT {path}")
        }
        fn patch(&self, path: &str, _: &str) -> Result<(u16, String), String> {
            panic!("reading your record never writes: PATCH {path}")
        }
    }

    fn mine_is_read(shared: &Shared) -> bool {
        let app = locked(&shared.app);
        !app.mine.loading && (app.mine.loaded.is_some() || app.mine.failed.is_some())
    }

    #[test]
    fn your_record_is_read_once_per_champion_select_and_never_waited_for() {
        let dir = tempfile::tempdir().unwrap();
        let shared = shared(dir.path(), Box::new(sample_file));
        let client = CountingClient::new();
        client.hold.store(true, Ordering::SeqCst);
        // The first asks answer at once with nothing, while the read is stuck.
        let start = Instant::now();
        for _ in 0..5 {
            assert_eq!(your_record(&shared, &client, 266), None);
        }
        assert!(start.elapsed() < Duration::from_secs(2));
        wait_until("the read is under way", || client.asked() == 1);
        // No lock is held while the client is asked.
        assert!(shared.app.try_lock().is_ok() && shared.auto.try_lock().is_ok() && shared.scout.try_lock().is_ok());
        client.hold.store(false, Ordering::SeqCst);
        wait_until("the read is done", || mine_is_read(&shared));
        assert_eq!(client.asked(), 3);
        // From now on every update, for any champion, is answered from memory.
        for _ in 0..50 {
            assert_eq!(your_record(&shared, &client, 266), Some(json!({"games": 1, "wins": 1, "losses": 0, "mastery_level": 7, "mastery_points": 123456})));
            assert_eq!(your_record(&shared, &client, 1), Some(json!({"games": 1, "wins": 0, "losses": 1})));
            assert_eq!(your_record(&shared, &client, 103), Some(json!({"games": 0, "wins": 0, "losses": 0})));
        }
        assert_eq!(client.asked(), 3);
        // Champion select ends; the next one reads again, once.
        locked(&shared.app).mine.forget();
        assert_eq!(your_record(&shared, &client, 266), None);
        wait_until("the second read is done", || mine_is_read(&shared));
        assert!(your_record(&shared, &client, 266).is_some());
        assert_eq!(client.asked(), 6);
    }

    #[test]
    fn your_record_is_left_out_when_it_cannot_be_read_and_tried_again_later() {
        let dir = tempfile::tempdir().unwrap();
        let shared = shared(dir.path(), Box::new(sample_file));
        let client = CountingClient::new();
        client.games.store(false, Ordering::SeqCst);
        assert_eq!(your_record(&shared, &client, 266), None);
        wait_until("the read has failed", || mine_is_read(&shared));
        // Not asked again at once, however often the page updates.
        let asked = client.asked();
        for _ in 0..20 {
            assert_eq!(your_record(&shared, &client, 266), None);
        }
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(client.asked(), asked);
        // After the wait it is tried again, and now the games come.
        client.games.store(true, Ordering::SeqCst);
        if let Some(at) = locked(&shared.app).mine.failed.as_mut() {
            *at -= MINE_RETRY;
        }
        assert_eq!(your_record(&shared, &client, 266), None);
        wait_until("the read is done", || locked(&shared.app).mine.loaded.is_some());
        assert_eq!(your_record(&shared, &client, 266).unwrap()["games"], 1);
    }

    #[test]
    fn a_record_read_for_an_earlier_champion_select_is_not_kept() {
        let now = Instant::now();
        let mine = || scout::mine(&*CountingClient::new());
        let mut cache = MineCache::default();
        assert!(matches!(cache.ask(now), (None, true)));
        // One read at a time.
        assert!(matches!(cache.ask(now), (None, false)));
        // Champion select ended while the read was under way: its result is dropped.
        let old = cache.epoch;
        cache.forget();
        cache.finish(old, mine(), now);
        assert!(cache.loaded.is_none() && !cache.loading);
        // The next one starts its own read and keeps it.
        assert!(matches!(cache.ask(now), (None, true)));
        cache.finish(cache.epoch, mine(), now);
        assert!(matches!(cache.ask(now), (Some(_), false)));
        assert!(matches!(cache.ask(now + MINE_KEEP - Duration::from_secs(1)), (Some(_), false)));
        // A copy older than any champion select lasts is read again.
        assert!(matches!(cache.ask(now + MINE_KEEP), (None, true)));
        // Forgetting an empty cache changes nothing.
        let mut empty = MineCache::default();
        empty.forget();
        assert_eq!(empty.epoch, 0);
    }

    #[test]
    fn the_record_goes_when_the_client_closes_or_changes() {
        let dir = tempfile::tempdir().unwrap();
        client_opens(dir.path());
        let shared = shared(dir.path(), Box::new(sample_file));
        tick(&shared);
        let client = CountingClient::new();
        assert_eq!(your_record(&shared, &client, 266), None);
        wait_until("the read is done", || mine_is_read(&shared));
        assert!(your_record(&shared, &client, 266).is_some());
        std::fs::remove_file(dir.path().join("lockfile")).unwrap();
        tick(&shared);
        let app = locked(&shared.app);
        assert!(app.mine.loaded.is_none() && !app.mine.loading && app.mine.epoch == 1);
    }

    #[test]
    fn unused_memory_is_handed_back_once_after_things_go_quiet() {
        let after = SETTLE_AFTER.as_millis() as u64;
        // Nothing happened since the last time: nothing to do.
        assert!(!settle_due(0, 1_000_000));
        assert!(!settle_due(5_000, 5_000 + after - 1));
        assert!(settle_due(5_000, 5_000 + after));
        assert!(!settle_due(5_000, 4_000), "a clock that went backwards");
        // The call itself is harmless at any time.
        release_unused_memory();
    }

    fn client_opens(dir: &Path) {
        std::fs::write(dir.join("lockfile"), "LeagueClient:9:4000:pw:https").unwrap();
    }

    /// A lockfile that names a port where every connection is accepted and
    /// closed at once: a client that is there and says nothing, quickly.
    fn client_opens_and_hangs_up(dir: &Path) {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || listener.incoming().for_each(drop));
        std::fs::write(dir.join("lockfile"), format!("LeagueClient:9:{port}:pw:https")).unwrap();
    }

    fn sample_file(file: &str) -> Result<String, String> {
        let i = statics::FILES.iter().position(|f| *f == file).ok_or("unknown file")?;
        Ok(statics::tests::sample_texts()[i].clone())
    }

    fn wait_until(what: &str, done: impl Fn() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(10), "timed out waiting until {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn is_ready(shared: &Shared) -> bool {
        matches!(statics_now(shared), Loaded::Ready(_))
    }

    #[test]
    fn nothing_is_loaded_while_the_client_is_closed() {
        let dir = tempfile::tempdir().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let shared = shared(dir.path(), Box::new(move |file| {
            seen.fetch_add(1, Ordering::SeqCst);
            sample_file(file)
        }));
        tick(&shared);
        assert_eq!(state(&shared)["client"], "closed");
        assert_eq!(scout_step(&shared), json!({"active": false}));
        std::thread::sleep(Duration::from_millis(50));
        let app = locked(&shared.app);
        assert!(!app.statics.loading && app.statics.loaded.is_none());
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn rune_data_loads_in_the_background_when_the_client_appears() {
        let dir = tempfile::tempdir().unwrap();
        client_opens(dir.path());
        let release = Arc::new(AtomicBool::new(false));
        let gate = release.clone();
        let shared = shared(dir.path(), Box::new(move |file| {
            while !gate.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            sample_file(file)
        }));

        // The watcher's look returns at once although the fetch is stuck.
        let start = Instant::now();
        tick(&shared);
        tick(&shared);
        assert!(start.elapsed() < Duration::from_secs(2));
        // Meanwhile nothing waits: the lock is free and the answer is "still loading".
        assert!(shared.app.try_lock().is_ok());
        assert_eq!(statics_result(&shared).err().as_deref(), Some(STILL_LOADING));
        assert_eq!(apply(&shared, &json!({"index": 0})).unwrap_err(), STILL_LOADING);
        assert_eq!(lookup(&shared, &json!({"id": "A#B"})).unwrap_err(), NAMES_LOADING);
        assert_eq!(scout_step(&shared), json!({"active": false}));

        release.store(true, Ordering::SeqCst);
        wait_until("rune data is ready", || is_ready(&shared));
        assert!(!locked(&shared.app).statics.loading);

        // The client closes: the copy in memory goes too.
        let before = locked(&shared.app).generation;
        std::fs::remove_file(dir.path().join("lockfile")).unwrap();
        tick(&shared);
        let app = locked(&shared.app);
        assert!(app.statics.loaded.is_none() && app.conn.is_none());
        assert_eq!(app.generation, before + 1);
    }

    #[test]
    fn day_old_rune_data_is_replaced_in_the_background() {
        let dir = tempfile::tempdir().unwrap();
        client_opens(dir.path());
        let release = Arc::new(AtomicBool::new(true));
        let gate = release.clone();
        let shared = shared(dir.path(), Box::new(move |file| {
            while !gate.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            sample_file(file)
        }));
        tick(&shared);
        wait_until("rune data is ready", || is_ready(&shared));
        let first = statics_result(&shared).unwrap();

        // Fresh: another look starts nothing.
        tick(&shared);
        assert!(!locked(&shared.app).statics.loading);

        // A day later (and the files on disk are a day old too).
        release.store(false, Ordering::SeqCst);
        let old = SystemTime::now() - REFRESH_AFTER - Duration::from_secs(1);
        if let Some((_, at)) = locked(&shared.app).statics.loaded.as_mut() {
            *at = old;
        }
        std::fs::remove_dir_all(dir.path().join("cache")).unwrap();
        tick(&shared);
        assert!(locked(&shared.app).statics.loading);
        // The old copy keeps serving until the new one is there.
        assert!(Arc::ptr_eq(&first, &statics_result(&shared).unwrap()));
        release.store(true, Ordering::SeqCst);
        wait_until("the new copy is in", || !Arc::ptr_eq(&first, &statics_result(&shared).unwrap()));
        let app = locked(&shared.app);
        assert!(!app.statics.loading && app.statics.loaded.as_ref().is_some_and(|(_, at)| *at > old));
    }

    #[test]
    fn a_failed_load_is_reported_and_keeps_the_old_copy() {
        let mut cache = StaticsCache::default();
        assert!(matches!(cache.now(), Loaded::Loading));
        cache.loading = true;
        cache.finish(Err("no network".to_string()), true, SystemTime::now());
        assert!(matches!(cache.now(), Loaded::Failed(why) if why == "no network"));
        assert!(!cache.loading && !cache.due(SystemTime::now()));

        let then = SystemTime::now() - REFRESH_AFTER * 2;
        cache.finish(Ok(statics::tests::sample()), true, then);
        assert!(matches!(cache.now(), Loaded::Ready(_)));
        assert!(cache.due(SystemTime::now()));
        cache.finish(Err("no network".to_string()), true, SystemTime::now());
        assert!(matches!(cache.now(), Loaded::Ready(_)));
        assert!(!cache.due(SystemTime::now()));

        // A load that ends after the client closed is not kept.
        let mut cache = StaticsCache::default();
        cache.finish(Ok(statics::tests::sample()), false, SystemTime::now());
        assert!(cache.loaded.is_none());
    }

    #[test]
    fn requests_with_the_client_closed_say_so() {
        let dir = tempfile::tempdir().unwrap();
        let shared = shared(dir.path(), Box::new(sample_file));
        let reply = answer(Route::State, true, &Value::Null, &shared);
        let state: Value = serde_json::from_str(text(&reply)).unwrap();
        assert_eq!((reply.status, &state["client"], &state["auto"]["on"]), (200, &json!("closed"), &json!(false)));
        let reply = answer(Route::Apply, true, &json!({"index": 0, "champion": "Aatrox"}), &shared);
        assert_eq!((reply.status, text(&reply).contains(CLIENT_CLOSED)), (409, true));
        let reply = answer(Route::Lookup, true, &json!({"id": "A#B"}), &shared);
        assert_eq!((reply.status, text(&reply).contains(CLIENT_CLOSED)), (409, true));
        // Untrusted bodies: a missing, negative or absurd index is a plain refusal.
        for body in [Value::Null, json!({}), json!({"index": -1}), json!({"index": "0"}), json!([0])] {
            let reply = answer(Route::Apply, true, &body, &shared);
            assert_eq!((reply.status, text(&reply).contains("Which rune page?")), (409, true), "{body}");
        }
        assert_eq!(answer(Route::Refused, true, &Value::Null, &shared).status, 403);
        assert_eq!(answer(Route::Refused, false, &Value::Null, &shared).status, 403);
        assert_eq!(answer(Route::NotFound, false, &Value::Null, &shared).status, 404);
        assert_eq!(answer(Route::Page, false, &Value::Null, &shared).status, 200);
    }

    #[test]
    fn a_poisoned_lock_is_still_usable() {
        let dir = tempfile::tempdir().unwrap();
        let shared = shared(dir.path(), Box::new(sample_file));
        for _ in 0..2 {
            let theirs = shared.clone();
            let _ = std::thread::spawn(move || {
                let _app = locked(&theirs.app);
                let _scout = locked(&theirs.scout);
                let _auto = locked(&theirs.auto);
                panic!("on purpose, in a test");
            })
            .join();
        }
        assert!(shared.app.is_poisoned() && shared.scout.is_poisoned() && shared.auto.is_poisoned());
        tick(&shared);
        assert_eq!(state(&shared)["client"], "closed");
        assert_eq!(scout_step(&shared), json!({"active": false}));
        assert!(try_locked(&shared.scout).is_some());
    }
}

#[cfg(test)]
mod window_tests {
    use super::*;

    #[test]
    fn a_page_that_asked_recently_counts_as_open() {
        let ten = Duration::from_secs(10);
        assert!(!seen_within(0, 5_000, ten), "never asked");
        assert!(seen_within(1_000, 5_000, ten));
        assert!(seen_within(1_000, 11_000, ten));
        assert!(!seen_within(1_000, 11_001, ten));
    }
}
