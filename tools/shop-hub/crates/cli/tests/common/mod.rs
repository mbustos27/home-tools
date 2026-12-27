//! Test helpers: a fake web of invented stores, clocks that only move when told, and a fresh data
//! folder per test. Nothing here touches the network or the registry.
#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use shop_hub::cli::Cli;
use shop_hub::commands::{self, Env, KeyInfo};
use shop_hub::runner::Net;
use shop_hub::toast::{Delivery, Notifier, Toast};
use shop_sources::{Clock, Response, Transport, Web};
use shop_track::{Deps, FakeHttp, Keys, MemoryLedger, QuotaLedger, Trackers};

/// 2026-11-17 12:00:00 UTC.
pub const T0: u64 = 1_794_916_800_000;

/// A fresh, empty folder for one test.
pub fn tempdir(name: &str) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "shop-hub-it-{name}-{}-{}-{}",
        std::process::id(),
        shop_core::date::now_ms(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub fn resp(status: u16, headers: &[(&str, &str)], body: &str) -> Response {
    Response { status, headers: headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(), body: body.to_string() }
}

pub const ROBOTS: &str = "User-agent: *\nDisallow: /cart\nDisallow: /checkout\n";

/// A Cloudflare challenge page, as a store behind a bot check answers.
pub const CHALLENGE: &str = "<!DOCTYPE html><html><head><title>Just a moment...</title></head><body><div id=\"cf-browser-verification\"></div></body></html>";

/// An invented Shopify product with one "Matte Black" variant.
pub fn product_js(price_cents: i64, available: bool) -> String {
    format!(
        r#"{{"id":7001,"title":"Kestrel Solid Lamp","handle":"kestrel-solid-lamp","variants":[
            {{"id":70011,"title":"Silver","option1":"Silver","price":{p2},"compare_at_price":null,"available":true}},
            {{"id":70012,"title":"Matte Black","option1":"Matte Black","price":{price_cents},"compare_at_price":6999,"available":{available}}}]}}"#,
        p2 = price_cents + 500
    )
}

/// The invented product's page: Shopify's product data doesn't name a currency, so the first
/// check of an item reads this once for its `og:price:currency`.
pub fn product_page(currency: &str) -> String {
    format!(
        "<html><head><title>Kestrel Solid Lamp</title><meta property=\"og:price:amount\" content=\"59.99\">\
         <meta property=\"og:price:currency\" content=\"{currency}\"></head></html>"
    )
}

/// Canned answers per "METHOD url" (the last one repeats); every request is recorded. Unknown
/// addresses get 404. Thread-safe, for the window's backend too.
#[derive(Default)]
pub struct FakeWeb {
    routes: Mutex<Vec<(String, Vec<Response>)>>,
    pub seen: Mutex<Vec<String>>,
}

impl FakeWeb {
    pub fn new() -> FakeWeb {
        FakeWeb::default()
    }

    pub fn get(self, url: &str, answers: Vec<Response>) -> FakeWeb {
        self.routes.lock().unwrap().push((format!("GET {url}"), answers));
        self
    }

    pub fn post(self, url: &str, answers: Vec<Response>) -> FakeWeb {
        self.routes.lock().unwrap().push((format!("POST {url}"), answers));
        self
    }

    pub fn robots(self, origin: &str) -> FakeWeb {
        self.get(&format!("{origin}/robots.txt"), vec![resp(200, &[], ROBOTS)])
    }

    /// Replaces the answers for one address.
    pub fn set(&self, url: &str, answers: Vec<Response>) {
        let key = format!("GET {url}");
        let mut routes = self.routes.lock().unwrap();
        routes.retain(|(k, _)| *k != key);
        routes.push((key, answers));
    }

    pub fn requests(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }

    fn answer(&self, key: String) -> Response {
        self.seen.lock().unwrap().push(key.clone());
        let mut routes = self.routes.lock().unwrap();
        match routes.iter_mut().find(|(k, _)| *k == key) {
            Some((_, q)) if q.len() > 1 => q.remove(0),
            Some((_, q)) => q[0].clone(),
            None => resp(404, &[], "not found"),
        }
    }
}

