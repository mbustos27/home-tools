//! eBay offers through the official Browse API, via buy-check's eBay crate: an application
//! token from the user's own developer keys (no eBay sign-in), search only. Keys are read where
//! buy-check reads them (`EBAY_CLIENT_ID`/`EBAY_CLIENT_SECRET`, else `ebay-keys.toml` in
//! buy-check's folder) and are never printed, logged or put in a URL.

use crate::stop::Stop;
use buy_check_ebay::keys::{self, Keys};
use buy_check_ebay::map::Hit;
use buy_check_ebay::Client;
use shop_core::model::{Authorized, Ms, Offer};
use std::path::Path;

pub use buy_check_ebay::{Condition, Search};

const EBAY_HOST: &str = "www.ebay.com";

fn missing(base: &Path) -> Stop {
    Stop::NotConfigured {
        what: "eBay search".into(),
        how: format!(
            "It needs your own eBay developer keys. Get them at developer.ebay.com (Application Keys), then set EBAY_CLIENT_ID and \
             EBAY_CLIENT_SECRET, or put them in {} (the same file buy-check uses).",
            keys::keys_path(base).display()
        ),
    }
}

/// The keys from `base` (buy-check's folder) or the environment.
pub fn keys_from(base: &Path) -> Result<Keys, Stop> {
    match keys::find(base) {
        Ok(Some(k)) => Ok(k),
        Ok(None) => Err(missing(base)),
        // buy-check's messages name the file, never its contents.
        Err(e) => Err(Stop::NotConfigured { what: "eBay search".into(), how: format!("The eBay keys couldn't be used: {e}") }),
    }
}

fn base_dir() -> Result<std::path::PathBuf, Stop> {
    buy_check_core::edition::base_dir().map_err(|e| Stop::NotConfigured { what: "eBay search".into(), how: e })
}

/// Where the keys were found ("environment variables" or the file), or `None`. Never the keys.
pub fn keys_status() -> Result<Option<String>, Stop> {
    let base = base_dir()?;
    match keys::find(&base) {
        Ok(found) => Ok(found.map(|k| k.from)),
        Err(e) => Err(Stop::NotConfigured { what: "eBay search".into(), how: e }),
    }
}

/// Searches eBay with the user's keys and turns fixed-price listings into offers for `group`.
pub fn ebay_offers(search: &Search, group: &str, now_ms: Ms) -> Result<Vec<Offer>, Stop> {
    let keys = keys_from(&base_dir()?)?;
    let client = Client::new(keys, crate::http::Http::new());
    ebay_offers_with(&client, search, group, now_ms)
}

/// [`ebay_offers`] with any transport (tests use a fake one).
pub fn ebay_offers_with<T: buy_check_ebay::Transport>(client: &Client<T>, search: &Search, group: &str, now_ms: Ms) -> Result<Vec<Offer>, Stop> {
    let hits = client.search(search).map_err(|message| Stop::Api { what: "eBay".into(), message })?;
    Ok(hits_to_offers(hits, group, now_ms))
}

