//! Package tracking for shop-hub: which carrier a number belongs to ([`detect()`]), the carrier's
//! public tracking page ([`tracking_url`]), and status from carrier or aggregator APIs with the
//! user's own keys ([`Tracker`], [`Trackers`]).
//!
//! # What is tested, and what is not
//!
//! Detection and links are pure and tested against tracking_number_data's own published test
//! numbers. **Every API client (Ship24, DHL, FedEx, UPS) is built from the services'
//! documentation and has never been run against the live APIs** (no keys yet): request shapes,
//! response fields and the status tables come from the docs named in each module, and the tests
//! use invented answers shaped like those docs. [`http::UreqHttp`] has not made a real request
//! from this crate either. Expect small fixes once real keys exist.
//!
//! # Rules kept here
//!
//! - Read-only: tracking lookups only.
//! - Keys come from [`Keys`] and are never printed, logged, put in a URL or an error, or sent to
//!   any host but their own API (each client refuses any other host). Every detail shown to the
//!   user is scrubbed of key and token values first.
//! - One request at a time, at least 5 s apart per host (docs/DESIGN.md); DHL's own rule (one call
//!   per 5 s, 250 a day) and Ship24's free plan (10 new shipments a month) are counted so the
//!   clients stop before the service says no. A 429 stops the lookup and says when to retry.
//! - Ship24 is never asked about a guess ([`ship24_may_spend`]): only a number whose check digit
//!   is right for its carrier, or a carrier someone named. Phone and order number layouts and
//!   Low-confidence shapes are not tracking numbers ([`detect_best`]).
//! - Carrier text leaves the crate storable as-is (`finish`): no control characters or
//!   newlines, words and places capped ([`MAX_WORDS`], [`MAX_PLACE`]), and every event has words
//!   (its [`status_label`] when the carrier sent none).
//! - Quota counts live in the ledger the caller passes; nothing defaults to [`MemoryLedger`].
//! - Numbers from a server are held to sane ranges with saturating maths (token lifetimes at
//!   most a day), and the pacing gate never waits longer than [`http::MAX_GAP_MS`].
//! - USPS has no client: since 1 April 2026 its Tracking API serves only the shipper that owns the
//!   barcode's Mailer ID and the parties it authorises, so a shopper's own key cannot read
//!   packages merchants sent. USPS numbers get the USPS link (or Ship24, when it has a key).

pub mod detect;
pub mod dhl;
pub mod fedex;
pub mod http;
pub mod keys;
pub mod links;
pub mod quota;
pub mod ship24;
pub mod ups;

mod oauth;
mod s10_countries;
#[cfg(test)]
mod testkit;
mod time;

use std::fmt;
use std::sync::Arc;

use serde::Serialize;
use serde_json::Value;
use shop_core::model::{Carrier, Date, ShipStatus, TrackingEvent};

pub use detect::{detect, detect_best, normalize, Confidence, Match};
pub use http::{Clock, FakeClock, FakeHttp, Gate, Http, Request, Response, SystemClock, UreqHttp};
pub use keys::{keys_status, ClientCreds, Keys, KeysError, Secret};
pub use links::tracking_url;
pub use quota::{MemoryLedger, QuotaLedger};

use http::HOUSE_GAP_MS;

/// A tracking API shop-hub can use with the user's own key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Service {
    Ship24,
    Dhl,
    Fedex,
    Ups,
}

impl Service {
    pub fn id(self) -> &'static str {
        match self {
            Service::Ship24 => "ship24",
            Service::Dhl => "dhl",
            Service::Fedex => "fedex",
            Service::Ups => "ups",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Service::Ship24 => "Ship24",
            Service::Dhl => "DHL",
            Service::Fedex => "FedEx",
            Service::Ups => "UPS",
        }
    }
}

