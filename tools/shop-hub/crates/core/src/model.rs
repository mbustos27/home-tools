//! The shared data model. Every other crate speaks in these types.
//!
//! Conventions (keep them):
//! - Money is integer cents (`Cents`) plus an ISO 4217 `currency` where it matters. Never f64.
//! - Instants are Unix milliseconds (`Ms`). Calendar dates are `YYYY-MM-DD` strings (`Date`),
//!   in the user's local calendar, because deadlines are about days, not instants.
//! - `None` means "not known", never zero. An unknown shipping cost is `None`, not `Some(0)`.
//! - Changes here are additive only (new fields get `#[serde(default)]`), so stored JSON and
//!   other crates keep working.

use serde::{Deserialize, Serialize};

pub type Cents = i64;
pub type Ms = i64;
pub type Date = String;

/// ISO 4217 `XXX` ("no currency"): what a read stores when the page does not state its currency.
/// Such prices are shown but never compared (no target or drop alerts), because a guess could be
/// wrong.
pub const CURRENCY_NOT_STATED: &str = "XXX";

// ---------------------------------------------------------------------------------------------
// Stores and product reads
// ---------------------------------------------------------------------------------------------

/// What kind of store a URL belongs to, which decides how it is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StoreKind {
    /// Shopify storefront: `/products/{handle}.js`, or the store's UCP endpoint.
    Shopify,
    /// WooCommerce: the public Store API (`/wp-json/wc/store/v1/products`).
    WooCommerce,
    /// eBay: the Browse API with the user's own app keys (via buy-check's eBay crate).
    Ebay,
    /// Amazon: never fetched. The user pastes facts; buy-check's extension reads pages.
    Amazon,
    /// Anything else: schema.org Product/Offer JSON-LD or Open Graph product tags on the page.
    Other,
}

/// How a product read was obtained, so every price can say where it came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReadSource {
    ShopifyProductJs,
    ShopifyUcp,
    ShopifyCatalog,
    WooStoreApi,
    JsonLd,
    OpenGraph,
    EbayBrowse,
    /// Typed or pasted by the user, or written by a research agent from a page it read.
    Manual,
}

/// One read of one product (and, when chosen, one variant) at one moment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProductSnapshot {
    pub title: String,
    /// The variant this snapshot describes, e.g. "Matte Black". None when the product has one.
    #[serde(default)]
    pub variant: Option<String>,
    pub price_cents: Option<Cents>,
    /// The "was" price a store shows next to a sale price.
    #[serde(default)]
    pub compare_at_cents: Option<Cents>,
    pub currency: String,
    /// None when the store does not say.
    pub in_stock: Option<bool>,
    #[serde(default)]
    pub image_url: Option<String>,
    /// The canonical product page.
    pub url: String,
    pub source: ReadSource,
    pub read_at: Ms,
}

// ---------------------------------------------------------------------------------------------
// Watchlist and price history
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WatchItem {
    pub id: i64,
    pub title: String,
    /// The product page as the user gave it (normalised: https, no tracking query).
    pub url: String,
    pub store_host: String,
    pub kind: StoreKind,
    /// Which variant to follow, matched against variant titles case-insensitively.
    #[serde(default)]
    pub variant: Option<String>,
    /// Alert when the price is at or below this.
    #[serde(default)]
    pub target_cents: Option<Cents>,
    /// Alert when it comes back in stock.
    #[serde(default = "yes")]
    pub alert_on_restock: bool,
    /// Hours between automatic checks. Never below MIN_CHECK_HOURS.
    pub check_every_hours: u32,
    #[serde(default)]
    pub next_check_at: Option<Ms>,
    pub added_at: Ms,
    #[serde(default)]
    pub notes: String,
    #[serde(default = "yes")]
    pub active: bool,
}

/// One product read per item check is the whole budget: a watchlist never crawls a store.
pub const MIN_CHECK_HOURS: u32 = 6;

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PricePoint {
    pub item_id: i64,
    pub at: Ms,
    pub price_cents: Option<Cents>,
    #[serde(default)]
    pub compare_at_cents: Option<Cents>,
    pub currency: String,
    pub in_stock: Option<bool>,
    pub source: ReadSource,
}