/// Fixed-price hits with a US-dollar price become offers; auctions (a bid is not a price) and
/// hits without a price or link are left out.
pub fn hits_to_offers(hits: Vec<Hit>, group: &str, now_ms: Ms) -> Vec<Offer> {
    hits.into_iter()
        .filter(|h| !h.auction)
        .filter_map(|h| {
            let price = h.price.filter(|p| p.is_finite() && *p > 0.0)?;
            let url = h.url.clone().or_else(|| h.item_number.as_ref().map(|n| format!("https://{EBAY_HOST}/itm/{n}")))?;
            let mut notes = vec![format!("condition: {}", h.condition)];
            if let Some(f) = &h.feedback {
                notes.push(format!("seller feedback {f}"));
            }
            if let Some(l) = &h.location {
                notes.push(format!("ships from {l}"));
            }
            if h.has_variations {
                notes.push("has options: pick one on eBay".into());
            }
            Some(Offer {
                id: 0,
                group: group.to_string(),
                store_name: format!("eBay: {}", h.seller),
                store_host: EBAY_HOST.into(),
                url,
                listing: format!("{} ({})", h.title, h.condition),
                price_cents: (price * 100.0).round() as i64,
                currency: "USD".into(),
                shipping_cents: h.shipping.filter(|s| s.is_finite() && *s >= 0.0).map(|s| (s * 100.0).round() as i64),
                free_shipping_over_cents: None,
                code: None,
                code_pct_off: None,
                member_price_cents: None,
                in_stock: Some(true),
                return_days: None,
                return_from_delivery: false,
                return_note: String::new(),
                authorized: Authorized::Unknown,
                seen_at: now_ms,
                notes: notes.join("; "),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct FakeEbay {
        calls: RefCell<Vec<String>>,
        search_body: String,
    }

    impl buy_check_ebay::Transport for FakeEbay {
        fn post_form(&self, url: &str, _headers: &[(&str, String)], _body: &str) -> Result<(u16, String), String> {
            self.calls.borrow_mut().push(format!("POST {url}"));
            Ok((200, r#"{"access_token":"TOKEN-xyz","expires_in":7200}"#.into()))
        }
        fn get(&self, url: &str, _headers: &[(&str, String)]) -> Result<(u16, String), String> {
            self.calls.borrow_mut().push(format!("GET {url}"));
            Ok((200, self.search_body.clone()))
        }
    }

    fn keys() -> Keys {
        Keys { client_id: "app-id-123".into(), client_secret: "very-secret".into(), sandbox: false, from: "test".into() }
    }

    const SEARCH: &str = r#"{"total":3,"itemSummaries":[
      {"legacyItemId":"111","title":"LAMP9 V2 lamp matte black","price":{"value":"54.00","currency":"USD"},"conditionId":"1000","condition":"New",
       "itemWebUrl":"https://www.ebay.com/itm/111?hash=abc&amdata=x","seller":{"username":"lampshop","feedbackPercentage":"99.8","feedbackScore":1200},
       "shippingOptions":[{"shippingCost":{"value":"0.00","currency":"USD"}}],"itemLocation":{"city":"Denver","stateOrProvince":"CO"},"buyingOptions":["FIXED_PRICE"]},
      {"legacyItemId":"222","title":"LAMP9 auction","currentBidPrice":{"value":"20.00","currency":"USD"},"conditionId":"3000",
       "itemWebUrl":"https://www.ebay.com/itm/222","seller":{"username":"bidder"},"buyingOptions":["AUCTION"]},
      {"legacyItemId":"333","title":"LAMP9 used","price":{"value":"39.50","currency":"USD"},"conditionId":"3000",
       "itemWebUrl":"https://www.ebay.com/itm/333","seller":{"username":"someone"},"buyingOptions":["FIXED_PRICE"],"itemGroupHref":"x"}
    ]}"#;

    #[test]
    fn listings_become_offers_with_unknown_authorization() {
        let client = Client::new(keys(), FakeEbay { search_body: SEARCH.into(), ..Default::default() });
        let s = Search { query: "lamp9 v2".into(), condition: Condition::Any, max_price: None, near: None, limit: 10 };
        let offers = ebay_offers_with(&client, &s, "lamp9-black", 1_700_000_000_000).unwrap();
        assert_eq!(offers.len(), 2, "the auction is left out");
        let a = &offers[0];
        assert_eq!((a.store_name.as_str(), a.price_cents, a.shipping_cents, a.authorized), ("eBay: lampshop", 5400, Some(0), Authorized::Unknown));
        assert_eq!((a.group.as_str(), a.currency.as_str(), a.seen_at), ("lamp9-black", "USD", 1_700_000_000_000));
        assert!(a.url.starts_with("https://www.ebay.com/itm/111"), "{}", a.url);
        assert!(a.notes.contains("99.8% of 1200"));
        let b = &offers[1];
        assert_eq!((b.price_cents, b.shipping_cents), (3950, None), "unknown shipping stays unknown");
        assert!(b.notes.contains("has options"));
        let shown = format!("{offers:?}");
        assert!(!shown.contains("very-secret") && !shown.contains("TOKEN-xyz"));
    }

    #[test]
    fn missing_keys_say_where_to_put_them() {
        if std::env::var_os("EBAY_CLIENT_ID").is_some() || std::env::var_os("EBAY_CLIENT_SECRET").is_some() {
            return; // the environment would win over the folder
        }
        let dir = std::env::temp_dir().join(format!("shop-hub-ebay-keys-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let e = keys_from(&dir).unwrap_err();
        let text = e.to_string();
        assert!(matches!(e, Stop::NotConfigured { .. }));
        assert!(text.contains("EBAY_CLIENT_ID") && text.contains("ebay-keys.toml"), "{text}");
        std::fs::write(keys::keys_path(&dir), "client_id = \"abc\"\nclient_secrte = \"hush-hush\"\n").unwrap();
        let bad = keys_from(&dir).unwrap_err().to_string();
        assert!(!bad.contains("hush-hush"), "{bad}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ebay_errors_pass_through_without_keys() {
        struct Refuses;
        impl buy_check_ebay::Transport for Refuses {
            fn post_form(&self, _: &str, _: &[(&str, String)], _: &str) -> Result<(u16, String), String> {
                Ok((401, r#"{"error":"invalid_client","error_description":"client authentication failed"}"#.into()))
            }
            fn get(&self, _: &str, _: &[(&str, String)]) -> Result<(u16, String), String> {
                unreachable!("no search without a token")
            }
        }
        let client = Client::new(keys(), Refuses);
        let s = Search { query: "x".into(), condition: Condition::New, max_price: None, near: None, limit: 5 };
        let e = ebay_offers_with(&client, &s, "g", 0).unwrap_err().to_string();
        assert!(e.contains("401") && !e.contains("very-secret") && !e.contains("app-id-123"), "{e}");
    }
}