impl fmt::Display for Service {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// What a tracking API says about one package. Dates are `YYYY-MM-DD` as the carrier wrote them
/// (local to the scan); events are newest first.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TrackResult {
    pub status: ShipStatus,
    pub eta: Option<Date>,
    pub delivered_on: Option<Date>,
    pub events: Vec<TrackingEvent>,
    /// The carrier's latest words, e.g. "Delivered, Front Door".
    pub carrier_says: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrackError {
    /// No client can read this carrier with the keys present: show the link instead.
    LinkOnly { url: Option<String>, reason: String },
    /// The number is not something to send (wrong characters or length).
    BadNumber,
    /// This client does not handle that carrier.
    Unsupported { service: Service },
    /// The service has no record of the number (yet).
    NotFound { service: Service },
    /// The key or credentials were refused.
    Auth { service: Service },
    /// Too many requests; the service may say how long to wait.
    RateLimited { service: Service, retry_after_secs: Option<u64> },
    /// A plan or quota limit, explained.
    Quota { service: Service, detail: String },
    /// Any other HTTP status.
    Http { service: Service, status: u16, detail: String },
    /// No answer at all (network, TLS, timeout).
    Network { service: Service, detail: String },
    /// An answer that could not be read.
    BadResponse { service: Service, detail: String },
}

impl fmt::Display for TrackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TrackError::LinkOnly { url: Some(url), reason } => write!(f, "{reason} Track it on the carrier's page: {url}"),
            TrackError::LinkOnly { url: None, reason } => f.write_str(reason),
            TrackError::BadNumber => f.write_str("that does not look like a tracking number (letters, digits and dashes only, 5 to 50 of them)"),
            TrackError::Unsupported { service } => write!(f, "{service} does not track this carrier here"),
            TrackError::NotFound { service } => write!(f, "{service} has no record of this number yet"),
            TrackError::Auth { service } => write!(f, "{service} refused the key; check keys.toml or the environment variables (the key itself is never shown)"),
            TrackError::RateLimited { service, retry_after_secs: Some(s) } => write!(f, "{service} says too many requests; try again in {s} s"),
            TrackError::RateLimited { service, retry_after_secs: None } => write!(f, "{service} says too many requests; try again later"),
            TrackError::Quota { service, detail } => write!(f, "{service} limit: {detail}"),
            TrackError::Http { service, status, detail } if detail.is_empty() => write!(f, "{service} answered HTTP {status}"),
            TrackError::Http { service, status, detail } => write!(f, "{service} answered HTTP {status}: {detail}"),
            TrackError::Network { service, detail } => write!(f, "could not reach {service}: {detail}"),
            TrackError::BadResponse { service, detail } => write!(f, "{service} sent an answer shop-hub could not read: {detail}"),
        }
    }
}

impl std::error::Error for TrackError {}

/// One carrier or aggregator API.
pub trait Tracker: Send + Sync {
    fn name(&self) -> &'static str;
    fn supports(&self, carrier: &Carrier) -> bool;
    /// Looks the number up. `number` is best given as [`Match::normalized`].
    fn track(&self, carrier: &Carrier, number: &str) -> Result<TrackResult, TrackError>;
}

/// Where a shipment's carrier came from. It decides whether Ship24 may be asked: each new number
/// spends one of a small monthly allowance (10 on the free plan), so it is never spent on a guess.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum CarrierFrom {
    /// Someone named it: the user (`--carrier`) or the merchant's email.
    Named,
    /// Read from the number's shape by [`detect()`].
    Number,
}

impl CarrierFrom {
    /// For a stored shipment, which keeps its carrier and number but not where the carrier came
    /// from: `Number` when [`detect_best`] gives that carrier for the number, otherwise `Named`
    /// (detection would not have chosen it, so the user or the email did).
    pub fn stored(carrier: &Carrier, number: &str) -> CarrierFrom {
        match detect_best(number) {
            Some(m) if m.carrier == *carrier => CarrierFrom::Number,
            _ => CarrierFrom::Named,
        }
    }
}

/// Whether Ship24 may spend a shipment on `number` for `carrier`: when a known carrier was named,
/// or when the number checks out for that carrier (a format of at least [`Confidence::Medium`]
/// with a right check digit). Never for a Low guess, a shape without a check digit, a wrong check
/// digit, or a phone or order number.
pub fn ship24_may_spend(carrier: &Carrier, number: &str, from: CarrierFrom) -> bool {
    match from {
        CarrierFrom::Named => !unknown_carrier(carrier),
        CarrierFrom::Number => detect(number).iter().any(|m| m.carrier == *carrier && m.confidence >= Confidence::Medium && m.check_digit_ok == Some(true)),
    }
}

/// The placeholder carrier `orders ingest` stores when neither the email nor the number says.
fn unknown_carrier(carrier: &Carrier) -> bool {
    matches!(carrier, Carrier::Other(name) if name.trim().is_empty() || name.trim().eq_ignore_ascii_case(shop_core::ingest::UNKNOWN_CARRIER))
}

