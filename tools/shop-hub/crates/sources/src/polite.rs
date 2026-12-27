//! The polite fetcher. Every request shop-hub makes to a store goes through [`Polite`].
//!
//! Manners, all enforced here (see docs/DESIGN.md, "Hard rules"):
//! - robots.txt first (RFC 9309, token `shop-hub`, else `*`), cached at most 24 h through
//!   [`HostState`] per host name. A 4xx robots.txt means "no rules"; a 5xx, a network failure or
//!   a redirect that can't be followed means "everything disallowed", so nothing else is requested.
//! - Pauses and spacing are per **site** ([`site_key`]: the host without a leading `www.`, plus
//!   any port), so `www.shop.example` and `shop.example` share one pause and one 5 s clock.
//! - At least 5 s between requests to one site, one at a time (more when robots.txt asks with
//!   crawl-delay; above 60 s the read stops). Each request takes its time slot atomically through
//!   [`HostState::reserve`], and requests to one site from this process are made one at a time
//!   (a lock per site), so window workers and `shop check` runs keep the spacing between them.
//!   No wait is ever longer than 60 s: when the site's next free slot is further away (a long
//!   crawl-delay while another shop-hub process reads the same site), the read stops without a
//!   request and without an alert ([`Stop::SiteBusy`]) and the next check reads it. A slot is
//!   never squeezed in closer than the spacing. The one exception is Shopify's Global Catalog
//!   API, documented at 5 requests per second, which gets 200 ms.
//! - A 429 is waited out once (Retry-After, at most 120 s), then asked once more; a second 429
//!   stops. A site's last slow-down is remembered in [`HostState`] (`retry_not_before_ms`), so a
//!   429 within a day after an earlier one stops at once, whichever run or window meets it.
//!   Any Retry-After is remembered (at most a day).
//! - A bot check, CAPTCHA, challenge page or Shopify 430 stops at once, and the site is left
//!   alone for 24 h. So is a plain refusal of a product page (401, 403, 451). On a product API
//!   route ([`Polite::get_api`]: Shopify `.js`, WooCommerce Store API) a plain 401/403 only
//!   means the route is closed: the caller reads the public page instead. Nothing here tries
//!   to get around a "no": one honest User-Agent, no browser headers, no cookies, no proxies, no
//!   headless browser, no retry.
//! - Same-site redirects are followed for product reads (at most 3, never https to http, never to
//!   another site). robots.txt redirects follow RFC 9309 (up to 5, same site).
//! - Hard guards: never a catalog listing (`products.json`), cart, checkout, account or orders
//!   path, and POST only to a UCP endpoint (`/api/ucp/mcp`).

use crate::http::Web;
use crate::stop::Stop;
use gift_check_core::robots::{Robots, PARSE_LIMIT};
use gift_check_fetch::{detect_challenge, retry_after_secs, Clock, Response};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use url::Url;

/// At least this long between two requests to one site.
pub const MIN_GAP_MS: u64 = 5_000;
/// Shopify's Global Catalog allows 5 requests per second per client; one at a time, 200 ms apart.
pub const CATALOG_GAP_MS: u64 = 200;
pub const GLOBAL_CATALOG_HOST: &str = "catalog.shopify.com";
/// A robots.txt crawl-delay above this stops the read. Also the longest wait for a time slot.
pub const MAX_CRAWL_DELAY_MS: u64 = 60_000;
/// The longest Retry-After waited out in a run.
pub const RETRY_CAP_S: u64 = 120;
/// Used when a 429 carries no usable Retry-After.
pub const DEFAULT_RETRY_S: u64 = 60;
/// A Retry-After kept for later runs is capped at a day.
pub const MAX_REMEMBERED_WAIT_S: u64 = 86_400;
/// A 429 this soon after the end of a site's last slow-down (429 or 503 Retry-After) stops.
pub const REPEAT_429_WINDOW_MS: u64 = 24 * 3_600_000;
/// robots.txt is re-read after this long (RFC 9309: at most 24 h).
pub const ROBOTS_TTL_MS: u64 = 24 * 3_600_000;
/// After a bot check or a refusal (401, 403, 451) the site is left alone this long.
pub const BOT_CHECK_COOLDOWN_MS: u64 = 24 * 3_600_000;
/// Same-site redirects followed for a product read.
pub const MAX_PRODUCT_REDIRECTS: u8 = 3;
/// robots.txt redirects followed (RFC 9309 asks for at least five).
pub const MAX_ROBOTS_REDIRECTS: usize = 5;

/// What shop-hub remembers about one site (pauses and spacing) or one host name (robots.txt)
/// between runs. Serializable so a database can keep it as one JSON value per key.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostRecord {
    /// The time slot of the last request to this site (Unix ms). It may be a few seconds ahead
    /// of now while a reserved request waits for its turn.
    #[serde(default)]
    pub last_request_ms: Option<u64>,
    /// The spacing in force for this site (5 s, or robots.txt's crawl-delay when longer).
    #[serde(default)]
    pub gap_ms: Option<u64>,
    /// Don't ask before this time (a remembered Retry-After, at most a day ahead). Kept after it
    /// passes, as the end of the site's last slow-down: a 429 within a day of it stops at once.
    #[serde(default)]
    pub retry_not_before_ms: Option<u64>,
    /// A bot check or a refusal was met: the site is left alone until this time.
    #[serde(default)]
    pub blocked_until_ms: Option<u64>,
    #[serde(default)]
    pub blocked_why: Option<String>,
    /// The last robots.txt read (kept on the host name's own record).
    #[serde(default)]
    pub robots: Option<RobotsCache>,
}

