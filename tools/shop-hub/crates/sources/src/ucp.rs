//! Shopify's Universal Commerce Protocol (UCP) catalog, read tools only.
//!
//! - Global Catalog (`https://catalog.shopify.com/api/ucp/mcp`): `find(query)` across Shopify
//!   stores. At most 5 requests per second (the documented default), one at a time.
//! - A store's own endpoint (`https://<store>/api/ucp/mcp`): search, lookup and one product, with
//!   the store's robots.txt and the usual 5 s spacing.
//!
//! Requests are MCP JSON-RPC 2.0 `tools/call` with the agent profile URL in
//! `arguments.meta["ucp-agent"].profile`, as Shopify's docs show. The profile is required: it is
//! the user's own config value `ucp_agent_profile_url`; shop-hub never invents one or borrows
//! Shopify's example.
//!
//! **Live only.** Shopify's Catalog terms allow keeping price and availability for at most 10
//! minutes and forbid bulk collection. [`CatalogProduct`] is therefore deliberately not
//! `Serialize`, carries `live_until_ms`, and must never be written to the database, a file, or
//! turned into an `Offer`/`ProductSnapshot`. The in-memory cache here drops every entry after 10
//! minutes. Only the read tools in [`READ_TOOLS`] can ever be sent; cart, checkout and order
//! tools cannot be named.

use crate::money;
use crate::polite::{Polite, GLOBAL_CATALOG_HOST};
use crate::stop::Stop;
use serde_json::{json, Map, Value};
use shop_core::model::Cents;
use std::collections::HashMap;

/// The config key holding the user's agent profile URL.
pub const PROFILE_KEY: &str = "ucp_agent_profile_url";
pub const GLOBAL_CATALOG_URL: &str = "https://catalog.shopify.com/api/ucp/mcp";
/// Catalog price and availability may be kept this long, no longer.
pub const CACHE_MS: u64 = 10 * 60 * 1000;
/// The only tools this client can call.
pub const READ_TOOLS: [&str; 3] = ["search_catalog", "lookup_catalog", "get_product"];
/// Shopify's limits: a search page holds 1..250 (we ask for at most 50); lookups take 10 ids on a
/// store and 50 on the Global Catalog.
const MAX_SEARCH: u32 = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadTool {
    SearchCatalog,
    LookupCatalog,
    GetProduct,
}

impl ReadTool {
    fn name(self) -> &'static str {
        match self {
            ReadTool::SearchCatalog => "search_catalog",
            ReadTool::LookupCatalog => "lookup_catalog",
            ReadTool::GetProduct => "get_product",
        }
    }
}

/// Which UCP endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Endpoint {
    /// Shopify's cross-store Global Catalog.
    Global,
    /// One store, by its host ("shop.example.com").
    Store(String),
}

impl Endpoint {
    fn url(&self) -> Result<String, Stop> {
        match self {
            Endpoint::Global => Ok(GLOBAL_CATALOG_URL.into()),
            Endpoint::Store(host) => {
                let h = host.trim().trim_end_matches('/').to_ascii_lowercase();
                let h = h.strip_prefix("https://").unwrap_or(&h).to_string();
                let ok = !h.is_empty() && h.contains('.') && h.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
                if !ok || h == GLOBAL_CATALOG_HOST {
                    return Err(Stop::BadUrl { url: host.clone(), why: "a store is named by its address alone, like shop.example.com".into() });
                }
                Ok(format!("https://{h}/api/ucp/mcp"))
            }
        }
    }
}