/// The best service for a carrier with the keys present, or `None` (link only): the carrier's own
/// API first (UPS, FedEx, DHL), then Ship24, but only when [`ship24_may_spend`] says so. Amazon
/// Logistics never uses Ship24 (TBA numbers need the Amazon account; a Ship24 credit would be
/// wasted).
pub fn pick_tracker(carrier: &Carrier, number: &str, from: CarrierFrom, keys: &Keys) -> Option<Service> {
    let status = keys.status();
    choose(carrier, || ship24_may_spend(carrier, number, from), |s| status.contains(&(s, true)))
}

fn choose(carrier: &Carrier, ship24_ok: impl FnOnce() -> bool, has: impl Fn(Service) -> bool) -> Option<Service> {
    let direct = match carrier {
        Carrier::Ups => Some(Service::Ups),
        Carrier::Fedex => Some(Service::Fedex),
        Carrier::Dhl => Some(Service::Dhl),
        _ => None,
    };
    if let Some(s) = direct.filter(|s| has(*s)) {
        return Some(s);
    }
    match carrier {
        Carrier::AmazonLogistics => None,
        _ => (has(Service::Ship24) && ship24_ok()).then_some(Service::Ship24),
    }
}

/// Why Ship24 was not asked although its key is set (see [`ship24_may_spend`]).
fn ship24_held_back(carrier: &Carrier, number: &str, from: CarrierFrom) -> String {
    const SPEND: &str = "so shop-hub does not spend one of Ship24's monthly lookups on it; use the carrier's page.";
    let name = shop_core::alerts::carrier_name(carrier);
    if from == CarrierFrom::Named {
        return "The carrier is not known, so shop-hub does not spend one of Ship24's monthly lookups guessing; name the carrier if you know it.".into();
    }
    let n = normalize_keep_dash(number);
    match detect(number).into_iter().find(|m| m.carrier == *carrier) {
        None => format!("{n} does not look like a {name} tracking number, {SPEND}"),
        Some(m) if m.check_digit_ok == Some(false) => format!("{n} has the shape of a {} number but a wrong check digit, {SPEND}", m.format_name),
        Some(m) if m.check_digit_ok.is_none() => format!("{} numbers have no check digit to confirm {n} is one, {SPEND}", m.format_name),
        Some(m) => format!("{n} fits {} only as a guess (its shape is too plain), {SPEND}", m.format_name),
    }
}

/// Why USPS has no client.
pub const USPS_NO_CLIENT: &str = "USPS shares tracking data through its API only with the shipper that owns the package's Mailer ID (and parties it authorises) since 1 April 2026, so shop-hub cannot read it with your own key.";

/// Why a carrier gets a link rather than a status, for when [`pick_tracker`] says `None`.
pub fn link_only_reason(carrier: &Carrier) -> &'static str {
    match carrier {
        Carrier::Usps => "USPS shares tracking data through its API only with the shipper that owns the package's Mailer ID since 1 April 2026; a Ship24 key may still get it.",
        Carrier::AmazonLogistics => "Amazon has no public tracking API for its own deliveries; the status is in your Amazon orders.",
        Carrier::Ontrac => "OnTrac (which now runs LaserShip) has no self-serve tracking API; a Ship24 key would show status here.",
        Carrier::Ups => "No UPS or Ship24 key is set up, so only the UPS page can show the status.",
        Carrier::Fedex => "No FedEx or Ship24 key is set up, so only the FedEx page can show the status.",
        Carrier::Dhl => "No DHL or Ship24 key is set up, so only the DHL page can show the status.",
        Carrier::Other(_) => "No Ship24 key is set up, so only the carrier's page can show the status.",
    }
}

/// What every client shares: the HTTP client, the clock, the pacing gate and the quota ledger.
#[derive(Clone)]
pub struct Deps {
    pub http: Arc<dyn Http>,
    pub clock: Arc<dyn Clock>,
    pub gate: Arc<Gate>,
    pub ledger: Arc<dyn QuotaLedger>,
}

impl Deps {
    pub fn new(http: Arc<dyn Http>, clock: Arc<dyn Clock>, ledger: Arc<dyn QuotaLedger>) -> Deps {
        let gate = Arc::new(Gate::new(clock.clone()));
        Deps { http, clock, gate, ledger }
    }

