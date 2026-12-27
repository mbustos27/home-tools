//! `read_product`: one product read, routed by the link.
//!
//! - Shopify links (`/products/<handle>`, also under `/collections/<c>/` or a locale like
//!   `/en-us/`): the documented `/products/<handle>.js`, one request.
//! - WooCommerce links (`/product/<slug>/`): the Store API by slug, plus one variation read when
//!   a variant is named.
//! - Anything else, or a store that turns out not to be Shopify/WooCommerce: the page itself,
//!   read for schema.org JSON-LD, then Open Graph product tags.
//! - A plain 401/403 from a product API route (Shopify `.js`, the Store API) means the route is
//!   closed, not that the store said no: the page is read instead. A refusal stops the read and
//!   pauses the site only when the page itself refuses; a bot check on any route stops it.
//! - Amazon is refused before any request; eBay pages are refused (use the eBay API).
//!
//! Currency is never guessed. A price whose currency nobody states is kept as
//! [`UNKNOWN_CURRENCY`] (ISO 4217 `XXX`, "no currency"), which shop_core's alert rules don't
//! compare. Shopify's `.js` doesn't name its currency, so the first check of an item also reads
//! the product page once for its `og:price:currency` / JSON-LD `priceCurrency`; later checks
//! pass that currency back in as a hint (the currency of the item's latest price point). When
//! the page names none, it is read for it again at most once every 7 days per item
//! ([`CurrencyProbes`]). A bot check or refusal on that page doesn't throw the `.js` price
//! away: it is kept as `XXX`, the site is still paused for a day, and the notes say so.

use crate::jsonld::{self, Candidate, Choice};
use crate::pick::{has_words, is_default_title, norm, pick, Opt, Picked};
use crate::polite::{refusal_words, same_site, Polite};
use crate::shopify;
use crate::stop::{when, Stop};
use crate::woo::{self, WooProduct};
use shop_core::model::{ProductSnapshot, ReadSource, StoreKind};
use url::Url;

/// ISO 4217's code for "no currency": the price's currency was not stated anywhere.
pub const UNKNOWN_CURRENCY: &str = "XXX";

/// A product page that named no currency is read for it again at most this often, per item.
pub const CURRENCY_PROBE_EVERY_MS: u64 = 7 * 24 * 3_600_000;

/// The `counters` service under which [`DbCurrencyProbes`] keeps its times (the key is the
/// watched item's id).
pub const CURRENCY_PROBE_SERVICE: &str = "currency-probe";

/// When a watched item's product page was last read for its currency (Shopify reads only), kept
/// between checks so that a page naming no currency is read again at most once every
/// [`CURRENCY_PROBE_EVERY_MS`] rather than on every check.
pub trait CurrencyProbes {
    /// When the page was last read for the currency (Unix ms), if ever.
    fn last_probe_ms(&self) -> Result<Option<u64>, String>;
    /// Notes that the page was read for the currency at `at_ms`.
    fn record_probe(&self, at_ms: u64) -> Result<(), String>;
}

/// [`CurrencyProbes`] for one watched item, kept in shop_core's `counters` table (service
/// [`CURRENCY_PROBE_SERVICE`], the item id as the key), so it holds across runs.
pub struct DbCurrencyProbes<'a> {
    db: &'a shop_core::Db,
    item_id: i64,
}

impl<'a> DbCurrencyProbes<'a> {
    pub fn new(db: &'a shop_core::Db, item_id: i64) -> Self {
        DbCurrencyProbes { db, item_id }
    }
}

impl CurrencyProbes for DbCurrencyProbes<'_> {
    fn last_probe_ms(&self) -> Result<Option<u64>, String> {
        let at = self.db.last_counted_at(CURRENCY_PROBE_SERVICE, &self.item_id.to_string()).map_err(|e| e.to_string())?;
        Ok(at.map(|t| u64::try_from(t).unwrap_or(0)))
    }

    fn record_probe(&self, at_ms: u64) -> Result<(), String> {
        let at = i64::try_from(at_ms).unwrap_or(i64::MAX);
        let day = shop_core::date::utc_date_of(at).map_err(|e| e.to_string())?.to_string();
        self.db.record_count(CURRENCY_PROBE_SERVICE, &day, &self.item_id.to_string(), at).map_err(|e| e.to_string())
    }
}

