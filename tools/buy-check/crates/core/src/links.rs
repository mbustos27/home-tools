//! Link cleaning and signed-out search links. Pure string work: nothing is fetched.

/// Query parameters that only track the click or credit an affiliate.
const TRACKING: &[&str] = &[
    "tag", "ref", "ref_", "psc", "th", "linkcode", "linkid", "camp", "creative",
    "creativeasin", "ascsubtag", "pd_rd_w", "pd_rd_r", "pd_rd_wg", "pd_rd_i",
    "pf_rd_p", "pf_rd_r", "content-id", "qid", "sr", "keywords", "crid", "sprefix",
    "gclid", "gclsrc", "dclid", "fbclid", "msclkid", "mc_cid", "mc_eid", "spm",
    "_trkparms", "_trksid", "hash", "irclickid", "clickid", "affid", "aff_id",
    "affiliate", "mkevt", "mkcid", "mkrid", "campid", "toolid", "customid",
];

/// What a cleaned link turned out to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cleaned {
    pub url: String,
    /// Set when the link points at an Amazon product.
    pub asin: Option<String>,
    /// Something the reader should know, e.g. a short link that can't be expanded offline.
    pub note: Option<String>,
}

/// Removes tracking and affiliate parts. Amazon product links become
/// `https://<host>/dp/<ASIN>`, eBay item links `https://<host>/itm/<id>`.
pub fn clean(raw: &str) -> Result<Cleaned, String> {
    let raw = raw.trim();
    let (scheme, rest) = raw
        .split_once("://")
        .ok_or_else(|| format!("not a web link: {raw:?}"))?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(format!("not a web link: {raw:?}"));
    }
    let rest = rest.split('#').next().unwrap_or("");
    let (host_path, query) = match rest.split_once('?') {
        Some((hp, q)) => (hp, Some(q)),
        None => (rest, None),
    };
    let (host, path) = match host_path.find('/') {
        Some(i) => (&host_path[..i], &host_path[i..]),
        None => (host_path, "/"),
    };
    let host = host.to_ascii_lowercase();
    // A plain domain name, optionally with a port: letters, digits, dots, hyphens.
    let (name, port) = host.split_once(':').unwrap_or((&host, ""));
    let name_ok = !name.is_empty()
        && name.contains('.')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        && !name.starts_with(['.', '-']);
    if !name_ok || !port.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("not a usable link: {raw:?}"));
    }

    if is_amazon(&host) {
        if let Some(asin) = amazon_asin(path) {
            // `smid` picks the seller's offer; dropping it can show a different seller.
            let url = match param(query, "smid") {
                Some(smid) => format!("https://{host}/dp/{asin}?smid={smid}"),
                None => format!("https://{host}/dp/{asin}"),
            };
            return Ok(Cleaned { url, asin: Some(asin), note: None });
        }
    }
    if host == "a.co" || host == "amzn.to" || host == "amzn.com" || host == "ebay.us" {
        return Ok(Cleaned {
            url: format!("https://{host}{path}"),
            asin: None,
            note: Some("short link: open it once and paste the full product link to clean it".into()),
        });
    }
    if is_ebay(&host) {
        if let Some(id) = ebay_item(path) {
            // `var` picks the variation (capacity, colour); without it the link can open another model.
            // `var=0` means "no variation chosen", so it's dropped.
            let url = match param(query, "var").filter(|v| *v != "0") {
                Some(var) => format!("https://{host}/itm/{id}?var={var}"),
                None => format!("https://{host}/itm/{id}"),
            };
            return Ok(Cleaned { url, asin: None, note: None });
        }
    }
    // Facebook adds a click-tracking code to every Marketplace link.
    if host == "facebook.com" || host.ends_with(".facebook.com") {
        let id = path.strip_prefix("/marketplace/item/").map(|r| r.trim_end_matches('/'));
        if let Some(id) = id.filter(|i| !i.is_empty() && i.bytes().all(|b| b.is_ascii_digit())) {
            return Ok(Cleaned { url: format!("https://{host}/marketplace/item/{id}/"), asin: None, note: None });
        }
    }
    let lookalike = (host.contains("amazon") && !is_amazon(&host)) || (host.contains("ebay") && !is_ebay(&host));

    let kept: Vec<&str> = query
        .unwrap_or("")
        .split('&')
        .filter(|p| !p.is_empty())
        .filter(|p| {
            let key = p.split('=').next().unwrap_or("").to_ascii_lowercase();
            !(key.starts_with("utm_") || TRACKING.contains(&key.as_str()))
        })
        .collect();
    let path = strip_ref_segment(path);
    let url = if kept.is_empty() {
        format!("https://{host}{path}")
    } else {
        format!("https://{host}{path}?{}", kept.join("&"))
    };
    let note = lookalike.then(|| format!("{host} looks like a store's name but isn't that store's address; check it before using it"));
    Ok(Cleaned { url, asin: None, note })
}