impl HostRecord {
    /// What a [`HostState::save`] of `given` over this stored record keeps. Times only move
    /// forward, so a save that started from an older copy never undoes a reservation or a pause
    /// another thread or process made meanwhile: the later last request, wait and pause win (the
    /// pause with its reason); robots.txt goes with its read time, the newer read winning; the
    /// spacing is the given one when it has one.
    pub fn merged(&self, given: &HostRecord) -> HostRecord {
        let (blocked_until_ms, blocked_why) = if given.blocked_until_ms >= self.blocked_until_ms {
            (given.blocked_until_ms, given.blocked_why.clone())
        } else {
            (self.blocked_until_ms, self.blocked_why.clone())
        };
        let robots = match (&self.robots, &given.robots) {
            (Some(s), Some(g)) if s.fetched_at_ms > g.fetched_at_ms => Some(s.clone()),
            (s, None) => s.clone(),
            (_, g) => g.clone(),
        };
        HostRecord {
            last_request_ms: self.last_request_ms.max(given.last_request_ms),
            gap_ms: given.gap_ms.or(self.gap_ms),
            retry_not_before_ms: self.retry_not_before_ms.max(given.retry_not_before_ms),
            blocked_until_ms,
            blocked_why,
            robots,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RobotsCache {
    pub fetched_at_ms: u64,
    /// The robots.txt text (its first 500 KiB). `None`: the host has no robots.txt (a 4xx), so
    /// everything is allowed.
    pub text: Option<String>,
}

/// The next time a request to a site may go out: `gap_ms` after the last reserved one and
/// never before now. A last time more than [`MAX_CRAWL_DELAY_MS`] ahead (a clock moved back, a
/// bad row: no slot that far ahead is ever stored) counts as "just now". `None` when the slot
/// would be more than [`MAX_CRAWL_DELAY_MS`] away: no read waits longer than a minute for its
/// turn, and no slot is moved closer than the gap to make it fit. Every [`HostState::reserve`]
/// follows this rule.
pub fn next_slot(last_ms: Option<u64>, gap_ms: u64, now_ms: u64) -> Option<u64> {
    let latest = now_ms.saturating_add(MAX_CRAWL_DELAY_MS);
    let slot = match last_ms {
        None => now_ms,
        Some(last) if last > latest => now_ms.saturating_add(gap_ms),
        Some(last) => last.saturating_add(gap_ms).max(now_ms),
    };
    (slot <= latest).then_some(slot)
}

/// Where manners are kept between runs. Keys are lower-case `host` or `host:port`: a site key
/// ([`site_key`]) for pauses and spacing, the exact host name for robots.txt. The CLI stage backs
/// this with shop_core's database; [`MemoryHostState`] is for tests and one-off runs.
pub trait HostState {
    /// The record for `key`, or a default one when nothing is known.
    fn load(&self, key: &str) -> Result<HostRecord, String>;
    /// Stores `record` for `key`, merged over what is stored the way [`HostRecord::merged`] says.
    fn save(&self, key: &str, record: &HostRecord) -> Result<(), String>;
    /// Takes the next request slot for the site `key` in one atomic step (no other thread or
    /// process can take the same one): the slot is [`next_slot`] of the stored last request,
    /// `gap_ms` and `now_ms`; it is stored as the last request with `gap_ms` as the spacing, and
    /// returned. The caller waits until the slot, then sends. `Ok(None)` when [`next_slot`] is
    /// `None` (more than a minute away): nothing is taken or changed, and the caller doesn't send.
    fn reserve(&self, key: &str, gap_ms: u64, now_ms: u64) -> Result<Option<u64>, String>;
}

/// Manners kept in memory only (lost when the program ends). Safe to share between threads.
#[derive(Debug, Default)]
pub struct MemoryHostState {
    map: Mutex<HashMap<String, HostRecord>>,
}

impl MemoryHostState {
    pub fn new() -> Self {
        Self::default()
    }

    fn map(&self) -> MutexGuard<'_, HashMap<String, HostRecord>> {
        self.map.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// What is kept for `key` (a default record when nothing is).
    pub fn record(&self, key: &str) -> HostRecord {
        self.map().get(key).cloned().unwrap_or_default()
    }
}

impl HostState for MemoryHostState {
    fn load(&self, key: &str) -> Result<HostRecord, String> {
        Ok(self.record(key))
    }
    fn save(&self, key: &str, record: &HostRecord) -> Result<(), String> {
        let mut map = self.map();
        let merged = map.get(key).cloned().unwrap_or_default().merged(record);
        map.insert(key.to_string(), merged);
        Ok(())
    }
    fn reserve(&self, key: &str, gap_ms: u64, now_ms: u64) -> Result<Option<u64>, String> {
        let mut map = self.map();
        let rec = map.entry(key.to_string()).or_default();
        let slot = next_slot(rec.last_request_ms, gap_ms, now_ms);
        if let Some(slot) = slot {
            rec.last_request_ms = Some(slot);
            rec.gap_ms = Some(gap_ms);
        }
        Ok(slot)
    }
}

/// Per-run choices. The defaults are the design's rules; a stricter setting is always allowed.
#[derive(Debug, Clone, PartialEq)]
pub struct Manners {
    /// Same-site redirects followed for a product read (capped at [`MAX_PRODUCT_REDIRECTS`]).
    pub max_redirects: u8,
    /// Wait out one 429. Off: stop at the first 429.
    pub wait_out_one_429: bool,
}

impl Default for Manners {
    fn default() -> Self {
        Manners { max_redirects: MAX_PRODUCT_REDIRECTS, wait_out_one_429: true }
    }
}

/// A successful answer and the URL it finally came from (after same-site redirects).
#[derive(Debug, Clone, PartialEq)]
pub struct Fetched {
    pub url: Url,
    pub response: Response,
}

#[derive(Clone, Copy, PartialEq)]
enum Method {
    Get,
    Post,
}

pub struct Polite<'a> {
    web: &'a dyn Web,
    clock: &'a dyn Clock,
    state: &'a dyn HostState,
    pub manners: Manners,
    /// robots.txt per origin, for this run.
    robots: HashMap<String, Robots>,
    /// Spacing per site from this run's robots.txt (the longest crawl-delay of its host names).
    gaps: HashMap<String, u64>,
    /// Requests sent in this run (robots.txt included).
    pub requests: u32,
    /// What happened, line by line (never keys or bodies).
    pub log: Vec<String>,
}

/// `host` or `host:port`, lower-case: the key robots.txt is kept under.
pub fn host_key(u: &Url) -> String {
    let host = u.host_str().unwrap_or("").to_ascii_lowercase();
    match u.port() {
        Some(p) => format!("{host}:{p}"),
        None => host,
    }
}

/// The site a URL belongs to: its host without a leading `www.`, plus the port when the link
/// names one, lower-case. Pauses (bot checks, refusals, Retry-After) and spacing are kept per
/// site, matching [`same_site`], so a pause on `www.shop.example` holds for `shop.example`.
pub fn site_key(u: &Url) -> String {
    let host = u.host_str().unwrap_or("").to_ascii_lowercase();
    let host = match host.strip_prefix("www.") {
        Some(bare) if bare.contains('.') => bare.to_string(),
        _ => host,
    };
    match u.port() {
        Some(p) => format!("{host}:{p}"),
        None => host,
    }
}

/// [`site_key`] for a link as text; `None` when it isn't a URL with a host.
pub fn site_key_of(url: &str) -> Option<String> {
    Url::parse(url).ok().filter(|u| u.host_str().is_some()).map(|u| site_key(&u))
}

/// One lock per site for this process: requests to a site are sent one at a time, and the
/// time-slot reservation, the request and what its answer changes (a pause, a wait) happen
/// together.
fn site_lock(site: &str) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = OnceLock::new();
    let mut locks = LOCKS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    locks.entry(site.to_string()).or_default().clone()
}

fn hold(lock: &Mutex<()>) -> MutexGuard<'_, ()> {
    lock.lock().unwrap_or_else(|e| e.into_inner())
}

