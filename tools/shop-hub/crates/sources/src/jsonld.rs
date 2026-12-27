//! Product data published on the page itself: schema.org Product/Offer JSON-LD first, then Open
//! Graph product tags. When a page shows several different prices and nothing says which one
//! is meant, the answer is "ambiguous", never a guess (the rule changedetection.io follows).

use crate::html;
use crate::money;
use crate::pick::{has_words, norm};
use crate::stop::candidate_line;
use serde_json::{Map, Value};
use shop_core::model::Cents;
use url::Url;

/// One price the page states, with what it belongs to.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub product: String,
    /// The variant or offer name, when the page gives one.
    pub label: Option<String>,
    /// Normalised offer/variant-level names (name, sku, colour, size ...), for matching.
    keys: Vec<String>,
    pub product_url: Option<String>,
    pub image: Option<String>,
    pub price: Option<Cents>,
    /// AggregateOffer low and high.
    pub range: Option<(Cents, Cents)>,
    pub compare_at: Option<Cents>,
    pub currency: Option<String>,
    pub in_stock: Option<bool>,
}

impl Candidate {
    fn line(&self) -> String {
        let label = self.label.clone().unwrap_or_else(|| self.product.clone());
        candidate_line(&label, self.price, self.range, self.currency.as_deref().unwrap_or("?"), self.in_stock)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Choice {
    /// One price. `in_stock` is merged over every offer at that price.
    One(Candidate),
    Ambiguous(Vec<String>),
    NotFound(Vec<String>),
    /// The page states no price this reader understands.
    NoPrice,
}

/// Walmart states its price only in the data its own page is drawn from. Read when that data is
/// about the item in the link and Walmart itself sells it; another seller's price is not the
/// store's.
pub fn walmart(html: &str, page: &Url) -> Choice {
    if !matches!(page.host_str(), Some("www.walmart.com" | "walmart.com")) {
        return Choice::NoPrice;
    }
    let id = page.path_segments().and_then(|mut s| s.next_back()).unwrap_or("");
    for text in crate::html::scripts(html, "application/json") {
        let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };
        let p = &v["props"]["pageProps"]["initialData"]["data"]["product"];
        let others = p["sellerName"].as_str().is_some_and(|s| !s.to_lowercase().starts_with("walmart"));
        if id.is_empty() || p["usItemId"].as_str() != Some(id) || others {
            continue;
        }
        let current = &p["priceInfo"]["currentPrice"];
        let Some(price) = crate::money::from_json(&current["price"]) else { continue };
        return Choice::One(Candidate {
            product: p["name"].as_str().unwrap_or("").to_string(),
            label: None,
            keys: vec![],
            product_url: None,
            image: None,
            price: Some(price),
            range: None,
            compare_at: None,
            currency: current["currencyUnit"].as_str().map(String::from),
            in_stock: p["availabilityStatus"].as_str().map(|s| s == "IN_STOCK"),
        });
    }
    Choice::NoPrice
}

// ------------------------------------------------------------------------------------------
// JSON-LD
// ------------------------------------------------------------------------------------------

/// Keys whose objects are other things (related products, reviews, the brand), not the
/// product on this page.
const SKIP: [&str; 13] = [
    "isRelatedTo",
    "isSimilarTo",
    "isAccessoryOrSparePartFor",
    "isConsumableFor",
    "review",
    "reviews",
    "aggregateRating",
    "brand",
    "manufacturer",
    "seller",
    "author",
    "publisher",
    "itemListElement",
];

/// Every parseable `application/ld+json` block on the page.
pub fn blocks(html: &str) -> Vec<Value> {
    html::scripts(html, "application/ld+json").iter().filter_map(|s| parse_block(s)).collect()
}

fn parse_block(raw: &str) -> Option<Value> {
    let mut t = raw.trim();
    for (open, close) in [("<!--", "-->"), ("//<![CDATA[", "//]]>"), ("<![CDATA[", "]]>")] {
        if let Some(inner) = t.strip_prefix(open) {
            t = inner.trim_end().strip_suffix(close).unwrap_or(inner).trim();
        }
    }
    serde_json::from_str(t).ok().or_else(|| {
        // Raw newlines or tabs inside strings are common and invalid JSON; as whitespace they
        // mean the same everywhere else.
        let cleaned: String = t.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        serde_json::from_str(&cleaned).ok()
    })
}

fn type_names(m: &Map<String, Value>) -> Vec<String> {
    let strip = |s: &str| {
        let s = s.trim();
        let s = s.strip_prefix("http://schema.org/").or_else(|| s.strip_prefix("https://schema.org/")).or_else(|| s.strip_prefix("schema:")).unwrap_or(s);
        s.to_ascii_lowercase()
    };
    match m.get("@type") {
        Some(Value::String(s)) => vec![strip(s)],
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).map(strip).collect(),
        _ => vec![],
    }
}