/// The value of one query parameter, if it is plain (letters, digits, `-`, `_`).
fn param<'a>(query: Option<&'a str>, key: &str) -> Option<&'a str> {
    query?
        .split('&')
        .filter_map(|p| p.split_once('='))
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v)
        .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
}

/// A signed-out Amazon search for an accessory. Opening it needs no account.
pub fn amazon_search(query: &str) -> String {
    format!("https://www.amazon.com/s?k={}", encode(query))
}

/// A signed-out eBay search, new condition only.
pub fn ebay_search(query: &str) -> String {
    format!("https://www.ebay.com/sch/i.html?_nkw={}&LH_ItemCondition=1000", encode(query))
}

/// Form-style percent-encoding: unreserved characters pass, spaces become `+`.
pub fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

const AMAZON_TLDS: &[&str] = &[
    "com", "ca", "com.mx", "com.br", "co.uk", "de", "fr", "it", "es", "nl", "se", "pl",
    "com.be", "ie", "com.tr", "ae", "sa", "eg", "in", "co.jp", "sg", "com.au",
];
const EBAY_TLDS: &[&str] = &[
    "com", "ca", "co.uk", "de", "fr", "it", "es", "nl", "ie", "at", "ch", "pl", "com.au", "com.sg",
];

/// `amazon.<real store tld>`, optionally behind `www.` or `smile.`. A host such as
/// `amazon.evil.example` is not Amazon.
fn is_amazon(host: &str) -> bool {
    let h = host.strip_prefix("www.").unwrap_or(host);
    let h = h.strip_prefix("smile.").unwrap_or(h);
    h.strip_prefix("amazon.").is_some_and(|tld| AMAZON_TLDS.contains(&tld))
}

/// `ebay.<store tld>`, optionally behind `www.` or `m.` (the mobile site).
pub fn is_ebay(host: &str) -> bool {
    let h = host.strip_prefix("www.").or_else(|| host.strip_prefix("m.")).unwrap_or(host);
    h.strip_prefix("ebay.").is_some_and(|tld| EBAY_TLDS.contains(&tld))
}

/// Finds the 10-character ASIN after `/dp/`, `/gp/product/`, `/gp/aw/d/` or `/exec/obidos/ASIN/`.
fn amazon_asin(path: &str) -> Option<String> {
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    for i in 0..segs.len() {
        let next = |n: usize| segs.get(i + n).copied();
        let candidate = match segs[i].to_ascii_lowercase().as_str() {
            "dp" => next(1),
            "product" if i > 0 && segs[i - 1].eq_ignore_ascii_case("gp") => next(1),
            "d" if i > 1 && segs[i - 1].eq_ignore_ascii_case("aw") => next(1),
            "asin" if i > 0 && segs[i - 1].eq_ignore_ascii_case("obidos") => next(1),
            _ => None,
        };
        if let Some(c) = candidate {
            if c.len() == 10 && c.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return Some(c.to_ascii_uppercase());
            }
        }
    }
    None
}

fn ebay_item(path: &str) -> Option<String> {
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let i = segs.iter().position(|s| s.eq_ignore_ascii_case("itm"))?;
    // `/itm/<id>` or the older `/itm/<title-slug>/<id>`
    segs[i + 1..]
        .iter()
        .find(|s| s.len() >= 9 && s.bytes().all(|b| b.is_ascii_digit()))
        .map(|s| s.to_string())
}

