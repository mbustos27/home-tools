//! shop-hub core: the shared model, storage (SQLite), deadlines, offer ranking and alert rules.
//! No network code lives here; a test in this crate keeps it that way.
//!
//! - [`model`]: the types every crate speaks in (money in cents, instants in ms, dates as text).
//! - [`db`]: the repository over `%APPDATA%\shop-hub\shop.db` ([`Db`]), including per-host
//!   manners for the fetcher ([`HostStateStore`]).
//! - [`ingest`]: `orders.json` and `offers.json` in, validated, all or nothing.
//! - [`deadlines`]: return and warranty dates from order and delivery dates.
//! - [`rank`]: offers ordered by real total, with reasons.
//! - [`alerts`]: when a read, a delivery or a date becomes an alert (once per key).
//! - [`date`], [`money`], [`valid`], [`jitter`], [`paths`], [`error`]: helpers.

pub mod alerts;
pub mod date;
pub mod db;
pub mod deadlines;
pub mod error;
/// Holiday return dates: inbox-ledger's own std-only file, so the two tools cannot disagree.
#[path = "../../../../inbox-ledger/src/holidays.rs"]
pub mod holidays;
pub mod ingest;
pub mod jitter;
pub mod model;
pub mod money;
pub mod paths;
pub mod rank;
pub mod valid;

pub use db::{Db, HostStateStore, Upsert};
pub use error::{Error, Result};

/// The one honest identity shop-hub uses on every request it makes.
pub const USER_AGENT: &str = concat!("shop-hub/", env!("CARGO_PKG_VERSION"), " (personal shopping manager; one user; read-only)");
/// The robots.txt user-agent token shop-hub obeys (plus the `*` group).
pub const UA_TOKEN: &str = "shop-hub";