fn origin(u: &Url) -> String {
    format!("{}://{}", u.scheme(), host_key(u))
}

fn path_and_query(u: &Url) -> String {
    match u.query() {
        Some(q) => format!("{}?{q}", u.path()),
        None => u.path().to_string(),
    }
}

/// A Location header against the URL that sent it. Only http(s), and never https down to http.
fn resolve(from: &Url, location: &str) -> Result<Url, String> {
    let next = from.join(location).map_err(|e| format!("a redirect to {location:?}, which isn't a usable address ({e})"))?;
    match (from.scheme(), next.scheme()) {
        ("https", "http") => Err("a redirect from https down to http".into()),
        (_, "http" | "https") => Ok(next),
        (_, other) => Err(format!("a redirect to a {other}: address")),
    }
}

/// The same site: the same host and port, or the same host with or without a leading "www.".
pub fn same_site(a: &Url, b: &Url) -> bool {
    let key = |u: &Url| {
        let host = u.host_str()?.to_ascii_lowercase();
        let host = host.strip_prefix("www.").map(str::to_string).unwrap_or(host);
        Some((host, u.port_or_known_default()))
    };
    matches!((key(a), key(b)), (Some(x), Some(y)) if x == y)
}

/// `%XX` escapes decoded, again and again (`%252E` is `%2E` is `.`), at most four rounds.
fn percent_decoded(s: &str) -> String {
    let mut cur = s.to_string();
    for _ in 0..4 {
        let b = cur.as_bytes();
        let mut out = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            let hex = |c: u8| (c as char).to_digit(16);
            match (b[i], b.get(i + 1).copied().and_then(hex), b.get(i + 2).copied().and_then(hex)) {
                (b'%', Some(h), Some(l)) => {
                    out.push((h * 16 + l) as u8);
                    i += 3;
                }
                (c, _, _) => {
                    out.push(c);
                    i += 1;
                }
            }
        }
        let next = String::from_utf8_lossy(&out).into_owned();
        if next == cur {
            break;
        }
        cur = next;
    }
    cur
}

/// A query key as WordPress (PHP) reads it, for matching: lower case, with `.` and spaces read
/// as `_` (PHP hands `per.page=100` to the Store API as `per_page`).
fn php_key(k: &str) -> String {
    k.to_ascii_lowercase().replace(['.', ' '], "_")
}