fn has_type(m: &Map<String, Value>, t: &str) -> bool {
    type_names(m).iter().any(|x| x == t)
}

fn is_product(m: &Map<String, Value>) -> bool {
    type_names(m).iter().any(|t| matches!(t.as_str(), "product" | "productgroup" | "individualproduct" | "productmodel" | "someproducts"))
}

fn find_products<'v>(v: &'v Value, out: &mut Vec<&'v Map<String, Value>>) {
    match v {
        Value::Array(a) => a.iter().for_each(|x| find_products(x, out)),
        Value::Object(m) => {
            if is_product(m) {
                out.push(m);
                return;
            }
            for (k, x) in m {
                if !SKIP.contains(&k.as_str()) && (x.is_object() || x.is_array()) {
                    find_products(x, out);
                }
            }
        }
        _ => {}
    }
}

/// Text from a JSON-LD value: a string, the first of a list, a `@value`, or a number.
fn text(v: Option<&Value>) -> Option<String> {
    let s = match v? {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Array(a) => return a.iter().find_map(|x| text(Some(x))),
        Value::Object(o) => return text(o.get("@value")).or_else(|| text(o.get("name"))),
        _ => return None,
    };
    let s = html::collapse(&html::decode_entities(&s));
    (!s.is_empty()).then_some(s)
}

fn image_of(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) => Some(s.trim().to_string()).filter(|s| !s.is_empty()),
        Value::Array(a) => a.iter().find_map(|x| image_of(Some(x))),
        Value::Object(o) => text(o.get("url")).or_else(|| text(o.get("contentUrl"))),
        _ => None,
    }
}

fn list(v: Option<&Value>) -> Vec<&Map<String, Value>> {
    match v {
        Some(Value::Object(m)) => vec![m],
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_object).collect(),
        _ => vec![],
    }
}

/// schema.org availability (a URL or a bare name) as in stock / out / not said.
pub fn availability(s: Option<&str>) -> Option<bool> {
    let s = s?.trim();
    let s = s.rsplit('/').next().unwrap_or(s);
    let s = s.strip_prefix("schema:").unwrap_or(s);
    let n: String = s.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
    match n.as_str() {
        "instock" | "instoreonly" | "limitedavailability" | "onlineonly" => Some(true),
        "outofstock" | "soldout" | "discontinued" | "oos" => Some(false),
        // PreOrder, PreSale, BackOrder, MadeToOrder, Reserved: orderable but not on the shelf.
        _ => None,
    }
}

fn offers_of<'v>(v: Option<&'v Value>, out: &mut Vec<&'v Map<String, Value>>) {
    match v {
        Some(Value::Array(a)) => a.iter().for_each(|x| offers_of(Some(x), out)),
        Some(Value::Object(m)) => {
            if has_type(m, "aggregateoffer") {
                let before = out.len();
                offers_of(m.get("offers"), out);
                if out.len() > before {
                    return;
                }
            }
            out.push(m);
        }
        _ => {}
    }
}