// ---------------------------------------------------------------------------------------------
// Best real price across stores
// ---------------------------------------------------------------------------------------------

/// How sure we are that a seller sells the genuine article.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Authorized {
    /// The maker's own store.
    Maker,
    /// On the maker's published dealer list.
    Listed,
    /// An established retailer, but no dealer list confirms it.
    Unknown,
    /// Signs of a fake or grey-market seller (price far below others, marketplace seller, ...).
    Doubtful,
}

/// One store's offer for the thing being compared (a "group", e.g. "lamp9-solid-black").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Offer {
    #[serde(default)]
    pub id: i64,
    pub group: String,
    pub store_name: String,
    pub store_host: String,
    pub url: String,
    /// What exactly this listing is (size, edition, colour), as the page says it.
    #[serde(default)]
    pub listing: String,
    pub price_cents: Cents,
    pub currency: String,
    /// None = unknown (shown at checkout). Some(0) = free.
    #[serde(default)]
    pub shipping_cents: Option<Cents>,
    /// Free shipping from this order total, when the store states one.
    #[serde(default)]
    pub free_shipping_over_cents: Option<Cents>,
    /// A code seen on the page. Never guessed, never tested at checkout.
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub code_pct_off: Option<u8>,
    /// A price that needs an account or membership the user would have to create themselves.
    #[serde(default)]
    pub member_price_cents: Option<Cents>,
    #[serde(default)]
    pub in_stock: Option<bool>,
    /// Return window in days; None = not stated.
    #[serde(default)]
    pub return_days: Option<u32>,
    /// True when the window runs from delivery rather than from the order.
    #[serde(default)]
    pub return_from_delivery: bool,
    #[serde(default)]
    pub return_note: String,
    pub authorized: Authorized,
    pub seen_at: Ms,
    #[serde(default)]
    pub notes: String,
}

/// An offer with its best known total and the reasons for its rank.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RankedOffer {
    pub offer: Offer,
    /// Price after the visible code (not member prices), plus shipping when known.
    pub total_cents: Cents,
    /// True when shipping is unknown, so the real total is higher.
    pub plus_shipping: bool,
    pub reasons: Vec<String>,
}

// ---------------------------------------------------------------------------------------------
// Orders, packages and tracking
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderItem {
    pub title: String,
    #[serde(default = "one")]
    pub qty: u32,
    #[serde(default)]
    pub price_cents: Option<Cents>,
}

fn one() -> u32 {
    1
}

/// An order, normally read by Claude from a receipt email (see docs/SCAN.md) and ingested.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Order {
    #[serde(default)]
    pub id: i64,
    /// Stable identity: `order:<merchant-host>:<order-no>` (or `...:<date>:<total>` when the
    /// email has no number). Ingesting the same key again updates, never duplicates.
    pub key: String,
    pub merchant: String,
    #[serde(default)]
    pub merchant_host: Option<String>,
    #[serde(default)]
    pub order_no: Option<String>,
    #[serde(default)]
    pub ordered_on: Option<Date>,
    #[serde(default)]
    pub total_cents: Option<Cents>,
    #[serde(default = "usd")]
    pub currency: String,
    #[serde(default)]
    pub items: Vec<OrderItem>,
    /// Return window in days and whether it counts from delivery (most stores) or the order.
    #[serde(default)]
    pub return_days: Option<u32>,
    #[serde(default = "yes")]
    pub return_from_delivery: bool,
    #[serde(default)]
    pub return_note: String,
    #[serde(default)]
    pub warranty_months: Option<u32>,
    /// Where it came from: "gmail-scan", "manual", ...
    pub source: String,
    /// The email's message id, for finding it again. Never the email text.
    #[serde(default)]
    pub email_ref: Option<String>,
}