/// Paths shop-hub never requests: catalog listings, carts, checkouts, accounts, orders. The path
/// is judged as the server will read it (percent-decoded, any case), and so is a WordPress
/// `rest_route` query value (`/?rest_route=/wc/store/v1/products` is the Store API's listing).
fn forbidden_path(u: &Url) -> Option<&'static str> {
    let pairs: Vec<(String, String)> = u.query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
    let keys: Vec<String> = pairs.iter().map(|(k, _)| php_key(k)).collect();
    // WooCommerce's Store API answers one product for `products?slug=<slug>`. Anything else on
    // that path is a catalog listing: no slug, an empty one, several (`a,b`, the key twice, a
    // `slug[]` array), a key that pages (`per_page`, `page`, `offset`), or any key given twice
    // (which copy a server reads is its choice, not ours).
    let repeated = keys.iter().enumerate().any(|(i, k)| keys[..i].contains(k));
    let paging = keys.iter().any(|k| matches!(k.as_str(), "per_page" | "page" | "offset"));
    let slugs: Vec<&(String, String)> = pairs.iter().filter(|(k, _)| php_key(k).starts_with("slug")).collect();
    let one_slug = !repeated && !paging && matches!(slugs.as_slice(), [(k, v)] if k == "slug" && !v.is_empty() && !v.contains(','));
    let mut paths = vec![percent_decoded(u.path())];
    paths.extend(pairs.iter().filter(|(k, _)| php_key(k) == "rest_route").map(|(_, v)| percent_decoded(v)));
    paths.iter().find_map(|p| forbidden_segments(p, one_slug))
}

fn forbidden_segments(path: &str, one_slug: bool) -> Option<&'static str> {
    let lower = path.to_ascii_lowercase();
    let segs: Vec<&str> = lower.strip_prefix('/').unwrap_or(&lower).split('/').collect();
    for (i, s) in segs.iter().enumerate() {
        // A product handle may be any word; only judge segments that aren't one.
        let is_handle = i > 0 && matches!(segs[i - 1], "products" | "product");
        if is_handle {
            continue;
        }
        let listing = *s == "products" && segs.get(i + 1).is_none_or(|n| n.is_empty()) && !one_slug;
        if s.ends_with("products.json") || listing {
            return Some("a store's whole catalog");
        }
        if matches!(*s, "cart" | "cart.js" | "cart.json" | "checkout" | "checkouts" | "account" | "orders") {
            return Some("a cart, checkout, account or order page");
        }
    }
    None
}

/// The words for a refusal status, for messages and the stored pause.
pub(crate) fn refusal_words(status: u16) -> &'static str {
    match status {
        401 => "401 Unauthorized",
        403 => "403 Forbidden",
        451 => "451 Unavailable For Legal Reasons",
        _ => "a refusal",
    }
}

impl<'a> Polite<'a> {
    pub fn new(web: &'a dyn Web, clock: &'a dyn Clock, state: &'a dyn HostState) -> Self {
        Polite { web, clock, state, manners: Manners::default(), robots: HashMap::new(), gaps: HashMap::new(), requests: 0, log: Vec::new() }
    }

    pub fn with_manners(mut self, manners: Manners) -> Self {
        self.manners = manners;
        self
    }

    pub(crate) fn now_ms(&self) -> u64 {
        self.clock.now_ms()
    }

    fn load(&self, key: &str) -> Result<HostRecord, Stop> {
        self.state.load(key).map_err(Stop::Storage)
    }

    fn save(&self, key: &str, rec: &HostRecord) -> Result<(), Stop> {
        self.state.save(key, rec).map_err(Stop::Storage)
    }

    fn gap_for(&self, site: &str, rec: &HostRecord) -> u64 {
        if site == GLOBAL_CATALOG_HOST {
            return CATALOG_GAP_MS;
        }
        self.gaps.get(site).copied().unwrap_or_else(|| rec.gap_ms.unwrap_or(0).clamp(MIN_GAP_MS, MAX_CRAWL_DELAY_MS))
    }

    /// Refused while the site is paused (a bot check, a refusal, a Retry-After).
    fn check_paused(&self, site: &str, rec: &HostRecord) -> Result<(), Stop> {
        let now = self.clock.now_ms();
        if let Some(until_ms) = rec.blocked_until_ms.filter(|t| *t > now) {
            return Err(Stop::CoolingDown { host: site.to_string(), until_ms, why: rec.blocked_why.clone().unwrap_or_else(|| "a bot check".into()) });
        }
        if let Some(until_ms) = rec.retry_not_before_ms.filter(|t| *t > now) {
            return Err(Stop::WaitAsked { host: site.to_string(), until_ms });
        }
        Ok(())
    }

    /// One request, with the site's lock held by the caller: refused while the site is paused,
    /// otherwise sent at the time slot [`HostState::reserve`] gives it. When the next free slot
    /// is more than a minute away (another process holds the ones before it), nothing is sent:
    /// [`Stop::SiteBusy`]. A pause another process set while this one waited is honoured too.
    fn send(&mut self, method: Method, u: &Url, body: Option<&str>) -> Result<Response, Stop> {
        let site = site_key(u);
        let rec = self.load(&site)?;
        self.check_paused(&site, &rec)?;
        let gap = self.gap_for(&site, &rec);
        let now = self.clock.now_ms();
        let Some(slot) = self.state.reserve(&site, gap, now).map_err(Stop::Storage)? else {
            self.log.push(format!(
                "{site}: its next free time slot is more than {} s away (another shop-hub process is reading it); not asked in this run",
                MAX_CRAWL_DELAY_MS / 1000
            ));
            return Err(Stop::SiteBusy { host: site, gap_ms: gap });
        };
        let wait = slot.saturating_sub(now).min(MAX_CRAWL_DELAY_MS);
        if wait > 0 {
            self.clock.sleep_ms(wait);
            let rec = self.load(&site)?;
            self.check_paused(&site, &rec)?;
        }
        self.requests += 1;
        let url = u.as_str();
        self.log.push(format!("{} {url}", if method == Method::Get { "GET" } else { "POST" }));
        let r = match (method, body) {
            (Method::Post, Some(b)) => self.web.post_json(url, b),
            _ => self.web.get(url),
        };
        r.map_err(|err| Stop::Network { url: url.to_string(), err })
    }