struct Ctx {
    product: String,
    url: Option<String>,
    image: Option<String>,
    label: Option<String>,
    keys: Vec<String>,
}

fn offer_candidate(o: &Map<String, Value>, ctx: &Ctx) -> Candidate {
    let mut price = o.get("price").and_then(money::from_json);
    let mut currency = text(o.get("priceCurrency"));
    let mut compare_at = None;
    for spec in list(o.get("priceSpecification")) {
        let p = spec.get("price").and_then(money::from_json);
        let kind = text(spec.get("priceType")).map(|t| t.rsplit('/').next().unwrap_or("").to_ascii_lowercase()).unwrap_or_default();
        if matches!(kind.as_str(), "strikethroughprice" | "listprice" | "msrp" | "srp") {
            compare_at = compare_at.or(p);
        } else if price.is_none() {
            price = p;
        }
        if currency.is_none() {
            currency = text(spec.get("priceCurrency"));
        }
    }
    let mut range = None;
    if has_type(o, "aggregateoffer") {
        let lo = o.get("lowPrice").and_then(money::from_json);
        let hi = o.get("highPrice").and_then(money::from_json);
        match (lo, hi) {
            (Some(l), Some(h)) if l != h => range = Some((l.min(h), l.max(h))),
            (Some(l), _) => price = price.or(Some(l)),
            (None, Some(h)) => price = price.or(Some(h)),
            (None, None) => {}
        }
    }
    let mut keys = ctx.keys.clone();
    let offer_name = text(o.get("name"));
    for k in [offer_name.as_ref(), text(o.get("sku")).as_ref()].into_iter().flatten() {
        keys.push(norm(k));
    }
    keys.retain(|k| !k.is_empty());
    let label = ctx.label.clone().or(offer_name).filter(|l| norm(l) != norm(&ctx.product));
    Candidate {
        product: ctx.product.clone(),
        label,
        keys,
        product_url: text(o.get("url")).or_else(|| ctx.url.clone()),
        image: ctx.image.clone(),
        price,
        range,
        compare_at: compare_at.filter(|c| price.is_some_and(|p| *c > p)),
        currency: currency.map(|c| c.to_ascii_uppercase()),
        in_stock: availability(text(o.get("availability")).as_deref()),
    }
}

fn product_candidates(p: &Map<String, Value>, parent: Option<&Ctx>, out: &mut Vec<Candidate>) {
    let own_name = text(p.get("name"));
    let product = parent.map(|c| c.product.clone()).or_else(|| own_name.clone()).unwrap_or_default();
    let mut ctx = Ctx {
        product,
        url: text(p.get("url")).or_else(|| parent.and_then(|c| c.url.clone())),
        image: image_of(p.get("image")).or_else(|| parent.and_then(|c| c.image.clone())),
        label: None,
        keys: vec![],
    };
    if parent.is_some() {
        // A variant of a ProductGroup: its own name and properties identify it.
        ctx.label = own_name.clone();
        for k in ["name", "sku", "color", "size", "material", "pattern"] {
            if let Some(t) = text(p.get(k)) {
                ctx.keys.push(norm(&t));
            }
        }
        for prop in list(p.get("additionalProperty")) {
            if let Some(t) = text(prop.get("value")) {
                ctx.keys.push(norm(&t));
            }
        }
    }
    let before = out.len();
    if parent.is_none() {
        for v in list(p.get("hasVariant")).into_iter().filter(|v| is_product(v)) {
            product_candidates(v, Some(&ctx), out);
        }
    }
    // A group's own offers repeat what its variants say; use them only when there are none.
    if out.len() > before {
        return;
    }
    let mut offers = Vec::new();
    offers_of(p.get("offers"), &mut offers);
    for o in offers {
        out.push(offer_candidate(o, &ctx));
    }
}