fn usd() -> String {
    "USD".into()
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Carrier {
    Ups,
    Usps,
    Fedex,
    Dhl,
    AmazonLogistics,
    Ontrac,
    Other(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ShipStatus {
    Unknown,
    LabelCreated,
    InTransit,
    OutForDelivery,
    Delivered,
    /// Delay, failed attempt, damage, held: something the user may need to act on.
    Exception,
    ReturnToSender,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Shipment {
    #[serde(default)]
    pub id: i64,
    pub tracking_no: String,
    pub carrier: Carrier,
    #[serde(default)]
    pub order_key: Option<String>,
    pub status: ShipStatus,
    #[serde(default)]
    pub eta: Option<Date>,
    #[serde(default)]
    pub delivered_on: Option<Date>,
    #[serde(default)]
    pub last_event: Option<String>,
    #[serde(default)]
    pub last_checked_at: Option<Ms>,
    /// The carrier's public tracking page for this number.
    pub link: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackingEvent {
    pub at: Ms,
    pub status: ShipStatus,
    #[serde(default)]
    pub location: Option<String>,
    pub description: String,
}

// ---------------------------------------------------------------------------------------------
// Deadlines (returns, warranties)
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DeadlineKind {
    Return,
    Warranty,
    /// A store's price-adjustment window (refund of the difference if the price drops).
    PriceAdjust,
    Custom,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Deadline {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub order_key: Option<String>,
    pub kind: DeadlineKind,
    pub due_on: Date,
    /// True while the date is a guess (e.g. counted from the order because delivery is unknown).
    /// Recomputed when the delivery date arrives.
    pub estimated: bool,
    pub what: String,
    #[serde(default)]
    pub done: bool,
}

// ---------------------------------------------------------------------------------------------
// Alerts
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AlertKind {
    PriceDrop,
    BelowTarget,
    BackInStock,
    Delivered,
    ShipmentProblem,
    DeadlineSoon,
    /// A check stopped on purpose: bot check, robots.txt, 429, Retry-After. Says what the user
    /// can do instead (open the page themselves).
    CheckStopped,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Alert {
    #[serde(default)]
    pub id: i64,
    pub kind: AlertKind,
    pub at: Ms,
    pub title: String,
    pub body: String,
    /// Dedupe key: the same key never alerts twice (e.g. `below-target:<item>:<price>`).
    pub key: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub seen: bool,
}

// ---------------------------------------------------------------------------------------------
// Per-host manners (added for storage; the sources crate reads and writes it through
// `shop_core::db::HostStateStore`)
// ---------------------------------------------------------------------------------------------

/// What shop-hub remembers about one store host between runs, so later runs keep the same
/// manners: spacing, Retry-After, a bot-check stop, and the cached robots.txt (RFC 9309: at most
/// 24 h old). It carries everything `shop_sources`' per-host record does, so the two map 1:1.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct HostState {
    /// Lower-case host name, e.g. `example-store.com` (or `host:port`).
    pub host: String,
    /// When the last request to this host started.
    #[serde(default)]
    pub last_request_ms: Option<Ms>,
    /// The gap to keep between requests (at least 5 s; more when Crawl-delay asks).
    #[serde(default)]
    pub gap_ms: Option<Ms>,
    /// No request before this instant (a remembered Retry-After or 429, at most a day ahead).
    #[serde(default)]
    pub retry_not_before_ms: Option<Ms>,
    /// A bot check / CAPTCHA / challenge was met: the host is left alone until this instant.
    #[serde(default)]
    pub blocked_until_ms: Option<Ms>,
    /// What the store answered when it was blocked, in plain words.
    #[serde(default)]
    pub blocked_why: Option<String>,
    /// The robots.txt body last read. `None` with `robots_fetched_ms` set: the host has no
    /// robots.txt (a 4xx), so everything is allowed. Both `None`: never read.
    #[serde(default)]
    pub robots_text: Option<String>,
    /// When robots.txt was last read.
    #[serde(default)]
    pub robots_fetched_ms: Option<Ms>,
}