/// One product from a UCP catalog, for showing now and dropping after `live_until_ms`.
/// Not `Serialize` on purpose: see the module docs.
#[derive(Debug, Clone, PartialEq)]
pub struct CatalogProduct {
    pub id: String,
    pub title: String,
    pub url: Option<String>,
    /// The selling store, when the catalog names it.
    pub shop: Option<String>,
    pub price_min_cents: Option<Cents>,
    pub price_max_cents: Option<Cents>,
    pub currency: Option<String>,
    pub available: Option<bool>,
    pub variants: Vec<CatalogVariant>,
    /// Shopify's terms: price and availability may be shown until then, not kept after.
    pub live_until_ms: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CatalogVariant {
    pub id: String,
    pub title: String,
    pub price_cents: Option<Cents>,
    pub currency: Option<String>,
    pub available: Option<bool>,
}

/// The JSON-RPC body for one read tool call. Anything outside [`READ_TOOLS`] is refused here,
/// whatever the caller asks for.
fn rpc_body(id: u64, tool: &str, profile: &str, catalog: Value) -> Result<String, Stop> {
    if !READ_TOOLS.contains(&tool) {
        return Err(Stop::Api {
            what: "shop-hub".into(),
            message: format!("refused to call {tool:?}: only the catalog read tools ({}) are allowed; shop-hub never touches carts, checkouts or orders", READ_TOOLS.join(", ")),
        });
    }
    let body = json!({
        "jsonrpc": "2.0",
        "method": "tools/call",
        "id": id,
        "params": {
            "name": tool,
            "arguments": {
                "meta": { "ucp-agent": { "profile": profile } },
                "catalog": catalog,
            }
        }
    });
    Ok(body.to_string())
}

/// Smallest-unit digits per ISO 4217 for the currencies that don't use 2.
fn minor_unit(currency: Option<&str>) -> u32 {
    match currency.unwrap_or("").to_ascii_uppercase().as_str() {
        "JPY" | "KRW" | "VND" | "CLP" | "ISK" | "UGX" | "PYG" | "RWF" | "KMF" | "GNF" | "DJF" | "BIF" | "VUV" | "XAF" | "XOF" | "XPF" => 0,
        "BHD" | "KWD" | "OMR" | "JOD" | "TND" | "IQD" | "LYD" => 3,
        _ => 2,
    }
}

/// `{"amount": 5999, "currency": "USD"}` (amount in minor units, number or string).
fn money_of(v: Option<&Value>) -> (Option<Cents>, Option<String>) {
    let Some(o) = v.and_then(Value::as_object) else { return (None, None) };
    let currency = o.get("currency").or_else(|| o.get("currency_code")).and_then(Value::as_str).map(|c| c.trim().to_ascii_uppercase()).filter(|c| !c.is_empty());
    let cents = o.get("amount").and_then(money::json_int).and_then(|a| money::minor_to_cents(a, minor_unit(currency.as_deref())));
    (cents, currency)
}

fn s(o: &Map<String, Value>, k: &str) -> Option<String> {
    match o.get(k)? {
        Value::String(x) => Some(x.trim().to_string()).filter(|x| !x.is_empty()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn available(o: &Map<String, Value>) -> Option<bool> {
    match o.get("availability") {
        Some(Value::Object(a)) => a.get("available").and_then(Value::as_bool),
        Some(Value::Bool(b)) => Some(*b),
        _ => o.get("available").and_then(Value::as_bool),
    }
}

fn product_of(o: &Map<String, Value>, live_until_ms: u64) -> Option<CatalogProduct> {
    let variants: Vec<CatalogVariant> = o
        .get("variants")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_object)
                .map(|v| {
                    let (price_cents, currency) = money_of(v.get("price"));
                    CatalogVariant { id: s(v, "id").unwrap_or_default(), title: s(v, "title").unwrap_or_default(), price_cents, currency, available: available(v) }
                })
                .collect()
        })
        .unwrap_or_default();
    let range = o.get("price_range").and_then(Value::as_object);
    let (min, min_cur) = money_of(range.and_then(|r| r.get("min")));
    let (max, _) = money_of(range.and_then(|r| r.get("max")));
    let seller = |m: &Map<String, Value>| m.get("seller").and_then(Value::as_object).and_then(|x| s(x, "name"));
    let shop = seller(o).or_else(|| o.get("variants").and_then(Value::as_array).and_then(|a| a.iter().filter_map(Value::as_object).find_map(seller)));
    let any_variant = variants.iter().find_map(|v| v.available.filter(|a| *a)).or_else(|| (!variants.is_empty() && variants.iter().all(|v| v.available == Some(false))).then_some(false));
    Some(CatalogProduct {
        id: s(o, "id")?,
        title: s(o, "title").unwrap_or_default(),
        url: s(o, "url"),
        shop,
        price_min_cents: min.or_else(|| variants.iter().filter_map(|v| v.price_cents).min()),
        price_max_cents: max.or_else(|| variants.iter().filter_map(|v| v.price_cents).max()),
        currency: min_cur.or_else(|| variants.iter().find_map(|v| v.currency.clone())),
        available: available(o).or(any_variant),
        variants,
        live_until_ms,
    })
}

/// An MCP answer may come as JSON or as a server-sent event stream (`data:` lines).
fn rpc_json(body: &str) -> Option<Value> {
    let t = body.trim_start();
    if t.starts_with('{') {
        return serde_json::from_str(t).ok();
    }
    let data: Vec<&str> = t.lines().filter_map(|l| l.strip_prefix("data:")).map(str::trim).collect();
    data.iter().rev().find_map(|d| serde_json::from_str::<Value>(d).ok().filter(|v| v.get("result").is_some() || v.get("error").is_some()))
}

/// The products in a `tools/call` result (`structuredContent`, or JSON in a text part).
fn products_in(result: &Value, live_until_ms: u64) -> Vec<CatalogProduct> {
    let structured = result.get("structuredContent").cloned().or_else(|| {
        result.get("content").and_then(Value::as_array).and_then(|parts| parts.iter().filter_map(|p| p.get("text").and_then(Value::as_str)).find_map(|t| serde_json::from_str::<Value>(t).ok()))
    });
    let Some(sc) = structured else { return vec![] };
    let holder = sc.get("catalog").filter(|c| c.is_object()).unwrap_or(&sc);
    let list: Vec<&Map<String, Value>> = match (holder.get("products"), holder.get("product")) {
        (Some(Value::Array(a)), _) => a.iter().filter_map(Value::as_object).collect(),
        (_, Some(Value::Object(p))) => vec![p],
        _ => vec![],
    };
    list.into_iter().filter_map(|o| product_of(o, live_until_ms)).collect()
}

/// A UCP catalog client. Holds the profile URL and a 10-minute in-memory cache.
pub struct Ucp {
    profile: String,
    country: String,
    next_id: u64,
    cache: HashMap<String, (u64, Vec<CatalogProduct>)>,
}

impl Ucp {
    /// `profile_url` is the user's `ucp_agent_profile_url` config value.
    pub fn new(profile_url: Option<&str>) -> Result<Ucp, Stop> {
        let not_set = |extra: &str| Stop::NotConfigured {
            what: "Shopify catalog search".into(),
            how: format!(
                "Shopify asks every catalog request to name an agent profile: a small JSON document, at an https address you control, \
                 describing the tool (see shopify.dev/docs/agents/profiles). Publish one, then set {PROFILE_KEY} = \"https://...\" in shop-hub's config. \
                 shop-hub won't make one up or borrow Shopify's example.{extra}"
            ),
        };
        let p = profile_url.map(str::trim).filter(|p| !p.is_empty()).ok_or_else(|| not_set(""))?;
        let u = url::Url::parse(p).map_err(|_| not_set(" (the value set isn't a web address)"))?;
        if u.scheme() != "https" || u.host_str().is_none() {
            return Err(not_set(" (the value set must start with https://)"));
        }
        Ok(Ucp { profile: u.to_string(), country: "US".into(), next_id: 1, cache: HashMap::new() })
    }