fn same_page(product_url: &str, page: &Url) -> bool {
    page.join(product_url).is_ok_and(|u| u.path().trim_end_matches('/') == page.path().trim_end_matches('/'))
}

/// Every price the page's JSON-LD states for the product on this page.
pub fn candidates(html: &str, page: &Url) -> Vec<Candidate> {
    let values = blocks(html);
    let mut products = Vec::new();
    for v in &values {
        find_products(v, &mut products);
    }
    if products.len() > 1 {
        // Several products (a "related" list the walk didn't recognise): keep the one(s) whose
        // url is this page, when any is.
        let here: Vec<_> = products.iter().copied().filter(|p| text(p.get("url")).or_else(|| text(p.get("@id"))).is_some_and(|u| same_page(&u, page))).collect();
        if !here.is_empty() {
            products = here;
        }
    }
    let mut out = Vec::new();
    for p in products {
        product_candidates(p, None, &mut out);
    }
    out
}

/// The one price the page means for `wanted` (or for the product, when no variant is named).
pub fn choose(cands: &[Candidate], wanted: Option<&str>) -> Choice {
    let priced: Vec<&Candidate> = cands.iter().filter(|c| c.price.is_some() || c.range.is_some()).collect();
    if priced.is_empty() {
        return Choice::NoPrice;
    }
    let Some(w) = wanted.map(norm).filter(|w| !w.is_empty()) else {
        return decide(&priced);
    };
    let exact: Vec<&Candidate> = priced.iter().copied().filter(|c| c.keys.contains(&w)).collect();
    let words: Vec<&Candidate> = priced.iter().copied().filter(|c| c.keys.iter().any(|k| has_words(k, &w))).collect();
    let by_name: Vec<&Candidate> = priced.iter().copied().filter(|c| has_words(&norm(&c.product), &w)).collect();
    match [exact, words, by_name].into_iter().find(|m| !m.is_empty()) {
        Some(m) => decide(&m),
        None => {
            let mut names: Vec<String> = Vec::new();
            for l in cands.iter().filter_map(|c| c.label.clone()) {
                if !names.contains(&l) {
                    names.push(l);
                }
            }
            Choice::NotFound(names)
        }
    }
}

fn decide(list: &[&Candidate]) -> Choice {
    let key = |c: &Candidate| (c.price.or(c.range.map(|r| r.0)), c.range, c.currency.clone());
    let first = list[0];
    let one_price = list.iter().all(|c| key(c) == key(first)) && first.range.is_none();
    if !one_price {
        let mut lines: Vec<String> = Vec::new();
        for c in list {
            let l = c.line();
            if !lines.contains(&l) {
                lines.push(l);
            }
        }
        return Choice::Ambiguous(lines);
    }
    let mut best = first.clone();
    let stock: Vec<Option<bool>> = list.iter().map(|c| c.in_stock).collect();
    best.in_stock = if stock.contains(&Some(true)) {
        Some(true)
    } else if stock.iter().all(|s| *s == Some(false)) {
        Some(false)
    } else {
        None
    };
    best.compare_at = list.iter().find_map(|c| c.compare_at);
    if list.iter().any(|c| c.label != first.label) {
        // One price for several options: a label would claim just one of them.
        best.label = None;
    }
    Choice::One(best)
}

// ------------------------------------------------------------------------------------------
// Open Graph product tags
// ------------------------------------------------------------------------------------------