/// A currency code as a page or a hint gives it: three ASCII letters, upper-cased. `XXX` and
/// anything else ("$", "US Dollar", "") are `None`, not stated.
pub fn currency_code(s: Option<&str>) -> Option<String> {
    let c = s?.trim().to_ascii_uppercase();
    (c.len() == 3 && c.bytes().all(|b| b.is_ascii_uppercase()) && c != UNKNOWN_CURRENCY).then_some(c)
}

/// The one currency a product page states: its Open Graph product currency, else the JSON-LD
/// offers' `priceCurrency` when they all agree.
fn page_currency(body: &str, page: &Url) -> Option<String> {
    let metas = crate::html::metas(body);
    let og = metas.iter().find(|(k, _)| matches!(k.as_str(), "og:price:currency" | "product:price:currency")).and_then(|(_, v)| currency_code(Some(v)));
    og.or_else(|| {
        let mut found: Vec<String> = jsonld::candidates(body, page).iter().filter_map(|c| currency_code(c.currency.as_deref())).collect();
        found.sort();
        found.dedup();
        match found.as_slice() {
            [one] => Some(one.clone()),
            _ => None,
        }
    })
}

/// A product read: the snapshot plus what the user should know about it.
#[derive(Debug, Clone, PartialEq)]
pub struct Read {
    pub snapshot: ProductSnapshot,
    /// Plain-language notes: how a variant was chosen, an assumed currency, a fallback used.
    pub notes: Vec<String>,
    /// The option names the store lists, for offering `--variant` choices.
    pub options: Vec<String>,
}

/// How a link will be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// `locale` is "" or "/en-us"; `handle` as it appears in the link.
    Shopify { locale: String, handle: String },
    Woo { slug: String },
    Page,
}

enum Miss {
    /// Not this platform after all: read the page instead (why).
    Fallback(String),
    Stop(Stop),
}

impl From<Stop> for Miss {
    fn from(s: Stop) -> Self {
        Miss::Stop(s)
    }
}

/// Hosts under a domain whose labels are only suffix-like ("com", "co", "uk", "com.mx").
fn host_is(host: &str, name: &str) -> bool {
    let labels: Vec<&str> = host.split('.').collect();
    labels.iter().position(|l| *l == name).is_some_and(|i| i + 1 < labels.len() && labels[i + 1..].iter().all(|l| l.len() <= 3))
}

pub fn is_amazon(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    host_is(&h, "amazon") || host_is(&h, "amzn") || h == "a.co" || h.ends_with(".a.co")
}

pub fn is_ebay(host: &str) -> bool {
    host_is(&host.to_ascii_lowercase(), "ebay")
}

/// A handle or slug as it appears in a link: letters, digits, `-`, `_`, `.` and percent escapes.
fn plain_segment(s: &str) -> bool {
    !s.is_empty() && s.len() <= 255 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.%".contains(&b))
}

fn is_locale(s: &str) -> bool {
    let b = s.as_bytes();
    (b.len() == 2 && b.iter().all(u8::is_ascii_alphabetic)) || (b.len() == 5 && b[2] == b'-' && b[..2].iter().chain(&b[3..]).all(u8::is_ascii_alphabetic))
}