    /// Leaves the site alone for a day, for `why`.
    fn pause_site(&mut self, u: &Url, why: &str) -> Result<(), Stop> {
        let site = site_key(u);
        let mut rec = self.load(&site)?;
        rec.blocked_until_ms = Some(self.clock.now_ms().saturating_add(BOT_CHECK_COOLDOWN_MS));
        rec.blocked_why = Some(why.to_string());
        self.save(&site, &rec)
    }

    /// Bot checks and Shopify's 430 stop everything for this site for a day.
    fn screen(&mut self, u: &Url, r: &Response) -> Result<(), Stop> {
        let why = detect_challenge(r).or_else(|| (r.status == 430).then(|| "430 Security Rejection".to_string()));
        let Some(why) = why else { return Ok(()) };
        self.pause_site(u, &why)?;
        self.log.push(format!("bot check at {} ({why}): stopped, site left alone for a day", site_key(u)));
        Err(Stop::Challenge { url: u.to_string(), why })
    }

    fn retry_after(&self, r: &Response) -> Option<u64> {
        retry_after_secs(r.header("retry-after"), (self.clock.now_ms() / 1000) as i64)
    }

    fn remember_wait(&mut self, u: &Url, wait_s: u64) -> Result<(), Stop> {
        let site = site_key(u);
        let mut rec = self.load(&site)?;
        let until = self.clock.now_ms().saturating_add(wait_s.min(MAX_REMEMBERED_WAIT_S) * 1000);
        rec.retry_not_before_ms = Some(rec.retry_not_before_ms.unwrap_or(0).max(until));
        self.save(&site, &rec)
    }

    /// A request with the stop rules applied: bot checks stop, a 503's Retry-After is
    /// remembered, a 429 is waited out once unless the site slowed shop-hub down within the last
    /// day. The site's lock is held throughout, except while waiting out a 429.
    fn exchange(&mut self, method: Method, u: &Url, body: Option<&str>) -> Result<Response, Stop> {
        let lock = site_lock(&site_key(u));
        let guard = hold(&lock);
        let r = self.send(method, u, body)?;
        self.screen(u, &r)?;
        if r.status == 503 {
            if let Some(wait) = self.retry_after(&r) {
                self.remember_wait(u, wait)?;
            }
        }
        if r.status != 429 {
            return Ok(r);
        }
        let wait = self.retry_after(&r).unwrap_or(DEFAULT_RETRY_S);
        // The end of the site's last slow-down, before this one is remembered.
        let earlier = self.load(&site_key(u))?.retry_not_before_ms;
        self.remember_wait(u, wait)?;
        let url = u.to_string();
        if !self.manners.wait_out_one_429 {
            return Err(Stop::RateLimited { url, why: "429 Too Many Requests".into() });
        }
        let now = self.clock.now_ms();
        if earlier.is_some_and(|t| now < t.saturating_add(REPEAT_429_WINDOW_MS)) {
            return Err(Stop::RateLimited { url, why: "a second 429 Too Many Requests within a day".into() });
        }
        if wait > RETRY_CAP_S {
            return Err(Stop::RateLimited { url, why: format!("429, and it asks for {wait} s, more than the {RETRY_CAP_S} s shop-hub will wait") });
        }
        drop(guard);
        self.log.push(format!("429 from {}: waiting {wait} s as asked, then asking once more", site_key(u)));
        self.clock.sleep_ms(wait * 1000);
        let _guard = hold(&lock);
        let r = self.send(method, u, body)?;
        self.screen(u, &r)?;
        if r.status == 429 {
            let wait = self.retry_after(&r).unwrap_or(DEFAULT_RETRY_S);
            self.remember_wait(u, wait)?;
            return Err(Stop::RateLimited { url, why: "429 Too Many Requests again after waiting".into() });
        }
        Ok(r)
    }

    /// The robots.txt rules for `u`'s origin: this run's copy, the kept copy when under 24 h
    /// old, or a fresh read. Applies its crawl-delay to the site's spacing.
    pub fn robots_for(&mut self, u: &Url) -> Result<Robots, Stop> {
        let key = origin(u);
        let host = host_key(u);
        if let Some(r) = self.robots.get(&key) {
            return Ok(r.clone());
        }
        let now = self.clock.now_ms();
        let kept = self.load(&host)?.robots.filter(|c| c.fetched_at_ms <= now && now - c.fetched_at_ms < ROBOTS_TTL_MS);
        let robots = match kept {
            Some(c) => c.text.as_deref().map_or_else(Robots::allow_all, |t| Robots::parse(t, shop_core::UA_TOKEN)),
            None => {
                let text = self.fetch_robots(u)?;
                let mut rec = self.load(&host)?;
                rec.robots = Some(RobotsCache { fetched_at_ms: self.clock.now_ms(), text: text.clone() });
                self.save(&host, &rec)?;
                text.as_deref().map_or_else(Robots::allow_all, |t| Robots::parse(t, shop_core::UA_TOKEN))
            }
        };
        if let Some(d) = robots.crawl_delay() {
            if d * 1000.0 > MAX_CRAWL_DELAY_MS as f64 {
                return Err(Stop::CrawlDelay { url: format!("{key}/robots.txt"), secs: d });
            }
            let ms = ((d * 1000.0) as u64).max(MIN_GAP_MS);
            if ms > MIN_GAP_MS {
                self.log.push(format!("robots.txt asks for {d} s between requests to {host}"));
            }
            let gap = self.gaps.entry(site_key(u)).or_insert(ms);
            *gap = (*gap).max(ms);
        }
        self.robots.insert(key, robots.clone());
        Ok(robots)
    }