/// The page's Open Graph product price (`product:price:amount` or `og:price:amount`).
pub fn open_graph(html_text: &str, wanted: Option<&str>) -> Choice {
    let metas = html::metas(html_text);
    let first = |keys: &[&str]| metas.iter().find(|(k, v)| keys.contains(&k.as_str()) && !v.is_empty()).map(|(_, v)| v.clone());
    let currency = first(&["product:price:currency", "og:price:currency"]).map(|c| c.to_ascii_uppercase());
    let said = first(&["product:availability", "og:availability"]);
    let in_stock = availability(said.as_deref()).or_else(|| {
        // Facebook catalog words: "in stock", "out of stock".
        let a = said.as_deref()?.to_ascii_lowercase();
        if a.contains("out of stock") {
            Some(false)
        } else if a.contains("in stock") {
            Some(true)
        } else {
            None
        }
    });
    let title = first(&["og:title"]).or_else(|| html::title(html_text)).unwrap_or_default();
    let mut prices: Vec<Cents> = Vec::new();
    for (k, v) in &metas {
        if matches!(k.as_str(), "product:price:amount" | "og:price:amount") {
            if let Some(c) = money::parse_decimal(v) {
                if !prices.contains(&c) {
                    prices.push(c);
                }
            }
        }
    }
    let cand = |price: Cents| Candidate {
        product: title.clone(),
        label: None,
        keys: vec![],
        product_url: first(&["og:url"]),
        image: first(&["og:image:secure_url", "og:image"]),
        price: Some(price),
        range: None,
        compare_at: None,
        currency: currency.clone(),
        in_stock,
    };
    match prices.as_slice() {
        [] => Choice::NoPrice,
        [one] => {
            if let Some(w) = wanted.map(norm).filter(|w| !w.is_empty()) {
                // One price for the page: only trust it for a named variant the title names.
                if !has_words(&norm(&title), &w) {
                    return Choice::NotFound(vec![]);
                }
            }
            Choice::One(cand(*one))
        }
        many => Choice::Ambiguous(many.iter().map(|p| cand(*p).line()).collect()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page() -> Url {
        Url::parse("https://shop.test/p/lamp9").unwrap()
    }

    fn ld(json: &str) -> String {
        format!("<html><head><script type=\"application/ld+json\">{json}</script></head><body></body></html>")
    }

    #[test]
    fn availability_words() {
        assert_eq!(availability(Some("https://schema.org/InStock")), Some(true));
        assert_eq!(availability(Some("http://schema.org/OutOfStock")), Some(false));
        assert_eq!(availability(Some("InStoreOnly")), Some(true));
        assert_eq!(availability(Some("schema:SoldOut")), Some(false));
        assert_eq!(availability(Some("https://schema.org/PreOrder")), None);
        assert_eq!(availability(None), None);
    }

    #[test]
    fn nested_products_in_related_lists_are_ignored() {
        let html = ld(r#"{"@context":"https://schema.org","@type":"Product","name":"A","offers":{"@type":"Offer","price":"10.00","priceCurrency":"USD"},
            "isRelatedTo":{"@type":"Product","name":"B","offers":{"@type":"Offer","price":"99.00","priceCurrency":"USD"}}}"#);
        assert!(matches!(choose(&candidates(&html, &page()), None), Choice::One(c) if c.price == Some(1000)));
    }

    #[test]
    fn several_products_keep_the_one_for_this_page() {
        let html = ld(r#"[{"@type":"Product","name":"Other","url":"https://shop.test/p/other","offers":{"price":5,"priceCurrency":"USD"}},
                          {"@type":"Product","name":"LAMP9","url":"/p/lamp9/","offers":{"price":59.99,"priceCurrency":"USD"}}]"#);
        assert!(matches!(choose(&candidates(&html, &page()), None), Choice::One(c) if c.product == "LAMP9" && c.price == Some(5999)));
    }

    #[test]
    fn broken_blocks_are_skipped_and_raw_newlines_tolerated() {
        let html = format!("{}{}", ld("{not json"), ld("<!--{\"@type\":\"Product\",\"name\":\"Line\nBreak\",\"offers\":{\"price\":\"3\",\"priceCurrency\":\"usd\"}}-->"));
        assert!(matches!(choose(&candidates(&html, &page()), None), Choice::One(c) if c.product == "Line Break" && c.currency.as_deref() == Some("USD")));
    }
}