/// The link as shop-hub reads it: https (http is upgraded), no fragment.
pub fn normalize_url(input: &str) -> Result<Url, Stop> {
    let t = input.trim();
    let bad = |why: &str| Stop::BadUrl { url: t.to_string(), why: why.to_string() };
    let with_scheme = if t.contains("://") { t.to_string() } else { format!("https://{t}") };
    let mut u = Url::parse(&with_scheme).map_err(|e| bad(&e.to_string()))?;
    match u.scheme() {
        "https" => {}
        "http" => u.set_scheme("https").map_err(|_| bad("it can't be read over https"))?,
        _ => return Err(bad("only web links (https) can be read")),
    }
    if u.host_str().is_none_or(|h| !h.contains('.')) {
        return Err(bad("it has no store address"));
    }
    if !u.username().is_empty() || u.password().is_some() {
        return Err(bad("links with a user name or password aren't read"));
    }
    u.set_fragment(None);
    Ok(u)
}

/// Which way a link is read. Amazon and eBay links are refused here, before any request.
pub fn route_for(u: &Url, hint: Option<StoreKind>) -> Result<Route, Stop> {
    let host = u.host_str().unwrap_or("");
    if is_amazon(host) || hint == Some(StoreKind::Amazon) {
        return Err(Stop::Amazon { url: u.to_string() });
    }
    if is_ebay(host) || hint == Some(StoreKind::Ebay) {
        return Err(Stop::EbayPage { url: u.to_string() });
    }
    let segs: Vec<&str> = u.path_segments().map(|s| s.filter(|x| !x.is_empty()).collect()).unwrap_or_default();
    let after = |word: &str| segs.iter().position(|s| s.eq_ignore_ascii_case(word)).and_then(|i| segs.get(i + 1).map(|h| (i, *h)));
    if matches!(hint, None | Some(StoreKind::Shopify)) {
        if let Some((i, handle)) = after("products") {
            let handle = handle.strip_suffix(".js").or_else(|| handle.strip_suffix(".json")).unwrap_or(handle);
            if plain_segment(handle) {
                let locale = if i > 0 && is_locale(segs[0]) { format!("/{}", segs[0]) } else { String::new() };
                return Ok(Route::Shopify { locale, handle: handle.to_string() });
            }
        }
    }
    if matches!(hint, None | Some(StoreKind::WooCommerce)) {
        let slug = after("product").map(|(_, s)| s).or_else(|| if hint == Some(StoreKind::WooCommerce) { segs.last().copied() } else { None });
        if let Some(slug) = slug.filter(|s| plain_segment(s)) {
            return Ok(Route::Woo { slug: slug.to_string() });
        }
    }
    Ok(Route::Page)
}

fn origin(u: &Url) -> String {
    u.origin().ascii_serialization()
}