    /// Reads robots.txt: `Some(text)`, or `None` for "no robots.txt" (a 4xx).
    fn fetch_robots(&mut self, u: &Url) -> Result<Option<String>, Stop> {
        let first = Url::parse(&format!("{}/robots.txt", origin(u))).map_err(|e| Stop::BadUrl { url: u.to_string(), why: e.to_string() })?;
        let unreachable = |why: String| Stop::RobotsUnreachable { url: first.to_string(), why };
        let mut cur = first.clone();
        for hop in 0..=MAX_ROBOTS_REDIRECTS {
            let r = match self.exchange(Method::Get, &cur, None) {
                Ok(r) => r,
                Err(Stop::Network { err, .. }) => return Err(unreachable(err)),
                Err(s) => return Err(s),
            };
            match r.status {
                200..=299 => {
                    let mut cut = r.body.len().min(PARSE_LIMIT);
                    while !r.body.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    return Ok(Some(r.body[..cut].to_string()));
                }
                300..=399 => {
                    if hop == MAX_ROBOTS_REDIRECTS {
                        return Err(unreachable(format!("more than {MAX_ROBOTS_REDIRECTS} redirects")));
                    }
                    let location = r.header("location").map(str::trim).filter(|l| !l.is_empty()).ok_or_else(|| unreachable(format!("a {} redirect without a Location", r.status)))?;
                    let next = resolve(&cur, location).map_err(unreachable)?;
                    if !same_site(&first, &next) {
                        return Err(unreachable(format!("it redirects to another site, {next}")));
                    }
                    cur = next;
                }
                // RFC 9309: a 4xx (401 and 403 included) means there are no rules.
                400..=499 => return Ok(None),
                s => return Err(unreachable(format!("status {s}"))),
            }
        }
        Err(unreachable("too many redirects".into()))
    }

    fn check_allowed(&mut self, u: &Url) -> Result<(), Stop> {
        if let Some(what) = forbidden_path(u) {
            return Err(Stop::BadUrl { url: u.to_string(), why: format!("shop-hub never requests {what}") });
        }
        let robots = self.robots_for(u)?;
        if !robots.allowed(&path_and_query(u)) {
            self.log.push(format!("robots.txt ({} group) disallows {}", robots.matched, path_and_query(u)));
            return Err(Stop::Disallowed { url: u.to_string() });
        }
        Ok(())
    }

    /// One polite GET of a product page: robots.txt checked for every hop, spaced, stopped at a
    /// bot check or a refusal (401, 403, 451: the site is left alone for a day), a 429 waited out
    /// once, and same-site redirects followed (at most [`Manners::max_redirects`], never more
    /// than 3). Any other final status is returned for the caller to judge; only redirects are
    /// handled here.
    pub fn get(&mut self, url: &str) -> Result<Fetched, Stop> {
        self.fetch(url, false)
    }

    /// [`Polite::get`] for a store's product API route (Shopify's `/products/<handle>.js`, the
    /// WooCommerce Store API). A plain 401 or 403 there only means the route is closed (a
    /// WordPress REST lock, a store keeping its `.js` to itself), not that the store refused
    /// shop-hub: it is returned like any other status, with no pause, and the caller reads the
    /// public product page instead, where a refusal does stop. A bot check or a 451 still stops.
    pub fn get_api(&mut self, url: &str) -> Result<Fetched, Stop> {
        self.fetch(url, true)
    }

    fn fetch(&mut self, url: &str, api: bool) -> Result<Fetched, Stop> {
        let start = Url::parse(url).map_err(|e| Stop::BadUrl { url: url.to_string(), why: e.to_string() })?;
        if !matches!(start.scheme(), "http" | "https") {
            return Err(Stop::BadUrl { url: url.to_string(), why: "only http and https links can be read".into() });
        }
        let max = self.manners.max_redirects.min(MAX_PRODUCT_REDIRECTS);
        let mut cur = start.clone();
        let mut hop = 0;
        loop {
            self.check_allowed(&cur)?;
            let r = self.exchange(Method::Get, &cur, None)?;
            let refused = if api { r.status == 451 } else { matches!(r.status, 401 | 403 | 451) };
            if refused {
                let why = refusal_words(r.status);
                self.pause_site(&cur, why)?;
                self.log.push(format!("{} refused shop-hub ({why}): stopped, site left alone for a day", site_key(&cur)));
                return Err(Stop::Refused { url: cur.to_string(), status: r.status });
            }
            if !(300..=399).contains(&r.status) || r.status == 304 {
                return Ok(Fetched { url: cur, response: r });
            }
            let location = r.header("location").map(str::trim).unwrap_or("").to_string();
            let refuse = |why: String| Stop::Redirect { url: cur.to_string(), location: location.clone(), why };
            if location.is_empty() {
                return Err(refuse("a redirect without a Location".into()));
            }
            let next = resolve(&cur, &location).map_err(refuse)?;
            if !same_site(&start, &next) {
                return Err(refuse("another site".into()));
            }
            if hop >= max {
                return Err(refuse(if max == 0 { "redirects are not followed in this run".into() } else { format!("more than {max} redirects") }));
            }
            self.log.push(format!("{} redirect to {next}", r.status));
            hop += 1;
            cur = next;
        }
    }