    /// Sends through the gate, but only to `host` (the service's own API host).
    pub(crate) fn send(&self, req: &Request, host: &str, gap_ms: i64, service: Service, secrets: &[&str]) -> Result<Response, TrackError> {
        if req.host().as_deref() != Some(host) {
            return Err(TrackError::Network { service, detail: "refused: request to a host other than the service's own".into() });
        }
        self.gate.send(&*self.http, req, gap_ms.max(HOUSE_GAP_MS)).map_err(|e| TrackError::Network { service, detail: clean(&e, secrets) })
    }
}

/// The clients the user has keys for, sharing one HTTP client, clock, gate and ledger. Build it
/// once per run so tokens and pacing carry over between lookups.
pub struct Trackers {
    ship24: Option<ship24::Ship24>,
    dhl: Option<dhl::Dhl>,
    fedex: Option<fedex::Fedex>,
    ups: Option<ups::Ups>,
}

impl Trackers {
    pub fn new(keys: &Keys, deps: Deps) -> Trackers {
        Trackers {
            ship24: keys.ship24.clone().map(|k| ship24::Ship24::new(k, keys.ship24_monthly_shipments.unwrap_or(ship24::FREE_SHIPMENTS_PER_MONTH), deps.clone())),
            dhl: keys.dhl.clone().map(|k| dhl::Dhl::new(k, deps.clone())),
            fedex: keys.fedex.clone().map(|c| fedex::Fedex::new(c, deps.clone())),
            ups: keys.ups.clone().map(|c| ups::Ups::new(c, deps.clone())),
        }
    }

    /// Real HTTPS and the system clock. The quota ledger is required, never defaulted: quotas
    /// (Ship24's shipments a month, DHL's calls a day) only hold across runs when `ledger` keeps
    /// its counts on disk (the CLI's database ledger). [`MemoryLedger`] forgets them at exit.
    pub fn live(keys: &Keys, ledger: Arc<dyn QuotaLedger>) -> Trackers {
        Trackers::new(keys, Deps::new(Arc::new(UreqHttp::new()), Arc::new(SystemClock), ledger))
    }

    pub fn get(&self, service: Service) -> Option<&dyn Tracker> {
        match service {
            Service::Ship24 => self.ship24.as_ref().map(|t| t as &dyn Tracker),
            Service::Dhl => self.dhl.as_ref().map(|t| t as &dyn Tracker),
            Service::Fedex => self.fedex.as_ref().map(|t| t as &dyn Tracker),
            Service::Ups => self.ups.as_ref().map(|t| t as &dyn Tracker),
        }
    }

    /// The client [`pick_tracker`] would choose for this number, if its key is present. For a
    /// stored shipment, `from` is [`CarrierFrom::stored`].
    pub fn pick(&self, carrier: &Carrier, number: &str, from: CarrierFrom) -> Option<&dyn Tracker> {
        choose(carrier, || ship24_may_spend(carrier, number, from), |s| self.get(s).is_some()).and_then(|s| self.get(s))
    }

    /// Why [`Trackers::pick`] found no client: the plain [`link_only_reason`], or why Ship24 was
    /// held back although its key is set.
    pub fn link_only_reason(&self, carrier: &Carrier, number: &str, from: CarrierFrom) -> String {
        let held_back = self.ship24.is_some() && !matches!(carrier, Carrier::AmazonLogistics) && !ship24_may_spend(carrier, number, from);
        if held_back {
            ship24_held_back(carrier, number, from)
        } else {
            link_only_reason(carrier).to_string()
        }
    }