impl Polite<'_> {
    /// One product read, routed by the link (see the module docs), as a first check (no
    /// currency known yet). Returns the snapshot only; [`Polite::read_product_full`] also takes a
    /// currency hint and returns the notes and the store's option names.
    pub fn read_product(&mut self, url: &str, variant: Option<&str>, kind_hint: Option<StoreKind>) -> Result<ProductSnapshot, Stop> {
        self.read_product_full(url, variant, kind_hint, None, None).map(|r| r.snapshot)
    }

    /// One product read. `currency_hint` is the currency this item's prices were last read in
    /// (its latest price point's), used where the store's data doesn't name one (Shopify's
    /// `.js`). Without a usable hint (`None`, `XXX`) a Shopify read learns the currency from the
    /// product page: one more request, on the first check, and then at most once every
    /// [`CURRENCY_PROBE_EVERY_MS`] while the page names none, as `probes` remembers (`None`:
    /// nothing remembered, the page is read whenever the currency is unknown).
    pub fn read_product_full(
        &mut self,
        url: &str,
        variant: Option<&str>,
        kind_hint: Option<StoreKind>,
        currency_hint: Option<&str>,
        probes: Option<&dyn CurrencyProbes>,
    ) -> Result<Read, Stop> {
        let u = normalize_url(url)?;
        let variant = variant.map(str::trim).filter(|v| !v.is_empty());
        let (miss, platform) = match route_for(&u, kind_hint)? {
            Route::Page => return self.page_read(&u, variant),
            Route::Shopify { locale, handle } => (self.shopify_read(&u, &locale, &handle, variant, currency_hint, probes), "Shopify"),
            Route::Woo { slug } => (self.woo_read(&u, &slug, variant), "WooCommerce"),
        };
        match miss {
            Ok(r) => Ok(r),
            Err(Miss::Stop(s)) => Err(s),
            Err(Miss::Fallback(why)) => {
                self.log.push(format!("not read as {platform} ({why}); reading the page"));
                let mut r = self.page_read(&u, variant)?;
                r.notes.insert(0, format!("Read from the page itself: the {platform} product data wasn't available ({why})."));
                Ok(r)
            }
        }
    }

    /// Only the Shopify `.js` route, with no fallback to the page for the price (the page may
    /// still be read once for the currency; see [`Polite::read_product_full`]).
    pub fn read_shopify(&mut self, url: &str, variant: Option<&str>, currency_hint: Option<&str>) -> Result<Read, Stop> {
        let u = normalize_url(url)?;
        let Route::Shopify { locale, handle } = route_for(&u, Some(StoreKind::Shopify))? else {
            return Err(Stop::BadUrl { url: url.to_string(), why: "it isn't a Shopify product link (/products/<handle>)".into() });
        };
        self.shopify_read(&u, &locale, &handle, variant, currency_hint, None).map_err(|m| match m {
            Miss::Stop(s) => s,
            Miss::Fallback(why) => Stop::BadData { url: u.to_string(), why: format!("not a Shopify store: {why}") },
        })
    }

    /// Only the WooCommerce Store API route, with no fallback to the page.
    pub fn read_woo(&mut self, url: &str, variant: Option<&str>) -> Result<Read, Stop> {
        let u = normalize_url(url)?;
        let Route::Woo { slug } = route_for(&u, Some(StoreKind::WooCommerce))? else {
            return Err(Stop::BadUrl { url: url.to_string(), why: "it isn't a WooCommerce product link".into() });
        };
        self.woo_read(&u, &slug, variant).map_err(|m| match m {
            Miss::Stop(s) => s,
            Miss::Fallback(why) => Stop::BadData { url: u.to_string(), why: format!("not a WooCommerce Store API: {why}") },
        })
    }

    /// Only the page route (JSON-LD, then Open Graph).
    pub fn read_page(&mut self, url: &str, variant: Option<&str>) -> Result<Read, Stop> {
        let u = normalize_url(url)?;
        route_for(&u, Some(StoreKind::Other))?;
        self.page_read(&u, variant)
    }

    /// The currency for a Shopify `.js` read: the hint when it is a currency, else the product
    /// page's, else `XXX`. The page is read when no hint names a currency, unless `probes` says
    /// it was read within the last [`CURRENCY_PROBE_EVERY_MS`]. The `.js` price is never thrown
    /// away over the page: a bot check, refusal or slow-down there leaves the currency unknown
    /// (the site's pause or wait is still recorded, and the notes say so), as do robots.txt
    /// disallowing the page, a 404 or a page without a currency. Only a failure to keep
    /// shop-hub's own records stops the read.
    fn shopify_currency(&mut self, page: &str, hint: Option<&str>, probes: Option<&dyn CurrencyProbes>, notes: &mut Vec<String>) -> Result<String, Stop> {
        if let Some(c) = currency_code(hint) {
            notes.push(format!("Prices are in {c}, as this store's product page said earlier (its product data doesn't name a currency)."));
            return Ok(c);
        }
        if let Some(p) = probes {
            let now = self.now_ms();
            // A time in the future is a clock that moved back: it doesn't hold the page off.
            let recent = p.last_probe_ms().map_err(Stop::Storage)?.filter(|t| *t <= now && now - t < CURRENCY_PROBE_EVERY_MS);
            if let Some(at) = recent {
                notes.push(format!(
                    "The store's product data doesn't name its currency, and asking its product page on {} didn't give one, \
                     so the price is kept with the currency {UNKNOWN_CURRENCY} (not stated); target and drop alerts don't compare it. \
                     The page is asked again at most once every 7 days.",
                    when(at)
                ));
                return Ok(UNKNOWN_CURRENCY.to_string());
            }
        }
        // What the page said: a currency, or why there is none, and whether the store answered
        // (only then does the read count against the once-a-week limit).
        let (said, answered): (Result<String, String>, bool) = match self.get(page) {
            Ok(f) if f.response.status == 200 => (page_currency(&f.response.body, &f.url).ok_or_else(|| "its product page doesn't either".to_string()), true),
            Ok(f) => (Err(format!("its product page answered {}", f.response.status)), true),
            Err(Stop::Storage(e)) => return Err(Stop::Storage(e)),
            Err(Stop::Disallowed { .. }) => (Err("its robots.txt doesn't allow reading the product page".into()), true),
            Err(Stop::Challenge { why, .. }) => (
                Err(format!("its product page showed a bot check ({why}); shop-hub never tries to get around one and leaves the site alone for a day")),
                true,
            ),
            Err(Stop::Refused { status, .. }) => {
                (Err(format!("its product page refused shop-hub ({}); shop-hub leaves the site alone for a day", refusal_words(status))), true)
            }
            Err(Stop::RateLimited { why, .. }) => (Err(format!("its product page asked shop-hub to slow down ({why})")), true),
            Err(Stop::Redirect { location, .. }) => (Err(format!("its product page sends shop-hub elsewhere ({location})")), true),
            // Nothing was answered: the next check asks again.
            Err(Stop::Network { err, .. }) => (Err(format!("its product page couldn't be reached ({err})")), false),
            Err(Stop::CoolingDown { until_ms, why, .. }) => (Err(format!("the site is left alone until {} ({why}), so its product page wasn't asked", when(until_ms))), false),
            Err(Stop::WaitAsked { until_ms, .. }) => (Err(format!("the site asked shop-hub to wait until {}, so its product page wasn't asked", when(until_ms))), false),
            Err(Stop::SiteBusy { .. }) => (Err("another shop-hub process is reading the site, so its product page wasn't asked".into()), false),
            Err(_) => (Err("its product page couldn't be read".into()), false),
        };
        if let (true, Some(p)) = (answered, probes) {
            p.record_probe(self.now_ms()).map_err(Stop::Storage)?;
        }
        match said {
            Ok(c) => {
                notes.push(format!("Prices are in {c}, as the store's product page says (its product data doesn't name a currency)."));
                Ok(c)
            }
            Err(why) => {
                let again = if answered { "shop-hub reads the page for its currency again in 7 days." } else { "The next check tries the page again." };
                notes.push(format!(
                    "The store's product data doesn't name its currency and {why}, so the price is kept with the currency {UNKNOWN_CURRENCY} (not stated); \
                     target and drop alerts don't compare it. {again}"
                ));
                Ok(UNKNOWN_CURRENCY.to_string())
            }
        }
    }

    fn shopify_read(&mut self, u: &Url, locale: &str, handle: &str, variant: Option<&str>, currency_hint: Option<&str>, probes: Option<&dyn CurrencyProbes>) -> Result<Read, Miss> {
        let base = origin(u);
        let js = format!("{base}{locale}/products/{handle}.js");
        let f = match self.get_api(&js) {
            Ok(f) => f,
            Err(Stop::Disallowed { .. }) => return Err(Miss::Fallback("robots.txt doesn't allow its product data".into())),
            Err(s) => return Err(s.into()),
        };
        match f.response.status {
            200 => {}
            404 => return Err(Miss::Fallback(format!("{} answered 404", f.url))),
            // The store keeps its product data to itself; its public page may still be read.
            status @ (401 | 403) => return Err(Miss::Fallback(format!("{} answered {}", f.url, refusal_words(status)))),
            status => return Err(Stop::Status { url: f.url.to_string(), status }.into()),
        }
        let p = shopify::parse_js(&f.response.body).map_err(Miss::Fallback)?;
        let link_variant = u.query_pairs().find(|(k, _)| k == "variant").and_then(|(_, v)| v.parse::<u64>().ok());
        let opts: Vec<Opt> = p.variants.iter().map(|v| Opt { title: &v.title, values: v.values.iter().map(String::as_str).collect(), available: v.available, id: v.id }).collect();
        let (i, note) = picked(pick(&opts, variant, link_variant), u, variant)?;
        let v = &p.variants[i];
        let several = p.variants.len() > 1;
        // The final .js address knows the current handle, even after a redirect.
        let handle = if p.handle.is_empty() { handle.to_string() } else { p.handle.clone() };
        let product_page = format!("{base}{locale}/products/{handle}");
        let mut page = product_page.clone();
        if let (true, Some(id)) = (several, v.id) {
            page.push_str(&format!("?variant={id}"));
        }
        let mut notes: Vec<String> = note.into_iter().collect();
        let currency = self.shopify_currency(&product_page, currency_hint, probes, &mut notes)?;
        Ok(Read {
            snapshot: ProductSnapshot {
                title: p.title.clone(),
                variant: (several || !is_default_title(&v.title)).then(|| v.title.clone()),
                price_cents: v.price,
                compare_at_cents: v.compare_at,
                currency,
                in_stock: v.available,
                image_url: v.image.clone().or_else(|| p.image.clone()),
                url: page,
                source: ReadSource::ShopifyProductJs,
                read_at: self.now_ms() as i64,
            },
            notes,
            options: p.variants.iter().map(|v| v.title.clone()).filter(|t| !is_default_title(t)).collect(),
        })
    }

    fn woo_read(&mut self, u: &Url, slug: &str, variant: Option<&str>) -> Result<Read, Miss> {
        let base = origin(u);
        let api = format!("{base}/wp-json/wc/store/v1/products?slug={slug}");
        let f = match self.get_api(&api) {
            Ok(f) => f,
            Err(Stop::Disallowed { .. }) => return Err(Miss::Fallback("robots.txt doesn't allow its Store API".into())),
            Err(s) => return Err(s.into()),
        };
        match f.response.status {
            200 => {}
            404 => return Err(Miss::Fallback("there is no WooCommerce Store API here (404)".into())),
            // A WordPress REST lock: the API is closed, the public page may still be read.
            status @ (401 | 403) => return Err(Miss::Fallback(format!("its Store API answered {}", refusal_words(status)))),
            status => return Err(Stop::Status { url: f.url.to_string(), status }.into()),
        }
        let p = match woo::parse_slug_answer(&f.response.body).map_err(Miss::Fallback)? {
            Some(p) => p,
            None => return Err(Miss::Fallback(format!("the Store API has no product {slug:?}"))),
        };
        let page = p.permalink.clone().and_then(|l| Url::parse(&l).ok()).filter(|l| same_site(l, u)).map_or_else(|| u.to_string(), |l| l.to_string());
        let labels: Vec<(u64, Vec<String>)> = p.variations.iter().map(|v| (v.id, p.variation_values(v))).collect();
        let titles: Vec<String> = labels.iter().map(|(_, vals)| vals.join(" / ")).collect();
        let mut notes = Vec::new();
        let snap = |w: &WooProduct, label: Option<String>, price, at: i64| ProductSnapshot {
            title: p.name.clone(),
            variant: label,
            price_cents: price,
            compare_at_cents: w.regular.filter(|r| price.is_some_and(|p| *r > p)),
            currency: w.currency.clone(),
            in_stock: w.in_stock,
            image_url: w.image.clone().or_else(|| p.image.clone()),
            url: page.clone(),
            source: ReadSource::WooStoreApi,
            read_at: at,
        };
        if !p.is_variable() {
            if let Some(w) = variant {
                if !has_words(&norm(&p.name), &norm(w)) {
                    return Err(Stop::VariantNotFound { url: u.to_string(), wanted: w.to_string(), options: vec![] }.into());
                }
            }
            return Ok(Read { snapshot: snap(&p, variant.map(str::to_string), p.price, self.now_ms() as i64), notes, options: vec![] });
        }
        let Some(wanted) = variant else {
            let (lo, hi) = p.range.unwrap_or((p.price.unwrap_or(0), p.price.unwrap_or(0)));
            let price = p.range.map(|r| r.0).or(p.price);
            if lo != hi {
                notes.push(format!(
                    "{} options from {} to {} {}; this is the lowest. Add the item with --variant to follow one.",
                    titles.len(),
                    crate::money::show(lo),
                    crate::money::show(hi),
                    p.currency
                ));
            } else {
                notes.push("Several options; stock is for the product as a whole. Add the item with --variant to follow one.".into());
            }
            return Ok(Read { snapshot: snap(&p, None, price, self.now_ms() as i64), notes, options: titles });
        };
        let opts: Vec<Opt> = titles.iter().zip(&labels).map(|(t, (id, vals))| Opt { title: t, values: vals.iter().map(String::as_str).collect(), available: None, id: Some(*id) }).collect();
        let (i, _) = picked(pick(&opts, Some(wanted), None), u, Some(wanted))?;
        let id = labels[i].0;
        // One more request, for the named variation only.
        let vf = self.get_api(&format!("{base}/wp-json/wc/store/v1/products/{id}"))?;
        match vf.response.status {
            200 => {}
            status @ (401 | 403) => return Err(Miss::Fallback(format!("its Store API answered {} for the variation", refusal_words(status)))),
            status => return Err(Stop::Status { url: vf.url.to_string(), status }.into()),
        }
        let json: serde_json::Value = serde_json::from_str(&vf.response.body).map_err(|_| Stop::BadData { url: vf.url.to_string(), why: "the variation answer isn't JSON".into() })?;
        let v = woo::parse_product(&json).map_err(|why| Stop::BadData { url: vf.url.to_string(), why })?;
        Ok(Read { snapshot: snap(&v, Some(titles[i].clone()), v.price, self.now_ms() as i64), notes, options: titles })
    }

    fn page_read(&mut self, u: &Url, variant: Option<&str>) -> Result<Read, Stop> {
        let f = self.get(u.as_str())?;
        if !(200..=299).contains(&f.response.status) {
            return Err(Stop::Status { url: f.url.to_string(), status: f.response.status });
        }
        let body = &f.response.body;
        let cands = jsonld::candidates(body, &f.url);
        let options: Vec<String> = {
            let mut o: Vec<String> = Vec::new();
            for l in cands.iter().filter_map(|c| c.label.clone()) {
                if !o.contains(&l) {
                    o.push(l);
                }
            }
            o
        };
        let (choice, source) = match jsonld::choose(&cands, variant) {
            Choice::NoPrice => (jsonld::open_graph(body, variant), ReadSource::OpenGraph),
            c => (c, ReadSource::JsonLd),
        };
        let (choice, source) = match (choice, variant) {
            (Choice::NoPrice, None) => (jsonld::walmart(body, &f.url), ReadSource::JsonLd),
            (c, _) => (c, source),
        };
        let url = f.url.to_string();
        let c = match choice {
            Choice::One(c) => c,
            Choice::Ambiguous(candidates) => return Err(Stop::Ambiguous { url, candidates }),
            Choice::NotFound(options) => return Err(Stop::VariantNotFound { url, wanted: variant.unwrap_or("").to_string(), options }),
            Choice::NoPrice => return Err(Stop::NoProductData { url }),
        };
        Ok(self.page_snapshot(&f.url, body, c, variant, source, options))
    }

    fn page_snapshot(&self, page: &Url, body: &str, c: Candidate, variant: Option<&str>, source: ReadSource, options: Vec<String>) -> Read {
        let mut notes = Vec::new();
        let currency = currency_code(c.currency.as_deref()).unwrap_or_else(|| {
            notes.push(format!(
                "The page doesn't say which currency the price is in, so it is kept with the currency {UNKNOWN_CURRENCY} (not stated); \
                 target and drop alerts don't compare it."
            ));
            UNKNOWN_CURRENCY.into()
        });
        let mut price = c.price;
        if let (None, Some((lo, _))) = (price, c.range) {
            price = Some(lo);
        }
        // The product's own address when the page names one on this site, else the page read.
        let url = c.product_url.as_deref().and_then(|p| page.join(p).ok()).filter(|p| same_site(p, page) && p.scheme() == "https").unwrap_or_else(|| page.clone());
        let title = if c.product.is_empty() { crate::html::title(body).unwrap_or_else(|| url.to_string()) } else { c.product.clone() };
        Read {
            snapshot: ProductSnapshot {
                title,
                variant: variant.map(|w| c.label.clone().unwrap_or_else(|| w.to_string())),
                price_cents: price,
                compare_at_cents: c.compare_at,
                currency,
                in_stock: c.in_stock,
                image_url: c.image.as_deref().and_then(|i| page.join(i).ok()).map(|i| i.to_string()),
                url: url.to_string(),
                source,
                read_at: self.now_ms() as i64,
            },
            notes,
            options,
        }
    }
}

