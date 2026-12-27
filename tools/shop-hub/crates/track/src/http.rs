//! HTTP and time behind small traits, so every client is tested offline with [`FakeHttp`] and
//! [`FakeClock`]. The real client is [`UreqHttp`].
//!
//! Own trait rather than gift-check's `Transport`: tracking APIs need POST with a body and
//! request headers (keys, tokens), and the clients are shared across threads (`Send + Sync`).

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
}

/// One request. Its `Debug` shows header names only, never values (they carry keys and tokens).
#[derive(Clone, PartialEq, Eq)]
pub struct Request {
    pub method: Method,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
}

impl Request {
    pub fn get(url: impl Into<String>) -> Request {
        Request { method: Method::Get, url: url.into(), headers: Vec::new(), body: None }
    }

    pub fn post(url: impl Into<String>, content_type: &str, body: impl Into<Vec<u8>>) -> Request {
        Request { method: Method::Post, url: url.into(), headers: vec![("Content-Type".into(), content_type.into())], body: Some(body.into()) }
    }

    pub fn header(mut self, name: &str, value: impl Into<String>) -> Request {
        self.headers.push((name.into(), value.into()));
        self
    }

    pub fn header_value(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    /// The host the URL names (lower-case, without port), or `None` when it is not an https URL.
    pub fn host(&self) -> Option<String> {
        let rest = self.url.strip_prefix("https://")?;
        let authority = rest.split(['/', '?', '#']).next()?;
        if authority.contains('@') {
            return None;
        }
        let host = authority.split(':').next()?;
        (!host.is_empty()).then(|| host.to_ascii_lowercase())
    }
}

impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> = self.headers.iter().map(|(k, _)| k.as_str()).collect();
        f.debug_struct("Request")
            .field("method", &self.method)
            .field("url", &self.url)
            .field("header_names", &names)
            .field("body_bytes", &self.body.as_ref().map(Vec::len))
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

pub trait Http: Send + Sync {
    /// `Err` means no HTTP answer at all (DNS, TLS, timeout, body over the cap). Any status code,
    /// redirects included, is `Ok`.
    fn send(&self, req: &Request) -> Result<Response, String>;
}

/// The largest response body read. Tracking answers are a few KB; this leaves room for long
/// event histories.
pub const MAX_BODY: u64 = 2 * 1024 * 1024;

/// HTTPS through Windows' own TLS (native-tls, the platform's certificate store), with shop-hub's
/// one honest identity (`shop_core::USER_AGENT`). https only; redirects are never followed, so a
/// request (and the key in it) only ever reaches the host it names.
pub struct UreqHttp {
    agent: ureq::Agent,
}

impl UreqHttp {
    pub fn new() -> UreqHttp {
        let agent = ureq::Agent::config_builder()
            .user_agent(shop_core::USER_AGENT)
            // Ship24 documents first answers taking up to a minute.
            .timeout_global(Some(Duration::from_secs(75)))
            .http_status_as_error(false)
            .max_redirects(0)
            .https_only(true)
            .tls_config(ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::NativeTls).root_certs(ureq::tls::RootCerts::PlatformVerifier).build())
            .build()
            .into();
        UreqHttp { agent }
    }
}

impl Default for UreqHttp {
    fn default() -> Self {
        UreqHttp::new()
    }
}

impl Http for UreqHttp {
    fn send(&self, req: &Request) -> Result<Response, String> {
        let result = match req.method {
            Method::Get => {
                let mut b = self.agent.get(&req.url);
                for (k, v) in &req.headers {
                    b = b.header(k.as_str(), v.as_str());
                }
                b.call()
            }
            Method::Post => {
                let mut b = self.agent.post(&req.url);
                for (k, v) in &req.headers {
                    b = b.header(k.as_str(), v.as_str());
                }
                b.send(req.body.as_deref().unwrap_or(&[]))
            }
        };
        let mut resp = result.map_err(|e| e.to_string())?;
        let status = resp.status().as_u16();
        let headers = resp.headers().iter().map(|(k, v)| (k.as_str().to_owned(), v.to_str().unwrap_or("").to_owned())).collect();
        let body = resp.body_mut().with_config().limit(MAX_BODY).read_to_vec().map_err(|e| e.to_string())?;
        Ok(Response { status, headers, body })
    }
}

/// A scripted [`Http`] for tests: answers in the order queued and remembers every request.
#[derive(Default)]
pub struct FakeHttp {
    answers: Mutex<VecDeque<Result<Response, String>>>,
    requests: Mutex<Vec<Request>>,
}

impl FakeHttp {
    pub fn new() -> FakeHttp {
        FakeHttp::default()
    }

    pub fn push(&self, status: u16, body: &str) -> &FakeHttp {
        self.push_with_headers(status, &[], body)
    }

    pub fn push_with_headers(&self, status: u16, headers: &[(&str, &str)], body: &str) -> &FakeHttp {
        let headers = headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        lock(&self.answers).push_back(Ok(Response { status, headers, body: body.as_bytes().to_vec() }));
        self
    }

    pub fn push_error(&self, message: &str) -> &FakeHttp {
        lock(&self.answers).push_back(Err(message.to_string()));
        self
    }

    pub fn requests(&self) -> Vec<Request> {
        lock(&self.requests).clone()
    }

    pub fn unanswered(&self) -> usize {
        lock(&self.answers).len()
    }
}