    /// One JSON-RPC POST to a UCP endpoint (`.../api/ucp/mcp`), nothing else. `check_robots` is
    /// false only for Shopify's Global Catalog API. Redirects are not followed.
    pub fn post_json(&mut self, url: &str, body: &str, check_robots: bool) -> Result<Response, Stop> {
        let u = Url::parse(url).map_err(|e| Stop::BadUrl { url: url.to_string(), why: e.to_string() })?;
        if u.scheme() != "https" || !u.path().ends_with("/api/ucp/mcp") || u.query().is_some() {
            return Err(Stop::BadUrl { url: url.to_string(), why: "shop-hub only POSTs to a store's UCP endpoint (https://<store>/api/ucp/mcp)".into() });
        }
        if check_robots {
            self.check_allowed(&u)?;
        }
        let r = self.exchange(Method::Post, &u, Some(body))?;
        if (300..=399).contains(&r.status) {
            let location = r.header("location").unwrap_or("").to_string();
            return Err(Stop::Redirect { url: url.to_string(), location, why: "API calls are not redirected".into() });
        }
        Ok(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hard_guards_name_catalogs_carts_and_checkouts() {
        let bad = [
            "https://s.test/products.json",
            "https://s.test/products.json?limit=250&page=2",
            "https://s.test/collections/all/products.json",
            "https://s.test/cart",
            "https://s.test/cart.js",
            "https://s.test/en-us/checkout",
            "https://s.test/checkouts/abc",
            "https://s.test/account/orders",
            "https://s.test/products",
            "https://s.test/wp-json/wc/store/v1/products?per_page=100",
            "https://s.test/wp-json/wc/store/v1/products?slug=a,b,c",
        ];
        for b in bad {
            assert!(forbidden_path(&Url::parse(b).unwrap()).is_some(), "{b}");
        }
        let fine = ["https://s.test/products/cart-organizer.js", "https://s.test/product/orders/", "https://s.test/wp-json/wc/store/v1/products?slug=x", "https://s.test/products/x"];
        for f in fine {
            assert!(forbidden_path(&Url::parse(f).unwrap()).is_none(), "{f}");
        }
    }

    // Review 1, #16: a typed link can't reach a listing through WordPress's `rest_route` or a
    // percent-encoded path.
    #[test]
    fn hard_guards_see_through_rest_route_and_percent_encoding() {
        let bad = [
            "https://s.test/?rest_route=/wc/store/v1/products&per_page=100",
            "https://s.test/index.php?rest_route=/wc/store/v1/products",
            "https://s.test/?rest_route=%2Fwc%2Fstore%2Fv1%2Fproducts%2F&per_page=100",
            "https://s.test/?REST_ROUTE=/wc/store/v1/Products",
            "https://s.test/?rest_route=/wc/store/v1/cart",
            "https://s.test/?rest_route=/wc/store/v1/checkout&slug=x",
            "https://s.test/products%2Ejson",
            "https://s.test/PRODUCTS%2eJSON?limit=250",
            "https://s.test/collections%2Fall%2Fproducts.json",
            "https://s.test/products%252Ejson",
            "https://s.test/c%61rt",
            "https://s.test/wp-json/wc/store/v1/product%73?per_page=100",
        ];
        for b in bad {
            assert!(forbidden_path(&Url::parse(b).unwrap()).is_some(), "{b}");
        }
        let fine = [
            "https://s.test/?rest_route=/wc/store/v1/products&slug=heron-tray",
            "https://s.test/products/caf%C3%A9-mug",
            "https://s.test/products/100%25-cotton-tee",
            "https://s.test/item?ref=products",
        ];
        for f in fine {
            assert!(forbidden_path(&Url::parse(f).unwrap()).is_none(), "{f}");
        }
    }

    // Review 2, #9: a Store API products request is one product only with exactly one non-empty
    // `slug` and nothing that pages through a listing; a repeated key is a listing too.
    #[test]
    fn the_store_api_needs_exactly_one_slug_and_no_paging() {
        let bad = [
            "https://s.test/wp-json/wc/store/v1/products?slug=x&slug=&per_page=100",
            "https://s.test/wp-json/wc/store/v1/products?slug=&slug=x",
            "https://s.test/wp-json/wc/store/v1/products?slug=x&slug=y",
            "https://s.test/wp-json/wc/store/v1/products?slug=x&per_page=100",
            "https://s.test/wp-json/wc/store/v1/products?slug=x&page=2",
            "https://s.test/wp-json/wc/store/v1/products?slug=x&offset=20",
            "https://s.test/wp-json/wc/store/v1/products?slug=x&PER_PAGE=100",
            "https://s.test/wp-json/wc/store/v1/products?slug=x&per.page=100",
            "https://s.test/wp-json/wc/store/v1/products?slug=x&per%5Fpage=100",
            "https://s.test/wp-json/wc/store/v1/products?slug=x&orderby=price&orderby=date",
            "https://s.test/wp-json/wc/store/v1/products?SLUG=x",
            "https://s.test/wp-json/wc/store/v1/products?slug[]=x",
            "https://s.test/?rest_route=/wc/store/v1/products&slug=x&slug=",
            "https://s.test/?rest_route=/wc/store/v1/products&slug=x&page=3",
        ];
        for b in bad {
            assert!(forbidden_path(&Url::parse(b).unwrap()).is_some(), "{b}");
        }
        let fine = [
            "https://s.test/wp-json/wc/store/v1/products?slug=heron-tray",
            "https://s.test/?rest_route=/wc/store/v1/products&slug=heron-tray",
            "https://s.test/wp-json/wc/store/v1/products/601",
            "https://s.test/products/heron-tray?variant=1&page=2",
        ];
        for f in fine {
            assert!(forbidden_path(&Url::parse(f).unwrap()).is_none(), "{f}");
        }
    }

    #[test]
    fn same_site_and_resolution() {
        let a = Url::parse("https://www.shop.test/products/a").unwrap();
        assert!(same_site(&a, &Url::parse("https://shop.test/x").unwrap()));
        assert!(!same_site(&a, &Url::parse("https://other.test/x").unwrap()));
        assert!(!same_site(&a, &Url::parse("https://shop.test:8443/x").unwrap()));
        assert!(resolve(&a, "http://shop.test/x").is_err());
        assert!(resolve(&a, "javascript:alert(1)").is_err());
        assert_eq!(resolve(&a, "/products/b").unwrap().as_str(), "https://www.shop.test/products/b");
    }

    #[test]
    fn site_keys_drop_www_and_keep_ports() {
        let k = |s: &str| site_key(&Url::parse(s).unwrap());
        assert_eq!(k("https://WWW.Shop.Test/a"), "shop.test");
        assert_eq!(k("https://shop.test/a"), "shop.test");
        assert_eq!(k("https://www.shop.test:8443/a"), "shop.test:8443");
        assert_eq!(k("https://shop.test:443/a"), "shop.test", "the default port is no port");
        assert_eq!(k("https://www2.shop.test/a"), "www2.shop.test");
        assert_eq!(k("https://www.test/a"), "www.test", "a bare www.<tld> keeps its name");
        assert_eq!(site_key_of("https://www.quill.test/products/x").as_deref(), Some("quill.test"));
        assert_eq!(site_key_of("not a link"), None);
        // Every pair same_site calls one site has one key.
        for (a, b) in [("https://www.shop.test/x", "https://shop.test/y"), ("https://shop.test:8443/x", "https://www.shop.test:8443/y")] {
            let (a, b) = (Url::parse(a).unwrap(), Url::parse(b).unwrap());
            assert!(same_site(&a, &b));
            assert_eq!(site_key(&a), site_key(&b));
        }
    }

    #[test]
    fn slots_are_spaced_and_never_far_ahead() {
        const NOW: u64 = 1_800_000_000_000;
        assert_eq!(next_slot(None, 5_000, NOW), Some(NOW));
        assert_eq!(next_slot(Some(NOW - 60_000), 5_000, NOW), Some(NOW), "long ago: now");
        assert_eq!(next_slot(Some(NOW - 1_000), 5_000, NOW), Some(NOW + 4_000));
        assert_eq!(next_slot(Some(NOW + 5_000), 5_000, NOW), Some(NOW + 10_000), "queued behind a reserved slot");
        assert_eq!(next_slot(Some(NOW + 30_000), 30_000, NOW), Some(NOW + MAX_CRAWL_DELAY_MS), "exactly a minute ahead is in reach");
        assert_eq!(next_slot(Some(NOW + 50_000), 30_000, NOW), None, "more than a minute ahead: no slot, not a squeezed one");
        assert_eq!(next_slot(Some(NOW + 10 * 86_400_000), 5_000, NOW), Some(NOW + 5_000), "a time far ahead is a clock that moved back");
        assert_eq!(next_slot(Some(u64::MAX), 5_000, u64::MAX - 1), Some(u64::MAX), "no overflow");
    }

    // Review 2, #3: under a 60 s crawl-delay, slots taken one after another (by two processes,
    // 100 ms apart) are a full minute apart, and a third is refused rather than squeezed in.
    #[test]
    fn a_60_s_crawl_delay_keeps_slots_a_minute_apart_or_refuses() {
        const NOW: u64 = 1_800_000_000_000;
        let state = MemoryHostState::new();
        let first = state.reserve("slow.test", 60_000, NOW).unwrap();
        let second = state.reserve("slow.test", 60_000, NOW + 100).unwrap();
        let third = state.reserve("slow.test", 60_000, NOW + 200).unwrap();
        assert_eq!((first, second, third), (Some(NOW), Some(NOW + 60_000), None));
        assert_eq!(state.record("slow.test").last_request_ms, Some(NOW + 60_000), "the refusal took nothing");
    }

    #[test]
    fn a_save_from_an_older_copy_never_undoes_newer_times() {
        let state = MemoryHostState::new();
        let stale = state.load("shop.test").unwrap();
        // Meanwhile another thread reserves a slot and a bot check pauses the site.
        state.reserve("shop.test", 5_000, 100).unwrap();
        state.save("shop.test", &HostRecord { blocked_until_ms: Some(900), blocked_why: Some("bot check".into()), ..Default::default() }).unwrap();
        // The stale copy, with fresh robots.txt, is saved.
        let mut with_robots = stale;
        with_robots.robots = Some(RobotsCache { fetched_at_ms: 50, text: None });
        state.save("shop.test", &with_robots).unwrap();
        let r = state.record("shop.test");
        assert_eq!((r.last_request_ms, r.blocked_until_ms, r.blocked_why.as_deref()), (Some(100), Some(900), Some("bot check")));
        assert_eq!(r.robots, Some(RobotsCache { fetched_at_ms: 50, text: None }));
        // An older robots.txt read never replaces a newer one.
        state.save("shop.test", &HostRecord { robots: Some(RobotsCache { fetched_at_ms: 10, text: Some("x".into()) }), ..Default::default() }).unwrap();
        assert_eq!(state.record("shop.test").robots.unwrap().fetched_at_ms, 50);
    }

    #[test]
    fn host_records_round_trip_as_json() {
        let r = HostRecord { last_request_ms: Some(1), gap_ms: Some(5000), robots: Some(RobotsCache { fetched_at_ms: 2, text: None }), ..Default::default() };
        let j = serde_json::to_string(&r).unwrap();
        assert_eq!(serde_json::from_str::<HostRecord>(&j).unwrap(), r);
        assert_eq!(serde_json::from_str::<HostRecord>("{}").unwrap(), HostRecord::default());
    }
}