    /// The country used for prices and shipping context (default "US").
    pub fn with_country(mut self, iso2: &str) -> Self {
        if iso2.len() == 2 && iso2.bytes().all(|b| b.is_ascii_alphabetic()) {
            self.country = iso2.to_ascii_uppercase();
        }
        self
    }

    /// How many results are held right now (all younger than 10 minutes).
    pub fn cached(&mut self, now_ms: u64) -> usize {
        self.purge(now_ms);
        self.cache.len()
    }

    /// Drops everything 10 minutes old, and anything fetched "later than now" (the clock moved
    /// back): its age can't be known, so it can't be shown as within the 10 minutes.
    fn purge(&mut self, now_ms: u64) {
        self.cache.retain(|_, (at, _)| *at <= now_ms && now_ms - *at < CACHE_MS);
    }

    /// Search Shopify's Global Catalog. Live results only; never store them.
    pub fn find(&mut self, p: &mut Polite, query: &str, limit: u32) -> Result<Vec<CatalogProduct>, Stop> {
        self.search(p, &Endpoint::Global, query, limit)
    }

    pub fn search(&mut self, p: &mut Polite, at: &Endpoint, query: &str, limit: u32) -> Result<Vec<CatalogProduct>, Stop> {
        let q = query.trim();
        if q.is_empty() || q.chars().count() > 200 {
            return Err(Stop::BadUrl { url: q.to_string(), why: "a search needs 1 to 200 characters".into() });
        }
        let catalog = json!({
            "query": q,
            "context": { "address_country": self.country },
            "pagination": { "limit": limit.clamp(1, MAX_SEARCH) },
        });
        self.call(p, at, ReadTool::SearchCatalog, catalog)
    }

    /// Products by id (at most 10 on a store, 50 on the Global Catalog).
    pub fn lookup(&mut self, p: &mut Polite, at: &Endpoint, ids: &[&str]) -> Result<Vec<CatalogProduct>, Stop> {
        let max = if *at == Endpoint::Global { 50 } else { 10 };
        if ids.is_empty() || ids.len() > max {
            return Err(Stop::BadUrl { url: ids.join(","), why: format!("a lookup takes 1 to {max} ids here") });
        }
        let catalog = json!({ "ids": ids, "context": { "address_country": self.country } });
        self.call(p, at, ReadTool::LookupCatalog, catalog)
    }

    /// One product with its variants.
    pub fn product(&mut self, p: &mut Polite, at: &Endpoint, id: &str) -> Result<Option<CatalogProduct>, Stop> {
        let catalog = json!({ "id": id.trim(), "context": { "address_country": self.country } });
        Ok(self.call(p, at, ReadTool::GetProduct, catalog)?.into_iter().next())
    }

