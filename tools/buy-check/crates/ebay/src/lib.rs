//! eBay Browse API source. This is the only crate in buy-check with network code.
//!
//! It uses an *application* token from eBay's client-credentials grant: your
//! developer keys, no eBay user sign-in, no access to anyone's account. It only
//! reads public listings (search and item details). It never bids, buys, watches or
//! messages.

pub mod cli;
pub mod keys;
pub mod map;

use keys::Keys;
use serde::Deserialize;

pub const SCOPE: &str = "https://api.ebay.com/oauth/api_scope";

/// The HTTP calls the client makes, so tests can stand in for eBay.
pub trait Transport {
    /// Returns the status code and body.
    fn post_form(&self, url: &str, headers: &[(&str, String)], body: &str) -> Result<(u16, String), String>;
    fn get(&self, url: &str, headers: &[(&str, String)]) -> Result<(u16, String), String>;
}

/// Real HTTPS through ureq, with a 20 second limit per call.
pub struct Https {
    agent: ureq::Agent,
}

impl Default for Https {
    fn default() -> Self {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(std::time::Duration::from_secs(20)))
            .http_status_as_error(false)
            .build()
            .into();
        Https { agent }
    }
}

impl Transport for Https {
    fn post_form(&self, url: &str, headers: &[(&str, String)], body: &str) -> Result<(u16, String), String> {
        let mut req = self.agent.post(url);
        for (k, v) in headers {
            req = req.header(*k, v.as_str());
        }
        let mut resp = req.send(body).map_err(|e| format!("network error: {e}"))?;
        let status = resp.status().as_u16();
        let text = resp.body_mut().read_to_string().map_err(|e| format!("network error: {e}"))?;
        Ok((status, text))
    }

