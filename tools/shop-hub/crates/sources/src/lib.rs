//! shop-hub's polite, read-only product reader.
//!
//! - [`Polite`]: every request to a store goes through it (robots.txt first, 5 s per host, one
//!   429 waited out, a full stop at bot checks). Host manners persist through [`HostState`].
//! - [`Polite::read_product`] / [`read_product`]: one product read, routed by the link: Shopify's
//!   `/products/<handle>.js`, WooCommerce's Store API, or the page's JSON-LD / Open Graph data.
//!   Amazon is never fetched.
//! - [`ucp::Ucp`]: Shopify's UCP catalog (Global Catalog `find`, a store's search/lookup/product),
//!   read tools only, results live for at most 10 minutes and never stored.
//! - [`ebay::ebay_offers`]: eBay offers through buy-check's Browse API client and the user's keys.
//! - [`Stop`]: why a read stopped, with what the user can do instead.
//!
//! Nothing here buys, adds to a cart, signs in, posts a form or gets around a store's "no".

pub mod ebay;
pub mod html;
pub mod http;
pub mod jsonld;
pub mod money;
pub mod pick;
pub mod polite;
pub mod read;
pub mod shopify;
pub mod stop;
pub mod ucp;
pub mod woo;

pub use gift_check_fetch::{Clock, FakeClock, Response, SystemClock, Transport};
pub use http::{Http, Web};
pub use polite::{next_slot, site_key, site_key_of, Fetched, HostRecord, HostState, Manners, MemoryHostState, Polite, RobotsCache, MAX_CRAWL_DELAY_MS};
pub use read::{CurrencyProbes, DbCurrencyProbes, Read, Route, CURRENCY_PROBE_EVERY_MS};
pub use stop::Stop;

use shop_core::model::{ProductSnapshot, StoreKind};

/// One product read through `polite` (see [`Polite::read_product`]).
pub fn read_product(polite: &mut Polite, url: &str, variant: Option<&str>, kind_hint: Option<StoreKind>) -> Result<ProductSnapshot, Stop> {
    polite.read_product(url, variant, kind_hint)
}

#[cfg(test)]
mod testkit;
#[cfg(test)]
mod tests;
