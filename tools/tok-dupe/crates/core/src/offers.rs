//! AliExpress results, for when the official affiliate API is set up. Until then the search
//! links do the work and this reports "API key pending". The live client plugs in behind
//! `ProductSearch`; tests use `Fake`.

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Offer {
    pub title: String,
    pub url: String,
    pub price_cents: u64,
    /// None when the listing does not state shipping to the person's address.
    pub shipping_cents: Option<u64>,
    pub rating_pct: Option<u8>,
    pub sales_30d: Option<u32>,
}

impl Offer {
    pub fn total_cents(&self) -> Option<u64> {
        self.shipping_cents.map(|s| s + self.price_cents)
    }

    /// "$14.98 total" or "$12.99 + shipping unknown". Unknown shipping is never shown as free.
    pub fn total_text(&self) -> String {
        match self.total_cents() {
            Some(t) => format!("{} total", money(t)),
            None => format!("{} + shipping unknown", money(self.price_cents)),
        }
    }
}

pub fn money(cents: u64) -> String {
    format!("${}.{:02}", cents / 100, cents % 100)
}

pub trait ProductSearch {
    fn search(&self, query: &str) -> Result<Vec<Offer>, SearchError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchError {
    /// No AliExpress API key is set up yet.
    KeyPending,
    Failed(String),
}

impl std::fmt::Display for SearchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SearchError::KeyPending => f.write_str("AliExpress API: key pending. Results open in the browser from the search links."),
            SearchError::Failed(e) => write!(f, "AliExpress search failed: {e}"),
        }
    }
}

/// The source used until an AliExpress app key is approved.
pub struct Pending;

impl ProductSearch for Pending {
    fn search(&self, _query: &str) -> Result<Vec<Offer>, SearchError> {
        Err(SearchError::KeyPending)
    }
}

/// Recorded results, for tests.
pub struct Fake(pub Vec<Offer>);

impl ProductSearch for Fake {
    fn search(&self, _query: &str) -> Result<Vec<Offer>, SearchError> {
        Ok(self.0.clone())
    }
}

/// Lowest known total first; listings with unknown shipping after them, by price.
pub fn rank(mut offers: Vec<Offer>) -> Vec<Offer> {
    offers.sort_by_key(|o| (o.total_cents().is_none(), o.total_cents().unwrap_or(o.price_cents)));
    offers
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(title: &str, price: u64, ship: Option<u64>) -> Offer {
        Offer { title: title.into(), url: format!("https://www.aliexpress.com/item/{price}.html"), price_cents: price, shipping_cents: ship, rating_pct: None, sales_30d: None }
    }

    #[test]
    fn unknown_shipping_is_shown_as_unknown_and_ranked_after_known_totals() {
        let ranked = rank(Fake(vec![offer("a", 500, None), offer("b", 900, Some(0)), offer("c", 700, Some(300))]).search("x").unwrap());
        let shown: Vec<String> = ranked.iter().map(|o| format!("{} {}", o.title, o.total_text())).collect();
        assert_eq!(shown, ["b $9.00 total", "c $10.00 total", "a $5.00 + shipping unknown"]);
    }

    #[test]
    fn pending_mode_says_so() {
        let e = Pending.search("mini blender").unwrap_err();
        assert_eq!(e.to_string(), "AliExpress API: key pending. Results open in the browser from the search links.");
    }
}