    fn get(&self, url: &str, headers: &[(&str, String)]) -> Result<(u16, String), String> {
        let mut req = self.agent.get(url);
        for (k, v) in headers {
            req = req.header(*k, v.as_str());
        }
        let mut resp = req.call().map_err(|e| format!("network error: {e}"))?;
        let status = resp.status().as_u16();
        let text = resp.body_mut().read_to_string().map_err(|e| format!("network error: {e}"))?;
        Ok((status, text))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Condition {
    Any,
    New,
    Used,
}

/// What to search for.
#[derive(Debug, Clone, PartialEq)]
pub struct Search {
    pub query: String,
    pub condition: Condition,
    pub max_price: Option<f64>,
    /// Local pickup near a US ZIP code, with a radius in miles.
    pub near: Option<(String, u32)>,
    pub limit: u32,
}

impl Search {
    /// The `filter` parameter, per eBay's Browse filter reference: comma-separated,
    /// `{a|b}` for lists, `[..n]` for an upper bound; `priceCurrency` is required with
    /// `price`; local pickup needs all four pickup filters plus `deliveryOptions`.
    pub fn filter(&self) -> String {
        let mut f: Vec<String> = Vec::new();
        match self.condition {
            Condition::Any => {}
            Condition::New => f.push("conditions:{NEW}".into()),
            Condition::Used => f.push("conditions:{USED}".into()),
        }
        if let Some(max) = self.max_price {
            f.push(format!("price:[..{max:.2}]"));
            f.push("priceCurrency:USD".into());
        }
        match &self.near {
            Some((zip, radius)) => {
                f.push("deliveryOptions:{SELLER_ARRANGED_LOCAL_PICKUP}".into());
                f.push("pickupCountry:US".into());
                f.push(format!("pickupPostalCode:{zip}"));
                f.push(format!("pickupRadius:{radius}"));
                f.push("pickupRadiusUnit:mi".into());
            }
            None => f.push("itemLocationCountry:US".into()),
        }
        f.join(",")
    }

    pub fn validate(&self) -> Result<(), String> {
        let q = self.query.trim();
        if q.is_empty() {
            return Err("search needs some words".into());
        }
        if q.chars().count() > 100 {
            return Err("eBay limits a search to 100 characters".into());
        }
        if q.contains('*') {
            return Err("eBay doesn't allow * in a search".into());
        }
        if !(1..=200).contains(&self.limit) {
            return Err("--limit must be 1 to 200".into());
        }
        if let Some(max) = self.max_price {
            if !max.is_finite() || max <= 0.0 {
                return Err("--max must be a price above 0".into());
            }
        }
        if let Some((zip, radius)) = &self.near {
            if zip.len() != 5 || !zip.bytes().all(|b| b.is_ascii_digit()) {
                return Err(format!("--near needs a 5-digit US ZIP code, got {zip:?}"));
            }
            if *radius == 0 || *radius > 500 {
                return Err("--radius must be 1 to 500 miles".into());
            }
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
struct TokenResponse {
    access_token: String,
}

/// A Browse API client holding one application token for its lifetime (tokens last
/// two hours; a command runs for seconds, so nothing is stored on disk).
pub struct Client<T: Transport> {
    keys: Keys,
    transport: T,
    token: std::cell::RefCell<Option<String>>,
}

impl<T: Transport> Client<T> {
    pub fn new(keys: Keys, transport: T) -> Self {
        Client { keys, transport, token: std::cell::RefCell::new(None) }
    }

    fn host(&self) -> &'static str {
        if self.keys.sandbox { "https://api.sandbox.ebay.com" } else { "https://api.ebay.com" }
    }

    fn token(&self) -> Result<String, String> {
        if let Some(t) = self.token.borrow().as_ref() {
            return Ok(t.clone());
        }
        let url = format!("{}/identity/v1/oauth2/token", self.host());
        let basic = keys::base64(format!("{}:{}", self.keys.client_id, self.keys.client_secret).as_bytes());
        let headers = [
            ("Content-Type", "application/x-www-form-urlencoded".to_string()),
            ("Authorization", format!("Basic {basic}")),
        ];
        let body = format!("grant_type=client_credentials&scope={}", buy_check_core::links::encode(SCOPE));
        let (status, text) = self.transport.post_form(&url, &headers, &body)?;
        if status != 200 {
            return Err(api_error("getting an app token", status, &text));
        }
        let t: TokenResponse = serde_json::from_str(&text).map_err(|e| format!("eBay's token reply didn't parse: {e}"))?;
        *self.token.borrow_mut() = Some(t.access_token.clone());
        Ok(t.access_token)
    }

    fn browse_get(&self, path_and_query: &str, zip: Option<&str>) -> Result<String, String> {
        let token = self.token()?;
        let url = format!("{}/buy/browse/v1{path_and_query}", self.host());
        let mut headers = vec![
            ("Authorization", format!("Bearer {token}")),
            ("X-EBAY-C-MARKETPLACE-ID", "EBAY_US".to_string()),
        ];
        if let Some(zip) = zip {
            // Better delivery estimates for that ZIP; value is URL-encoded key=value pairs.
            headers.push(("X-EBAY-C-ENDUSERCTX", format!("contextualLocation=country%3DUS%2Czip%3D{zip}")));
        }
        let (status, text) = self.transport.get(&url, &headers)?;
        if status != 200 {
            return Err(api_error("reading listings", status, &text));
        }
        Ok(text)
    }

    pub fn search(&self, s: &Search) -> Result<Vec<map::Hit>, String> {
        s.validate()?;
        let enc = buy_check_core::links::encode;
        let path = format!(
            "/item_summary/search?q={}&filter={}&limit={}",
            enc(s.query.trim()),
            enc(&s.filter()),
            s.limit
        );
        let zip = s.near.as_ref().map(|(z, _)| z.as_str());
        let text = self.browse_get(&path, zip)?;
        map::hits(&text)
    }

    /// One listing by its number (the digits in `ebay.com/itm/<number>`), with the
    /// variation id when the link had `?var=`.
    pub fn item(&self, legacy_id: &str, variation: Option<&str>, zip: Option<&str>) -> Result<buy_check_core::model::Item, String> {
        if legacy_id.is_empty() || !legacy_id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(format!("not an eBay item number: {legacy_id:?}"));
        }
        let mut path = format!("/item/get_item_by_legacy_id?legacy_item_id={legacy_id}");
        if let Some(v) = variation {
            if !v.bytes().all(|b| b.is_ascii_digit()) {
                return Err(format!("not an eBay variation id: {v:?}"));
            }
            path.push_str(&format!("&legacy_variation_id={v}"));
        }
        let text = self.browse_get(&path, zip)?;
        map::item(&text)
    }
}

/// eBay error replies carry `errors[].message`; show that, never the request.
fn api_error(what: &str, status: u16, body: &str) -> String {
    // Browse errors: {"errors":[{"message":…}]}. OAuth errors: {"error_description":…}.
    let msg = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| {
            let browse = v
                .get("errors")
                .and_then(|e| e.as_array())
                .and_then(|a| a.iter().find_map(|e| e.get("message").and_then(|m| m.as_str())))
                .map(str::to_string);
            browse.or_else(|| v.get("error_description").and_then(|m| m.as_str()).map(str::to_string))
        })
        .unwrap_or_else(|| "no details".into());
    let hint = match status {
        401 => " Check the keys (and that sandbox keys aren't used against production).",
        429 => " eBay's daily call limit was reached; try again tomorrow.",
        _ => "",
    };
    format!("eBay said {status} while {what}: {msg}.{hint}")
}

#[cfg(test)]
pub(crate) mod fake {
    use super::Transport;
    use std::cell::RefCell;

    /// Replies with canned bodies and records every call.
    #[derive(Default)]
    pub struct Fake {
        pub token_reply: (u16, String),
        pub get_reply: (u16, String),
        pub calls: RefCell<Vec<(String, String)>>, // (method url, headers+body)
    }

    impl Transport for Fake {
        fn post_form(&self, url: &str, headers: &[(&str, String)], body: &str) -> Result<(u16, String), String> {
            let h: Vec<String> = headers.iter().map(|(k, v)| format!("{k}: {v}")).collect();
            self.calls.borrow_mut().push((format!("POST {url}"), format!("{}\n{body}", h.join("\n"))));
            Ok(self.token_reply.clone())
        }
        fn get(&self, url: &str, headers: &[(&str, String)]) -> Result<(u16, String), String> {
            let h: Vec<String> = headers.iter().map(|(k, v)| format!("{k}: {v}")).collect();
            self.calls.borrow_mut().push((format!("GET {url}"), h.join("\n")));
            Ok(self.get_reply.clone())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::Fake;
    use super::*;

    fn keys() -> Keys {
        Keys { client_id: "id123".into(), client_secret: "s3cret".into(), sandbox: false, from: "test".into() }
    }

    fn search() -> Search {
        Search { query: "4 bay enclosure".into(), condition: Condition::Any, max_price: None, near: None, limit: 10 }
    }

    #[test]
    fn filters_follow_ebays_syntax() {
        let mut s = search();
        assert_eq!(s.filter(), "itemLocationCountry:US");
        s.condition = Condition::Used;
        s.max_price = Some(80.0);
        s.near = Some(("90012".into(), 25));
        assert_eq!(
            s.filter(),
            "conditions:{USED},price:[..80.00],priceCurrency:USD,deliveryOptions:{SELLER_ARRANGED_LOCAL_PICKUP},pickupCountry:US,pickupPostalCode:90012,pickupRadius:25,pickupRadiusUnit:mi"
        );
    }

    #[test]
    fn bad_searches_are_refused_before_any_call() {
        for bad in [
            Search { query: " ".into(), ..search() },
            Search { query: "a*".into(), ..search() },
            Search { query: "x".repeat(101), ..search() },
            Search { limit: 0, ..search() },
            Search { max_price: Some(f64::NAN), ..search() },
            Search { near: Some(("9001".into(), 25)), ..search() },
            Search { near: Some(("90012".into(), 0)), ..search() },
        ] {
            let fake = Fake::default();
            let c = Client::new(keys(), fake);
            assert!(c.search(&bad).is_err());
            assert!(c.transport.calls.borrow().is_empty());
        }
    }

    #[test]
    fn token_request_and_search_request_are_well_formed_and_token_is_reused() {
        let fake = Fake {
            token_reply: (200, r#"{"access_token":"TOK","expires_in":7200,"token_type":"Application Access Token"}"#.into()),
            get_reply: (200, r#"{"total":0,"itemSummaries":[]}"#.into()),
            ..Default::default()
        };
        let c = Client::new(keys(), fake);
        let mut s = search();
        s.near = Some(("90012".into(), 10));
        c.search(&s).unwrap();
        c.search(&s).unwrap();
        let calls = c.transport.calls.borrow();
        assert_eq!(calls.len(), 3, "one token call, two searches");
        assert_eq!(calls[0].0, "POST https://api.ebay.com/identity/v1/oauth2/token");
        assert!(calls[0].1.contains(&format!("Authorization: Basic {}", keys::base64(b"id123:s3cret"))));
        assert!(calls[0].1.ends_with("grant_type=client_credentials&scope=https%3A%2F%2Fapi.ebay.com%2Foauth%2Fapi_scope"));
        assert!(calls[1].0.starts_with("GET https://api.ebay.com/buy/browse/v1/item_summary/search?q=4+bay+enclosure&filter="));
        assert!(calls[1].0.contains("pickupPostalCode%3A90012"));
        assert!(calls[1].1.contains("Authorization: Bearer TOK"));
        assert!(calls[1].1.contains("X-EBAY-C-MARKETPLACE-ID: EBAY_US"));
        assert!(calls[1].1.contains("contextualLocation=country%3DUS%2Czip%3D90012"));
    }

    #[test]
    fn sandbox_keys_use_the_sandbox_host() {
        let fake = Fake {
            token_reply: (200, r#"{"access_token":"T"}"#.into()),
            get_reply: (200, r#"{"itemSummaries":[]}"#.into()),
            ..Default::default()
        };
        let mut k = keys();
        k.sandbox = true;
        let c = Client::new(k, fake);
        c.search(&search()).unwrap();
        assert!(c.transport.calls.borrow().iter().all(|(u, _)| u.contains("api.sandbox.ebay.com")));
    }

    #[test]
    fn errors_show_ebays_message_and_never_the_secret() {
        let fake = Fake {
            token_reply: (401, r#"{"error":"invalid_client","error_description":"client authentication failed"}"#.into()),
            ..Default::default()
        };
        let c = Client::new(keys(), fake);
        let err = c.search(&search()).unwrap_err();
        assert!(err.contains("401") && err.contains("client authentication failed"), "{err}");
        assert!(!err.contains("s3cret") && !err.contains("id123"));

        let fake = Fake {
            token_reply: (200, r#"{"access_token":"T"}"#.into()),
            get_reply: (429, r#"{"errors":[{"errorId":1,"message":"Too many requests"}]}"#.into()),
            ..Default::default()
        };
        let c = Client::new(keys(), fake);
        let err = c.search(&search()).unwrap_err();
        assert!(err.contains("Too many requests") && err.contains("daily call limit"), "{err}");
    }

    #[test]
    fn item_ids_are_checked() {
        let c = Client::new(keys(), Fake::default());
        assert!(c.item("12ab", None, None).is_err());
        assert!(c.item("315123456789", Some("1&x=2"), None).is_err());
        assert!(c.transport.calls.borrow().is_empty());
    }
}