    fn call(&mut self, p: &mut Polite, at: &Endpoint, tool: ReadTool, catalog: Value) -> Result<Vec<CatalogProduct>, Stop> {
        let url = at.url()?;
        let key = format!("{url} {} {catalog}", tool.name());
        let now = p.now_ms();
        self.purge(now);
        if let Some((fetched, hits)) = self.cache.get(&key) {
            p.log.push(format!("{} from memory (fetched {} s ago)", tool.name(), now.saturating_sub(*fetched) / 1000));
            return Ok(hits.clone());
        }
        let id = self.next_id;
        self.next_id += 1;
        let body = rpc_body(id, tool.name(), &self.profile, catalog)?;
        let r = p.post_json(&url, &body, *at != Endpoint::Global)?;
        let what = if *at == Endpoint::Global { "Shopify's Global Catalog".to_string() } else { format!("the store's catalog ({url})") };
        let v = rpc_json(&r.body);
        if let Some(err) = v.as_ref().and_then(|v| v.get("error")) {
            let message = err.get("message").and_then(Value::as_str).unwrap_or("an error without a message").to_string();
            return Err(Stop::Api { what, message });
        }
        if !(200..=299).contains(&r.status) {
            return Err(Stop::Status { url, status: r.status });
        }
        let v = v.ok_or_else(|| Stop::BadData { url: url.clone(), why: "not a JSON-RPC answer".into() })?;
        let result = v.get("result").ok_or_else(|| Stop::BadData { url: url.clone(), why: "no result in the answer".into() })?;
        if result.get("isError").and_then(Value::as_bool) == Some(true) {
            let message = result.get("content").and_then(Value::as_array).and_then(|a| a.iter().find_map(|c| c.get("text").and_then(Value::as_str))).unwrap_or("the tool reported an error").to_string();
            return Err(Stop::Api { what, message });
        }
        let fetched = p.now_ms();
        let hits = products_in(result, fetched + CACHE_MS);
        self.cache.insert(key, (fetched, hits.clone()));
        Ok(hits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_read_tools_can_be_put_in_a_request() {
        for bad in ["create_cart", "update_cart", "get_cart", "cancel_cart", "create_checkout", "update_checkout", "complete_checkout", "get_order", "ask_business", "", "search_catalog "] {
            assert!(matches!(rpc_body(1, bad, "https://me.test/profile.json", json!({})), Err(Stop::Api { .. })), "{bad:?} must be refused");
        }
        for good in READ_TOOLS {
            assert!(rpc_body(1, good, "https://me.test/profile.json", json!({})).is_ok());
        }
    }

    #[test]
    fn the_request_has_the_documented_shape() {
        let b: Value = serde_json::from_str(&rpc_body(7, "search_catalog", "https://me.test/p.json", json!({"query":"lamp","context":{"address_country":"US"}})).unwrap()).unwrap();
        assert_eq!(b["jsonrpc"], "2.0");
        assert_eq!(b["method"], "tools/call");
        assert_eq!(b["id"], 7);
        assert_eq!(b["params"]["name"], "search_catalog");
        assert_eq!(b["params"]["arguments"]["meta"]["ucp-agent"]["profile"], "https://me.test/p.json");
        assert_eq!(b["params"]["arguments"]["catalog"]["query"], "lamp");
        assert_eq!(b["params"]["arguments"]["catalog"]["context"]["address_country"], "US");
    }

    #[test]
    fn no_profile_means_not_configured_with_what_to_do() {
        for none in [None, Some(""), Some("  "), Some("not a url"), Some("http://me.test/p.json")] {
            let e = Ucp::new(none).err().unwrap();
            assert!(matches!(&e, Stop::NotConfigured { .. }));
            assert!(e.to_string().contains(PROFILE_KEY), "{e}");
        }
        assert!(Ucp::new(Some("https://me.test/agent.json")).is_ok());
    }

    #[test]
    fn answers_as_event_streams_and_text_parts_are_read() {
        let sse = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"{\\\"products\\\":[{\\\"id\\\":\\\"p1\\\",\\\"title\\\":\\\"A\\\",\\\"price_range\\\":{\\\"min\\\":{\\\"amount\\\":\\\"1200\\\",\\\"currency\\\":\\\"JPY\\\"}}}]}\"}]}}\n\n";
        let v = rpc_json(sse).unwrap();
        let ps = products_in(&v["result"], 5);
        assert_eq!(ps.len(), 1);
        assert_eq!((ps[0].price_min_cents, ps[0].currency.as_deref()), (Some(120_000), Some("JPY")));
    }

    #[test]
    fn store_endpoints_take_a_bare_address() {
        assert_eq!(Endpoint::Store("Quill.Test".into()).url().unwrap(), "https://quill.test/api/ucp/mcp");
        assert!(Endpoint::Store("quill.test/products/x".into()).url().is_err());
        assert!(Endpoint::Store("catalog.shopify.com".into()).url().is_err());
    }
}