fn picked(p: Picked, u: &Url, wanted: Option<&str>) -> Result<(usize, Option<String>), Stop> {
    let wanted = wanted.unwrap_or("").to_string();
    match p {
        Picked::At(i, note) => Ok((i, note)),
        Picked::NotFound(options) => Err(Stop::VariantNotFound { url: u.to_string(), wanted, options }),
        Picked::Unclear(matches) => Err(Stop::VariantUnclear { url: u.to_string(), wanted, matches }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(url: &str, hint: Option<StoreKind>) -> Result<Route, Stop> {
        route_for(&normalize_url(url)?, hint)
    }

    #[test]
    fn links_pick_their_route() {
        let shop = |l: &str, h: &str| Ok(Route::Shopify { locale: l.into(), handle: h.into() });
        assert_eq!(route("https://quill.test/products/lamp9-v2", None), shop("", "lamp9-v2"));
        assert_eq!(route("quill.test/collections/lamps/products/lamp9-v2?variant=4", None), shop("", "lamp9-v2"));
        assert_eq!(route("https://quill.test/en-ca/products/lamp9-v2.js", None), shop("/en-ca", "lamp9-v2"));
        assert_eq!(route("http://acme.test/product/lamp9-solid/", None), Ok(Route::Woo { slug: "lamp9-solid".into() }));
        assert_eq!(route("https://acme.test/shop/lamp9-solid/", Some(StoreKind::WooCommerce)), Ok(Route::Woo { slug: "lamp9-solid".into() }));
        assert_eq!(route("https://store.test/item/123", None), Ok(Route::Page));
        assert_eq!(route("https://quill.test/products/lamp9", Some(StoreKind::Other)), Ok(Route::Page));
    }

    #[test]
    fn amazon_and_ebay_are_refused_and_lookalikes_are_not() {
        for a in ["https://www.amazon.com/dp/B0X", "https://smile.amazon.co.uk/x", "https://amazon.com.mx/x", "https://amzn.to/abc", "https://a.co/d/xyz"] {
            assert!(matches!(route(a, None), Err(Stop::Amazon { .. })), "{a}");
        }
        assert!(matches!(route("https://store.test/x", Some(StoreKind::Amazon)), Err(Stop::Amazon { .. })));
        assert!(matches!(route("https://www.ebay.com/itm/123", None), Err(Stop::EbayPage { .. })));
        for fine in ["https://amazonaws-fans.test/x", "https://amazon.example.org/x", "https://myebaystuff.test/x"] {
            assert!(route(fine, None).is_ok(), "{fine}");
        }
    }

    #[test]
    fn links_are_normalised() {
        assert_eq!(normalize_url("http://shop.test/products/a#top").unwrap().as_str(), "https://shop.test/products/a");
        assert!(normalize_url("ftp://shop.test/x").is_err());
        assert!(normalize_url("https://user:pw@shop.test/x").is_err());
        assert!(normalize_url("localhost/x").is_err());
    }
}