impl Transport for FakeWeb {
    fn get(&self, url: &str) -> Result<Response, String> {
        Ok(self.answer(format!("GET {url}")))
    }
}

impl Web for FakeWeb {
    fn post_json(&self, url: &str, _body: &str) -> Result<Response, String> {
        Ok(self.answer(format!("POST {url}")))
    }
}

/// A thread-safe clock that only moves when told to (sleeps move it too).
pub struct TestClock {
    now: AtomicU64,
    pub slept: AtomicU64,
}

impl TestClock {
    pub fn at(ms: u64) -> TestClock {
        TestClock { now: AtomicU64::new(ms), slept: AtomicU64::new(0) }
    }
    pub fn advance(&self, ms: u64) {
        self.now.fetch_add(ms, Ordering::SeqCst);
    }
}

impl Clock for TestClock {
    fn now_ms(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }
    fn sleep_ms(&self, ms: u64) {
        self.slept.fetch_add(ms, Ordering::SeqCst);
        self.now.fetch_add(ms, Ordering::SeqCst);
    }
}

/// Toasts that are recorded instead of shown.
pub struct TestToasts {
    pub on: bool,
    pub shown: Mutex<Vec<Toast>>,
}

impl TestToasts {
    pub fn new(on: bool) -> TestToasts {
        TestToasts { on, shown: Mutex::new(Vec::new()) }
    }
}

impl Notifier for TestToasts {
    fn registered(&self) -> Result<bool, String> {
        Ok(self.on)
    }
    fn show(&self, t: &Toast) -> Delivery {
        self.shown.lock().unwrap().push(t.clone());
        Delivery::Sent("recorded".into())
    }
}

/// Everything a command runs against, all fake.
pub struct Rig {
    pub dir: PathBuf,
    pub web: FakeWeb,
    pub clock: TestClock,
    pub track_http: Arc<FakeHttp>,
    pub track_clock: Arc<shop_track::FakeClock>,
    pub trackers: Trackers,
    pub keys: KeyInfo,
    pub toasts: TestToasts,
}

impl Rig {
    pub fn new(name: &str, web: FakeWeb) -> Rig {
        Rig::with_keys(name, web, None, Arc::new(MemoryLedger::new()))
    }

    /// `keys_toml` as keys.toml text; `ledger` counts tracking quota.
    pub fn with_keys(name: &str, web: FakeWeb, keys_toml: Option<&str>, ledger: Arc<dyn QuotaLedger>) -> Rig {
        let dir = tempdir(name);
        let mut keys = KeyInfo::none(&dir);
        if let Some(t) = keys_toml {
            keys.keys = Keys::from_sources(Some(t), |_| None).unwrap();
        }
        let track_http = Arc::new(FakeHttp::new());
        let track_clock = Arc::new(shop_track::FakeClock::at(T0 as i64));
        let trackers = Trackers::new(&keys.keys, Deps::new(track_http.clone(), track_clock.clone(), ledger));
        Rig { dir, web, clock: TestClock::at(T0), track_http, track_clock, trackers, keys, toasts: TestToasts::new(false) }
    }

    /// Runs `shop <args>` in-process and returns its output (or the error).
    pub fn shop(&self, args: &[&str]) -> Result<String, String> {
        let mut argv = vec!["shop"];
        argv.extend_from_slice(args);
        let cli = <Cli as clap::Parser>::try_parse_from(&argv).map_err(|e| e.to_string())?;
        let env = Env {
            data_dir: self.dir.clone(),
            net: Net { web: &self.web, clock: &self.clock, trackers: &self.trackers },
            keys: &self.keys,
            notifier: &self.toasts,
            seed: 7,
        };
        let mut out = Vec::new();
        commands::run(cli, &env, &mut out)?;
        Ok(String::from_utf8(out).unwrap())
    }

    pub fn ok(&self, args: &[&str]) -> String {
        self.shop(args).unwrap_or_else(|e| panic!("shop {args:?} failed: {e}"))
    }

    pub fn db(&self) -> shop_core::Db {
        shop_core::Db::open(&self.dir.join("shop.db")).unwrap()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