    /// Looks the number up with the best client, or says to use the link
    /// ([`TrackError::LinkOnly`]) when there is none.
    pub fn track(&self, carrier: &Carrier, number: &str, from: CarrierFrom) -> Result<TrackResult, TrackError> {
        match self.pick(carrier, number, from) {
            Some(t) => t.track(carrier, number),
            None => Err(TrackError::LinkOnly { url: tracking_url(carrier, &normalize_keep_dash(number)), reason: self.link_only_reason(carrier, number, from) }),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Shared by the clients
// ---------------------------------------------------------------------------------------------

/// Removes secrets and control characters and caps the length of anything shown to the user.
pub(crate) fn clean(detail: &str, secrets: &[&str]) -> String {
    let mut s = detail.to_string();
    for secret in secrets.iter().filter(|s| !s.is_empty()) {
        s = s.replace(secret, "<redacted>");
    }
    let s: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let s = s.trim();
    match s.char_indices().nth(200) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

/// The most characters a carrier's words keep: an event's description and `carrier_says`
/// (`shop_core::valid::MAX_TITLE`, the shipment's `last_event`).
pub const MAX_WORDS: usize = 300;
/// The most characters an event's place keeps (`shop_core::valid::MAX_NAME`).
pub const MAX_PLACE: usize = 200;
// Never more than the database takes.
const _: () = assert!(MAX_WORDS <= shop_core::valid::MAX_TITLE && MAX_WORDS <= shop_core::valid::MAX_NOTE && MAX_PLACE <= shop_core::valid::MAX_NAME);

/// Words for a status, for events and answers that come without any.
pub fn status_label(status: ShipStatus) -> &'static str {
    match status {
        ShipStatus::Unknown => "Status update",
        ShipStatus::LabelCreated => "Label created",
        ShipStatus::InTransit => "In transit",
        ShipStatus::OutForDelivery => "Out for delivery",
        ShipStatus::Delivered => "Delivered",
        ShipStatus::Exception => "Delivery problem",
        ShipStatus::ReturnToSender => "Returning to sender",
    }
}

/// Carrier text made safe to show and store: control characters, newlines, line separators and
/// bidi controls become spaces, runs of spaces become one, and the result is cut to `max`
/// characters (on a character boundary, ending in `…` when cut).
pub(crate) fn tidy(s: &str, max: usize) -> String {
    let odd = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
    let spaced: String = s.chars().map(|c| if odd(c) { ' ' } else { c }).collect();
    let joined = spaced.split_whitespace().collect::<Vec<_>>().join(" ");
    match joined.char_indices().nth(max) {
        Some(_) => {
            let mut out: String = joined.chars().take(max.saturating_sub(1)).collect();
            out.truncate(out.trim_end().len());
            out.push('…');
            out
        }
        None => joined,
    }
}

/// Every client's answer passes through here before it leaves the crate, so the database takes it
/// as-is: words tidied and capped ([`MAX_WORDS`], [`MAX_PLACE`]), an event without words gets its
/// status label, an empty place is none, and events before 1970 (which the database refuses) are
/// dropped.
pub(crate) fn finish(mut r: TrackResult) -> TrackResult {
    r.events.retain(|e| e.at >= 0);
    for e in &mut r.events {
        e.description = tidy(&e.description, MAX_WORDS);
        if e.description.is_empty() {
            e.description = status_label(e.status).to_string();
        }
        e.location = e.location.as_deref().map(|l| tidy(l, MAX_PLACE)).filter(|l| !l.is_empty());
    }
    r.carrier_says = tidy(&r.carrier_says, MAX_WORDS);
    if r.carrier_says.is_empty() {
        r.carrier_says = status_label(r.status).to_string();
    }
    r
}

fn normalize_keep_dash(number: &str) -> String {
    number.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_uppercase).collect()
}

/// The number as sent to a service: whitespace dropped, upper-case, only `A-Z 0-9 -`, 5 to 50
/// characters (Ship24's limit is 50; UPS's 7 to 34 is left to UPS).
pub(crate) fn check_number(number: &str) -> Result<String, TrackError> {
    let n = normalize_keep_dash(number);
    let ok = (5..=50).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'-');
    if ok {
        Ok(n)
    } else {
        Err(TrackError::BadNumber)
    }
}

/// `Retry-After` in whole seconds (an HTTP date is ignored).
pub(crate) fn retry_after(resp: &Response) -> Option<u64> {
    resp.header("Retry-After").and_then(|v| v.trim().parse().ok())
}

/// The usual statuses: 401/403 key refused, 404 not found, 429 slow down, else HTTP n.
pub(crate) fn status_error(service: Service, resp: &Response, detail: String) -> TrackError {
    match resp.status {
        401 | 403 => TrackError::Auth { service },
        404 => TrackError::NotFound { service },
        429 => TrackError::RateLimited { service, retry_after_secs: retry_after(resp) },
        status => TrackError::Http { service, status, detail },
    }
}

pub(crate) fn json(body: &[u8]) -> Result<Value, String> {
    serde_json::from_slice(body).map_err(|e| format!("not JSON (line {}, column {})", e.line(), e.column()))
}

/// A non-empty string at a JSON pointer.
pub(crate) fn text<'a>(v: &'a Value, pointer: &str) -> Option<&'a str> {
    v.pointer(pointer).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

