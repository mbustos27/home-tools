//! eBay results through eBay's official Browse API. The only file with network code.
//! It uses an application token (developer keys, no eBay sign-in) and only reads public listings.
//! One search is one call, plus one for the token.

use crate::sites::{Search, Sort};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use url::form_urlencoded::byte_serialize;

pub struct Keys {
    id: String,
    secret: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KeysFile {
    client_id: String,
    client_secret: String,
}

/// EBAY_CLIENT_ID and EBAY_CLIENT_SECRET, then ebay-keys.toml in the data folder. The same names buy-check uses.
pub fn keys(dir: &Path) -> Result<Option<Keys>, String> {
    let env = |n: &str| std::env::var(n).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    match (env("EBAY_CLIENT_ID"), env("EBAY_CLIENT_SECRET")) {
        (Some(id), Some(secret)) => return Ok(Some(Keys { id, secret })),
        (None, None) => {}
        _ => return Err("Only one of EBAY_CLIENT_ID and EBAY_CLIENT_SECRET is set.".into()),
    }
    let path = dir.join("ebay-keys.toml");
    match std::fs::read_to_string(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("ebay-keys.toml could not be read: {e}")),
        // The parse error is left out: it can quote the secret.
        Ok(t) => match toml::from_str::<KeysFile>(t.trim_start_matches('\u{feff}')) {
            Ok(k) if !k.client_id.trim().is_empty() && !k.client_secret.trim().is_empty() => Ok(Some(Keys {
                id: k.client_id.trim().into(),
                secret: k.client_secret.trim().into(),
            })),
            _ => Err("ebay-keys.toml needs client_id = \"...\" and client_secret = \"...\".".into()),
        },
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Hit {
    pub title: String,
    pub url: String,
    pub image: Option<String>,
    pub price: f64,
    /// None when eBay does not state it.
    pub shipping: Option<f64>,
    pub condition: String,
}

pub trait Net {
    fn send(&self, url: &str, headers: &[(&str, String)], form: Option<&str>) -> Result<(u16, String), String>;
}

pub struct Https;

impl Net for Https {
    fn send(&self, url: &str, headers: &[(&str, String)], form: Option<&str>) -> Result<(u16, String), String> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(std::time::Duration::from_secs(20)))
            .http_status_as_error(false)
            .build()
            .into();
        let sent = match form {
            Some(body) => headers.iter().fold(agent.post(url), |r, (k, v)| r.header(*k, v)).send(body),
            None => headers.iter().fold(agent.get(url), |r, (k, v)| r.header(*k, v)).call(),
        };
        let mut resp = sent.map_err(|e| format!("eBay could not be reached: {e}"))?;
        let text = resp.body_mut().read_to_string().map_err(|e| format!("eBay's reply was cut off: {e}"))?;
        Ok((resp.status().as_u16(), text))
    }
}

fn enc(s: &str) -> String {
    byte_serialize(s.as_bytes()).collect()
}

fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= c.len() { T[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

fn query(s: &Search) -> String {
    let mut f = vec!["conditionIds:{2990|3000|3010}".to_string(), "deliveryCountry:US".into()];
    if s.min.is_some() || s.max.is_some() {
        let p = |v: Option<f64>| v.map(|v| format!("{v:.2}")).unwrap_or_default();
        f.push(format!("price:[{}..{}]", p(s.min), p(s.max)));
        f.push("priceCurrency:USD".into());
    }
    let sort = match s.sort {
        Sort::Newest => "&sort=newlyListed",
        Sort::Cheapest => "&sort=price",
        Sort::Best => "",
    };
    format!(
        "https://api.ebay.com/buy/browse/v1/item_summary/search?q={}&filter={}&limit=48{sort}",
        enc(&s.text()),
        enc(&f.join(","))
    )
}

fn said(status: u16, body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap_or_default();
    let m = v["errors"][0]["message"].as_str().or(v["error_description"].as_str()).unwrap_or("no details");
    match status {
        401 => format!("eBay refused the keys: {m}"),
        429 => "eBay's daily limit for these keys is used up. It resets each day.".into(),
        _ => format!("eBay answered {status}: {m}"),
    }
}

fn usd(v: &Value) -> Option<f64> {
    (v["currency"] == "USD").then(|| v["value"].as_str()?.parse().ok()).flatten()
}

fn hits(body: &str) -> Result<Vec<Hit>, String> {
    let v: Value = serde_json::from_str(body).map_err(|_| "eBay's reply was not readable.".to_string())?;
    let none = Vec::new();
    Ok(v["itemSummaries"]
        .as_array()
        .unwrap_or(&none)
        .iter()
        .filter_map(|i| {
            let https = |s: &Value| s.as_str().filter(|u| u.starts_with("https://")).map(str::to_string);
            Some(Hit {
                title: i["title"].as_str()?.to_string(),
                url: https(&i["itemWebUrl"])?,
                image: https(&i["image"]["imageUrl"]),
                price: usd(&i["price"])?,
                shipping: i["shippingOptions"]
                    .as_array()
                    .and_then(|o| o.iter().filter_map(|s| usd(&s["shippingCost"])).reduce(f64::min)),
                condition: i["condition"].as_str().unwrap_or_default().to_string(),
            })
        })
        .collect())
}

pub fn search(net: &dyn Net, k: &Keys, s: &Search) -> Result<Vec<Hit>, String> {
    let basic = base64(format!("{}:{}", k.id, k.secret).as_bytes());
    let form = format!("grant_type=client_credentials&scope={}", enc("https://api.ebay.com/oauth/api_scope"));
    let (st, body) = net.send(
        "https://api.ebay.com/identity/v1/oauth2/token",
        &[
            ("Content-Type", "application/x-www-form-urlencoded".into()),
            ("Authorization", format!("Basic {basic}")),
        ],
        Some(&form),
    )?;
    if st != 200 {
        return Err(said(st, &body));
    }
    let v: Value = serde_json::from_str(&body).unwrap_or_default();
    let token = v["access_token"].as_str().ok_or("eBay's reply had no token.")?;
    let (st, body) = net.send(
        &query(s),
        &[("Authorization", format!("Bearer {token}")), ("X-EBAY-C-MARKETPLACE-ID", "EBAY_US".into())],
        None,
    )?;
    if st != 200 {
        return Err(said(st, &body));
    }
    hits(&body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct Fake(RefCell<Vec<String>>, u16, &'static str);
    impl Net for Fake {
        fn send(&self, url: &str, h: &[(&str, String)], form: Option<&str>) -> Result<(u16, String), String> {
            self.0.borrow_mut().push(format!("{url} {h:?}"));
            Ok(if form.is_some() {
                (200, r#"{"access_token":"TOK"}"#.into())
            } else {
                (self.1, self.2.into())
            })
        }
    }

    fn k() -> Keys {
        Keys {
            id: "id123".into(),
            secret: "s3cret".into(),
        }
    }

    fn s() -> Search {
        Search {
            words: "levi's 501".into(),
            size: "32".into(),
            max: Some(40.0),
            sort: Sort::Cheapest,
            ..Default::default()
        }
    }

    const TWO: &str = r#"{"itemSummaries":[
      {"title":"A","itemWebUrl":"https://www.ebay.com/itm/1","price":{"value":"20.00","currency":"USD"},"condition":"Pre-owned - Good",
       "image":{"imageUrl":"https://i.ebayimg.com/a.jpg"},"shippingOptions":[{"shippingCost":{"value":"9.00","currency":"USD"}},{"shippingCost":{"value":"5.50","currency":"USD"}}]},
      {"title":"B","itemWebUrl":"https://www.ebay.com/itm/2","price":{"value":"15.00","currency":"USD"}},
      {"title":"bad link","itemWebUrl":"javascript:alert(1)","price":{"value":"1","currency":"USD"}}]}"#;

    #[test]
    fn one_token_call_and_one_search_call() {
        let f = Fake(RefCell::default(), 200, TWO);
        let h = search(&f, &k(), &s()).unwrap();
        let calls = f.0.borrow();
        assert_eq!(calls.len(), 2);
        assert!(calls[0].contains(&format!("Basic {}", base64(b"id123:s3cret"))));
        assert!(calls[1].contains("q=levi%27s+501+32&") && calls[1].contains("price%3A%5B..40.00%5D") && calls[1].contains("sort=price"));
        assert_eq!(h.len(), 2, "a listing without an https link is left out");
        assert_eq!(h[0].shipping, Some(5.5), "the cheapest stated shipping");
        assert_eq!(h[1].shipping, None, "unknown stays unknown");
    }

    #[test]
    fn a_used_up_limit_says_so() {
        let f = Fake(RefCell::default(), 429, "{}");
        assert!(search(&f, &k(), &s()).unwrap_err().contains("daily limit"));
    }

    #[test]
    fn base64_pads() {
        assert_eq!([base64(b"a"), base64(b"ab"), base64(b"abc")], ["YQ==", "YWI=", "YWJj"]);
    }

    #[test]
    fn a_broken_keys_file_never_shows_the_secret() {
        let d = std::env::temp_dir().join(format!("resale-keys-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("ebay-keys.toml"), "client_secret = hunter2").unwrap();
        assert!(!keys(&d).err().unwrap().contains("hunter2"));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