impl Http for FakeHttp {
    fn send(&self, req: &Request) -> Result<Response, String> {
        lock(&self.requests).push(req.clone());
        lock(&self.answers).pop_front().unwrap_or_else(|| Err("fake http: nothing queued".into()))
    }
}

pub trait Clock: Send + Sync {
    /// Unix milliseconds.
    fn now_ms(&self) -> i64;
    fn sleep_ms(&self, ms: u64);
}

#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> i64 {
        SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
    }
    fn sleep_ms(&self, ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }
}

/// A clock that only moves when told to sleep (or advanced), and remembers each sleep.
#[derive(Debug, Default)]
pub struct FakeClock {
    now: Mutex<i64>,
    sleeps: Mutex<Vec<u64>>,
}

impl FakeClock {
    pub fn at(ms: i64) -> FakeClock {
        FakeClock { now: Mutex::new(ms), sleeps: Mutex::new(Vec::new()) }
    }
    pub fn advance(&self, ms: i64) {
        *lock(&self.now) += ms;
    }
    pub fn sleeps(&self) -> Vec<u64> {
        lock(&self.sleeps).clone()
    }
}

impl Clock for FakeClock {
    fn now_ms(&self) -> i64 {
        *lock(&self.now)
    }
    fn sleep_ms(&self, ms: u64) {
        lock(&self.sleeps).push(ms);
        *lock(&self.now) += ms as i64;
    }
}

/// shop-hub's house rule (docs/DESIGN.md): at least 5 s between requests to one host.
pub const HOUSE_GAP_MS: i64 = 5_000;
/// The longest the gate ever waits between two requests to one host.
pub const MAX_GAP_MS: i64 = 60_000;

/// Paces every tracking request: one request at a time (all tracking hosts together, which is
/// plenty for one shopper), and at least the given gap since the last request to the same host.
pub struct Gate {
    clock: Arc<dyn Clock>,
    last: Mutex<HashMap<String, i64>>,
}

impl Gate {
    pub fn new(clock: Arc<dyn Clock>) -> Gate {
        Gate { clock, last: Mutex::new(HashMap::new()) }
    }

    pub fn send(&self, http: &dyn Http, req: &Request, min_gap_ms: i64) -> Result<Response, String> {
        let host = req.host().unwrap_or_default();
        let mut last = lock(&self.last);
        if let Some(&at) = last.get(&host) {
            // Never longer than the gap, even when the system clock was set back since `at`.
            let gap = min_gap_ms.clamp(0, MAX_GAP_MS);
            let wait = at.saturating_add(gap).saturating_sub(self.clock.now_ms()).min(gap);
            if wait > 0 {
                self.clock.sleep_ms(wait.unsigned_abs());
            }
        }
        let answer = http.send(req);
        last.insert(host, self.clock.now_ms());
        answer
    }
}

/// Locks, carrying on after a panic elsewhere (the data are plain counters and queues).
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_debug_hides_header_values() {
        let r = Request::get("https://api.example.com/x").header("Authorization", "Bearer SECRET-VALUE");
        let shown = format!("{r:?}");
        assert!(shown.contains("Authorization"));
        assert!(!shown.contains("SECRET-VALUE"));
    }

    #[test]
    fn host_parsing() {
        assert_eq!(Request::get("https://API.ship24.com/public/v1/x?y=1").host().as_deref(), Some("api.ship24.com"));
        assert_eq!(Request::get("https://api-eu.dhl.com:443/track").host().as_deref(), Some("api-eu.dhl.com"));
        assert_eq!(Request::get("http://api.ship24.com/").host(), None);
        assert_eq!(Request::get("https://user@evil.example/").host(), None);
        assert_eq!(Request::get("https:///nohost").host(), None);
    }

    #[test]
    fn gate_spaces_requests_per_host() {
        let clock = Arc::new(FakeClock::at(1_000_000));
        let gate = Gate::new(clock.clone());
        let http = FakeHttp::new();
        http.push(200, "a").push(200, "b").push(200, "c");
        gate.send(&http, &Request::get("https://a.example/1"), 5_000).unwrap();
        gate.send(&http, &Request::get("https://b.example/1"), 5_000).unwrap();
        clock.advance(1_000);
        gate.send(&http, &Request::get("https://a.example/2"), 5_000).unwrap();
        assert_eq!(clock.sleeps(), vec![4_000]);
    }

    #[test]
    fn gate_never_waits_longer_than_the_gap() {
        let clock = Arc::new(FakeClock::at(10_000_000));
        let gate = Gate::new(clock.clone());
        let http = FakeHttp::new();
        http.push(200, "a").push(200, "b").push(200, "c");
        gate.send(&http, &Request::get("https://a.example/1"), 5_000).unwrap();
        // The system clock is set back an hour between two requests.
        clock.advance(-3_600_000);
        gate.send(&http, &Request::get("https://a.example/2"), 5_000).unwrap();
        gate.send(&http, &Request::get("https://a.example/3"), i64::MAX).unwrap();
        assert_eq!(clock.sleeps(), vec![5_000, MAX_GAP_MS as u64], "a wait is at most the gap, and a gap at most a minute");
    }

    #[test]
    fn fake_http_without_answers_is_an_error() {
        assert!(FakeHttp::new().send(&Request::get("https://x.example/")).is_err());
    }
}