/// Case-insensitive lookup in a status table.
pub(crate) fn lookup(table: &[(&str, ShipStatus)], key: Option<&str>) -> Option<ShipStatus> {
    let key = key?.trim();
    table.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, s)| *s)
}

/// Events newest first; the instant is enough to order them.
pub(crate) fn newest_first(events: &mut [TrackingEvent]) {
    events.sort_by_key(|e| std::cmp::Reverse(e.at));
}

pub(crate) fn join_place(parts: &[Option<&str>]) -> Option<String> {
    let parts: Vec<&str> = parts.iter().flatten().copied().collect();
    (!parts.is_empty()).then(|| parts.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(ship24: bool, dhl: bool, fedex: bool, ups: bool) -> Keys {
        let creds = || Some(ClientCreds { client_id: Secret::new("id").unwrap(), client_secret: Secret::new("secret").unwrap() });
        Keys {
            ship24: ship24.then(|| Secret::new("k").unwrap()),
            ship24_monthly_shipments: None,
            dhl: dhl.then(|| Secret::new("k").unwrap()),
            fedex: if fedex { creds() } else { None },
            ups: if ups { creds() } else { None },
        }
    }

    #[test]
    fn picking_prefers_the_carrier_then_ship24() {
        // Named carriers, so the Ship24 rule (tested below) does not get in the way.
        let pick = |c: &Carrier, k: &Keys| pick_tracker(c, "1Z5R89390357567127", CarrierFrom::Named, k);
        let all = keys(true, true, true, true);
        assert_eq!(pick(&Carrier::Ups, &all), Some(Service::Ups));
        assert_eq!(pick(&Carrier::Fedex, &all), Some(Service::Fedex));
        assert_eq!(pick(&Carrier::Dhl, &all), Some(Service::Dhl));
        assert_eq!(pick(&Carrier::Usps, &all), Some(Service::Ship24));
        assert_eq!(pick(&Carrier::Ontrac, &all), Some(Service::Ship24));
        assert_eq!(pick(&Carrier::Other("China Post".into()), &all), Some(Service::Ship24));
        assert_eq!(pick(&Carrier::AmazonLogistics, &all), None);
        let only_ship24 = keys(true, false, false, false);
        assert_eq!(pick(&Carrier::Ups, &only_ship24), Some(Service::Ship24));
        let none = Keys::default();
        for c in [Carrier::Ups, Carrier::Usps, Carrier::Fedex, Carrier::Dhl, Carrier::AmazonLogistics, Carrier::Ontrac, Carrier::Other("x".into())] {
            assert_eq!(pick(&c, &none), None, "{c:?}");
        }
        assert_eq!(pick(&Carrier::Usps, &keys(false, true, true, true)), None, "USPS has no client of its own");
    }

    #[test]
    fn ship24_needs_a_checked_number_or_a_named_carrier() {
        use CarrierFrom::{Named, Number};
        let ship24 = keys(true, false, false, false);
        // Shapes whose check digit is right may spend one of Ship24's monthly shipments.
        assert_eq!(pick_tracker(&Carrier::Usps, "9400111206206406260787", Number, &ship24), Some(Service::Ship24), "High");
        assert_eq!(pick_tracker(&Carrier::Fedex, "986578788855", Number, &ship24), Some(Service::Ship24), "Medium, right check digit");
        // Guesses never do: a Low match, a shape without a check digit, a wrong check digit, a
        // phone number, an eBay order number, a carrier the number does not fit.
        for (carrier, n) in [
            (Carrier::Dhl, "60120172242323"),
            (Carrier::Ontrac, "LX17635036"),
            (Carrier::Ups, "1Z5R89390357567128"),
            (Carrier::Dhl, "212-555-0125"),
            (Carrier::Fedex, "12-34567-89012"),
            (Carrier::Fedex, "9400111206206406260787"),
        ] {
            assert_eq!(pick_tracker(&carrier, n, Number, &ship24), None, "{carrier:?} {n}");
        }
        // A carrier someone named is their call...
        assert_eq!(pick_tracker(&Carrier::Dhl, "60120172242323", Named, &ship24), Some(Service::Ship24));
        assert_eq!(pick_tracker(&Carrier::Ontrac, "LX17635036", Named, &ship24), Some(Service::Ship24));
        // ...but "Unknown carrier" was named by nobody.
        let unknown = Carrier::Other(shop_core::ingest::UNKNOWN_CARRIER.into());
        assert_eq!(pick_tracker(&unknown, "60120172242323", Named, &ship24), None);
        // The carrier's own API is not metered per shipment: the rule is Ship24's only.
        assert_eq!(pick_tracker(&Carrier::Dhl, "60120172242323", Number, &keys(true, true, false, false)), Some(Service::Dhl));
    }

    #[test]
    fn stored_shipments_say_where_their_carrier_came_from() {
        // Detection gives this carrier: it came from the number.
        assert_eq!(CarrierFrom::stored(&Carrier::Usps, "9400111206206406260787"), CarrierFrom::Number);
        assert_eq!(CarrierFrom::stored(&Carrier::Ontrac, "LX17635036"), CarrierFrom::Number);
        // Detection would not have chosen it: the user or the email named it.
        assert_eq!(CarrierFrom::stored(&Carrier::Dhl, "60120172242323"), CarrierFrom::Named);
        assert_eq!(CarrierFrom::stored(&Carrier::Other("China Post".into()), "9400111206206406260787"), CarrierFrom::Named);

        let k = testkit::kit();
        let t = Trackers::new(&keys(true, false, false, false), k.deps.clone());
        let from = CarrierFrom::stored(&Carrier::Ontrac, "LX17635036");
        assert!(t.pick(&Carrier::Ontrac, "LX17635036", from).is_none());
        let err = t.track(&Carrier::Ontrac, "LX17635036", from).unwrap_err();
        let TrackError::LinkOnly { url, reason } = &err else { panic!("{err:?}") };
        assert!(url.as_deref().is_some_and(|u| u.contains("LX17635036")), "{url:?}");
        assert!(reason.contains("no check digit") && reason.contains("Ship24"), "{reason}");
        assert_eq!(t.link_only_reason(&Carrier::Ontrac, "LX17635036", from), *reason);
        let phone = t.link_only_reason(&Carrier::Dhl, "212-555-0125", CarrierFrom::Number);
        assert!(phone.contains("does not look like a DHL tracking number"), "{phone}");
        let unknown = t.link_only_reason(&Carrier::Other(shop_core::ingest::UNKNOWN_CARRIER.into()), "60120172242323", CarrierFrom::Named);
        assert!(unknown.contains("carrier is not known"), "{unknown}");
        assert!(k.http.requests().is_empty(), "no Ship24 shipment spent on a guess");
        // Without a Ship24 key the plain reason stands.
        let none = Trackers::new(&Keys::default(), k.deps.clone());
        assert_eq!(none.link_only_reason(&Carrier::Usps, "9400111206206406260787", CarrierFrom::Number), link_only_reason(&Carrier::Usps));
    }

    #[test]
    fn without_keys_tracking_says_use_the_link() {
        let fake = Arc::new(FakeHttp::new());
        let t = Trackers::new(&Keys::default(), Deps::new(fake.clone(), Arc::new(FakeClock::at(0)), Arc::new(MemoryLedger::new())));
        let err = t.track(&Carrier::Usps, "9400 1112 0620 6406 2607 87", CarrierFrom::Number).unwrap_err();
        let TrackError::LinkOnly { url, reason } = &err else { panic!("{err:?}") };
        assert_eq!(url.as_deref(), Some("https://tools.usps.com/go/TrackConfirmAction?tLabels=9400111206206406260787"));
        assert!(reason.contains("1 April 2026"));
        assert!(err.to_string().contains("https://tools.usps.com/"));
        assert!(fake.requests().is_empty());
        assert!(t.pick(&Carrier::Ups, "1Z5R89390357567127", CarrierFrom::Number).is_none());
    }

    #[test]
    fn registry_builds_only_keyed_clients() {
        let deps = Deps::new(Arc::new(FakeHttp::new()), Arc::new(FakeClock::at(0)), Arc::new(MemoryLedger::new()));
        let t = Trackers::new(&keys(false, true, false, true), deps);
        let pick = |c: &Carrier| t.pick(c, "1Z5R89390357567127", CarrierFrom::Named).map(|t| t.name());
        assert_eq!(pick(&Carrier::Dhl), Some("DHL"));
        assert_eq!(pick(&Carrier::Ups), Some("UPS"));
        assert!(pick(&Carrier::Fedex).is_none());
        assert!(t.get(Service::Ship24).is_none());
    }

    #[test]
    fn live_counts_quotas_in_the_ledger_it_is_given() {
        let ledger: Arc<dyn QuotaLedger> = Arc::new(MemoryLedger::new());
        let t = Trackers::live(&keys(true, true, false, false), ledger.clone());
        let given = Arc::as_ptr(&ledger).cast::<()>();
        assert_eq!(Arc::as_ptr(&t.ship24.as_ref().unwrap().deps.ledger).cast::<()>(), given, "Ship24's monthly count");
        assert_eq!(Arc::as_ptr(&t.dhl.as_ref().unwrap().deps.ledger).cast::<()>(), given, "DHL's daily count");
    }

    #[test]
    fn detected_usps_number_goes_through_ship24_when_keyed() {
        let k = testkit::kit();
        k.http.push(200, r#"{"data":{"trackings":[{"shipment":{"statusMilestone":"in_transit","delivery":{}},"events":[],"statistics":{"timestamps":{}}}]}}"#);
        let t = Trackers::new(&keys(true, false, false, false), k.deps.clone());
        let m = detect_best("420 11213 92 6129098349792366623 8").unwrap();
        let r = t.track(&m.carrier, &m.normalized, CarrierFrom::Number).unwrap();
        assert_eq!(r.status, ShipStatus::InTransit);
        let sent = String::from_utf8(k.http.requests()[0].body.clone().unwrap()).unwrap();
        assert_eq!(sent, r#"{"trackingNumber":"9261290983497923666238"}"#, "routing prefix dropped before sending");
    }

    #[test]
    fn clean_scrubs_secrets_and_caps_length() {
        assert_eq!(clean("bad key ABC123 here\n", &["ABC123"]), "bad key <redacted> here");
        assert!(clean(&"x".repeat(500), &[]).chars().count() <= 201);
        assert_eq!(clean("a\u{7}b", &[""]), "a b");
    }

    #[test]
    fn tidy_cuts_on_a_character_boundary_and_flattens_lines() {
        for unit in ["é", "東", "📦", "e\u{301}"] {
            let t = tidy(&unit.repeat(400), 300);
            assert_eq!(t.chars().count(), 300, "{unit}");
            assert!(t.ends_with('…'));
        }
        assert_eq!(tidy("a\r\n\tb\u{7}\u{2028}c\u{202E}d  ", 300), "a b c d");
        assert_eq!(tidy("short", 300), "short");
        assert_eq!(tidy(&"x".repeat(300), 300), "x".repeat(300), "exactly at the cap is kept whole");
        assert_eq!(tidy("\u{0}\n ", 300), "");
    }

    #[test]
    fn an_answer_without_words_still_says_something() {
        let r = finish(TrackResult {
            status: ShipStatus::OutForDelivery,
            eta: None,
            delivered_on: None,
            events: vec![TrackingEvent { at: 0, status: ShipStatus::Exception, location: Some(" \n ".into()), description: String::new() }],
            carrier_says: "\u{7}".into(),
        });
        assert_eq!(r.carrier_says, "Out for delivery");
        assert_eq!((r.events[0].description.as_str(), r.events[0].location.as_deref()), ("Delivery problem", None));
    }

    #[test]
    fn numbers_sent_to_services_are_checked() {
        assert_eq!(check_number(" 1z5r 8939 0357 5671 27 ").unwrap(), "1Z5R89390357567127");
        assert_eq!(check_number("1LS7119013618127-1").unwrap(), "1LS7119013618127-1");
        for bad in ["", "1234", "1Z5R/8939", "1Z5R8939?x=1", &"9".repeat(51), "ÄBC12345"] {
            assert_eq!(check_number(bad), Err(TrackError::BadNumber), "{bad}");
        }
    }

    #[test]
    fn errors_read_well() {
        let e = TrackError::RateLimited { service: Service::Dhl, retry_after_secs: Some(30) };
        assert_eq!(e.to_string(), "DHL says too many requests; try again in 30 s");
        assert!(TrackError::Auth { service: Service::Ups }.to_string().contains("never shown"));
    }
}