/// Drops a trailing `/ref=...` path segment, which only records where the click came from.
fn strip_ref_segment(path: &str) -> String {
    let segs: Vec<&str> = path
        .split('/')
        .filter(|s| !s.to_ascii_lowercase().starts_with("ref="))
        .collect();
    let joined = segs.join("/");
    if joined.is_empty() { "/".into() } else { joined }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amazon_product_links_become_dp_links() {
        let c = clean("https://www.amazon.com/DOCKMATE-Enclosure-DataBay/dp/b0exampl01/ref=sr_1_3?crid=X&tag=someone-20&th=1").unwrap();
        assert_eq!(c.url, "https://www.amazon.com/dp/B0EXAMPL01");
        assert_eq!(c.asin.as_deref(), Some("B0EXAMPL01"));
        let c = clean("https://www.amazon.com/dp/B0EXAMPL01?smid=A1B2C3&tag=x").unwrap();
        assert_eq!(c.url, "https://www.amazon.com/dp/B0EXAMPL01?smid=A1B2C3");
        let c = clean("http://amazon.com/gp/product/B0GYCJJQFL?psc=1").unwrap();
        assert_eq!(c.url, "https://amazon.com/dp/B0GYCJJQFL");
        let c = clean("https://www.amazon.co.uk/gp/aw/d/B0GYCJJQFL/").unwrap();
        assert_eq!(c.url, "https://www.amazon.co.uk/dp/B0GYCJJQFL");
    }

    #[test]
    fn affiliate_and_tracking_params_are_removed_elsewhere() {
        let c = clean("https://www.newegg.com/p/N82E1?Item=N82E1&utm_source=x&gclid=1#reviews").unwrap();
        assert_eq!(c.url, "https://www.newegg.com/p/N82E1?Item=N82E1");
        let c = clean("https://www.bhphotovideo.com/c/product/123/ref=abc").unwrap();
        assert_eq!(c.url, "https://www.bhphotovideo.com/c/product/123");
    }

    #[test]
    fn ebay_item_links_are_reduced_to_the_id() {
        let c = clean("https://www.ebay.com/itm/Some-Title/315123456789?hash=item1&_trkparms=x").unwrap();
        assert_eq!(c.url, "https://www.ebay.com/itm/315123456789");
        let c = clean("https://m.ebay.com/itm/Some-Title/315123456789").unwrap();
        assert_eq!((c.url.as_str(), c.note.is_none()), ("https://m.ebay.com/itm/315123456789", true));
        let c = clean("https://www.ebay.com/itm/315123456789?var=614123456789&_trksid=p1").unwrap();
        assert_eq!(c.url, "https://www.ebay.com/itm/315123456789?var=614123456789");
    }

    #[test]
    fn short_links_are_flagged_not_guessed() {
        let c = clean("https://a.co/d/abc123").unwrap();
        assert!(c.note.is_some());
        assert!(c.asin.is_none());
    }

    #[test]
    fn non_web_and_credential_links_are_refused() {
        assert!(clean("javascript:alert(1)").is_err());
        assert!(clean("ftp://x/y").is_err());
        assert!(clean("https://user:pw@evil.example/").is_err());
    }

    #[test]
    fn lookalike_hosts_are_not_amazon() {
        let c = clean("https://amazon.evil.example/dp/B0EXAMPL01?tag=x").unwrap();
        // not treated as Amazon (host must be amazon.<store tld>), tracking still removed, and flagged
        assert!(c.asin.is_none());
        assert_eq!(c.url, "https://amazon.evil.example/dp/B0EXAMPL01");
        assert!(c.note.is_some());
        assert!(clean("https://www.amazon.com.evil.example/dp/B0EXAMPL01").unwrap().note.is_some());
    }

    #[test]
    fn search_links_encode_the_query() {
        assert_eq!(
            amazon_search("2.5\" to 3.5\" bracket & screws"),
            "https://www.amazon.com/s?k=2.5%22+to+3.5%22+bracket+%26+screws"
        );
        assert!(ebay_search("usb c cable").ends_with("_nkw=usb+c+cable&LH_ItemCondition=1000"));
    }
}
