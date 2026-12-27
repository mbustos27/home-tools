//! Offline tests: a fake web with invented stores and fixtures, and a fake clock that records
//! every wait instead of waiting. Nothing here reaches the network except the one `#[ignore]`d
//! live test at the end, run by hand.

use crate::polite::{BOT_CHECK_COOLDOWN_MS, ROBOTS_TTL_MS};
use crate::testkit::*;
use crate::ucp::{Endpoint, Ucp, READ_TOOLS};
use crate::*;
use shop_core::model::{ReadSource, StoreKind};

const T0: u64 = 1_800_000_000_000;

const SHOPIFY_JS: &str = include_str!("../fixtures/shopify_product.js");
const WOO_SIMPLE: &str = include_str!("../fixtures/woo_simple.json");
const WOO_VARIABLE: &str = include_str!("../fixtures/woo_variable.json");
const WOO_VARIATION: &str = include_str!("../fixtures/woo_variation_601.json");
const LD_SIMPLE: &str = include_str!("../fixtures/ld_simple.html");
const LD_GRAPH: &str = include_str!("../fixtures/ld_graph.html");
const LD_AGGREGATE: &str = include_str!("../fixtures/ld_aggregate.html");
const LD_AGGREGATE_SAME: &str = include_str!("../fixtures/ld_aggregate_same.html");
const LD_GROUP: &str = include_str!("../fixtures/ld_product_group.html");
const OG_ONLY: &str = include_str!("../fixtures/og_only.html");
const MULTI_PRICE: &str = include_str!("../fixtures/multi_price.html");
const CLOUDFLARE: &str = include_str!("../fixtures/cloudflare.html");

const QUILL_JS: &str = "https://quill.test/products/kestrel-solid-lamp.js";

/// Nothing a test triggers may ask for a catalog listing, cart or checkout.
fn assert_polite(web: &FakeWeb) {
    for u in web.urls() {
        let l = u.to_ascii_lowercase();
        assert!(!l.contains("products.json") && !l.contains("/cart") && !l.contains("/checkout"), "a forbidden request was made: {u}");
    }
}

/// A first check (no currency known yet); [`read_hinted`] for a later one.
fn read(web: &FakeWeb, clock: &FakeClock, state: &MemoryHostState, url: &str, variant: Option<&str>, hint: Option<StoreKind>) -> Result<Read, Stop> {
    read_hinted(web, clock, state, url, variant, hint, None)
}

fn read_hinted(web: &FakeWeb, clock: &FakeClock, state: &MemoryHostState, url: &str, variant: Option<&str>, hint: Option<StoreKind>, currency: Option<&str>) -> Result<Read, Stop> {
    let mut p = Polite::new(web, clock, state);
    let r = p.read_product_full(url, variant, hint, currency, None);
    assert_polite(web);
    r
}

// ------------------------------------------------------------------------------------------
// Shopify
// ------------------------------------------------------------------------------------------

#[test]
fn shopify_reads_one_product_js_after_robots_and_picks_the_named_variant() {
    let web = FakeWeb::new().robots("https://quill.test").get(QUILL_JS, vec![ok(SHOPIFY_JS)]);
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    // A later check: the currency is known from the first one.
    let r = read_hinted(&web, &clock, &state, "https://quill.test/collections/lamps/products/kestrel-solid-lamp", Some("matte black"), None, Some("usd")).unwrap();
    let s = &r.snapshot;
    assert_eq!(s.title, "Kestrel 2.5\" Solid Lamp");
    assert_eq!(s.variant.as_deref(), Some("Matte Black"));
    assert_eq!((s.price_cents, s.compare_at_cents, s.in_stock), (Some(5999), Some(6999), Some(true)));
    assert_eq!((s.currency.as_str(), s.source), ("USD", ReadSource::ShopifyProductJs));
    assert_eq!(s.url, "https://quill.test/products/kestrel-solid-lamp?variant=70012");
    assert_eq!(s.image_url.as_deref(), Some("https://cdn.shop.test/files/kestrel-black.jpg"));
    assert_eq!(s.read_at, (T0 + 5_000) as i64);
    assert!(r.notes.iter().any(|n| n.contains("in USD") && n.contains("earlier")), "{:?}", r.notes);
    assert_eq!(r.options, ["Silver", "Matte Black", "Gold"]);
    assert_eq!(web.urls(), ["GET https://quill.test/robots.txt", &format!("GET {QUILL_JS}")]);
    assert_eq!(*clock.sleeps.borrow(), [5_000], "5 s between robots.txt and the product");
}

#[test]
fn shopify_without_a_name_follows_the_link_then_the_first_in_stock() {
    let web = FakeWeb::new().robots("https://quill.test").get(QUILL_JS, vec![ok(SHOPIFY_JS)]);
    let state = MemoryHostState::new();
    let clock = FakeClock::at(T0);
    let r = read(&web, &clock, &state, "https://quill.test/products/kestrel-solid-lamp", None, None).unwrap();
    assert_eq!(r.snapshot.variant.as_deref(), Some("Matte Black"), "Silver is out of stock");
    assert!(r.notes[0].contains("first in stock"));
    let r = read(&web, &clock, &state, "https://quill.test/products/kestrel-solid-lamp?variant=70013", None, None).unwrap();
    assert_eq!((r.snapshot.variant.as_deref(), r.snapshot.price_cents, r.snapshot.compare_at_cents), (Some("Gold"), Some(6499), None));
    let e = read(&web, &clock, &state, "https://quill.test/products/kestrel-solid-lamp", Some("Copper"), None).unwrap_err();
    assert!(matches!(&e, Stop::VariantNotFound { options, .. } if options == &["Silver", "Matte Black", "Gold"]), "{e:?}");
    assert!(e.to_string().contains("Silver, Matte Black, Gold"));
}

#[test]
fn a_store_that_is_not_shopify_is_read_from_its_page() {
    let web = FakeWeb::new()
        .robots("https://plover.test")
        .get("https://plover.test/products/stash-jar.js", vec![resp(404, &[("Content-Type", "text/html")], "<html>Not found</html>")])
        .get("https://plover.test/products/stash-jar", vec![ok(LD_SIMPLE)]);
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    let r = read(&web, &clock, &state, "https://plover.test/products/stash-jar", None, None).unwrap();
    let s = &r.snapshot;
    assert_eq!((s.title.as_str(), s.price_cents, s.compare_at_cents, s.in_stock), ("Plover Stash Jar", Some(1850), Some(2400), Some(true)));
    assert_eq!((s.source, s.url.as_str()), (ReadSource::JsonLd, "https://plover.test/goods/stash-jar"));
    assert_eq!(s.image_url.as_deref(), Some("https://plover.test/img/jar-1.jpg"));
    assert!(r.notes[0].contains("Shopify"), "{:?}", r.notes);
    assert_eq!(web.urls().len(), 3);
    // Asked for the .js route alone, the same store is "not Shopify", plainly.
    let e = Polite::new(&web, &clock, &state).read_shopify("https://plover.test/products/stash-jar", None, None).unwrap_err();
    assert!(matches!(e, Stop::BadData { ref why, .. } if why.contains("not a Shopify store")), "{e:?}");
}

#[test]
fn catalog_listings_carts_and_checkouts_are_never_requested() {
    let web = FakeWeb::new().robots("https://quill.test");
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    let mut p = Polite::new(&web, &clock, &state);
    for bad in [
        "https://quill.test/products.json",
        "https://quill.test/collections/all/products.json?limit=250&page=2",
        "https://quill.test/cart.js",
        "https://quill.test/checkouts/1",
        "https://quill.test/?rest_route=/wc/store/v1/products&per_page=100",
        "https://quill.test/products%2Ejson",
    ] {
        assert!(matches!(p.get(bad), Err(Stop::BadUrl { .. })), "{bad}");
    }
    assert!(matches!(p.post_json("https://quill.test/cart/add.js", "{}", true), Err(Stop::BadUrl { .. })));
    assert!(matches!(p.post_json("https://quill.test/checkouts", "{}", true), Err(Stop::BadUrl { .. })));
    assert!(web.urls().is_empty(), "refused before any request, robots.txt included");
}

// ------------------------------------------------------------------------------------------
// WooCommerce
// ------------------------------------------------------------------------------------------

const WOO_SLUG_SIMPLE: &str = "https://woo.test/wp-json/wc/store/v1/products?slug=heron-tray";
const WOO_SLUG_VARIABLE: &str = "https://woo.test/wp-json/wc/store/v1/products?slug=osprey-solid-lamp";

#[test]
fn woocommerce_simple_product_from_the_store_api() {
    let web = FakeWeb::new().robots("https://woo.test").get(WOO_SLUG_SIMPLE, vec![ok(WOO_SIMPLE)]);
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    let r = read(&web, &clock, &state, "https://woo.test/product/heron-tray/", None, None).unwrap();
    let s = &r.snapshot;
    assert_eq!((s.title.as_str(), s.price_cents, s.compare_at_cents, s.in_stock), ("Heron Rolling Tray & Lid", Some(2400), Some(2999), Some(true)));
    assert_eq!((s.source, s.currency.as_str(), s.url.as_str()), (ReadSource::WooStoreApi, "USD", "https://woo.test/product/heron-tray/"));
    assert_eq!(s.variant, None);
}

#[test]
fn woocommerce_named_variant_costs_exactly_one_more_request() {
    let web = FakeWeb::new()
        .robots("https://woo.test")
        .get(WOO_SLUG_VARIABLE, vec![ok(WOO_VARIABLE)])
        .get("https://woo.test/wp-json/wc/store/v1/products/601", vec![ok(WOO_VARIATION)]);
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    let r = read(&web, &clock, &state, "https://woo.test/product/osprey-solid-lamp/", Some("Matte Black"), None).unwrap();
    let s = &r.snapshot;
    assert_eq!((s.variant.as_deref(), s.price_cents, s.compare_at_cents, s.in_stock), (Some("Matte Black"), Some(6499), Some(6999), Some(false)));
    assert_eq!(s.title, "Osprey Solid Body Lamp");
    assert_eq!(s.image_url.as_deref(), Some("https://woo.test/wp-content/uploads/osprey-black.jpg"));
    assert_eq!(web.urls().len(), 3, "robots, product, the one variation");
    assert_eq!(*clock.sleeps.borrow(), [5_000, 5_000]);
}

#[test]
fn woocommerce_without_a_variant_uses_the_lowest_price_and_says_so() {
    let web = FakeWeb::new().robots("https://woo.test").get(WOO_SLUG_VARIABLE, vec![ok(WOO_VARIABLE)]);
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    let r = read(&web, &clock, &state, "https://woo.test/product/osprey-solid-lamp/", None, None).unwrap();
    assert_eq!((r.snapshot.price_cents, r.snapshot.variant.as_deref()), (Some(6999), None));
    assert!(r.notes[0].contains("69.99 to 84.99 USD") && r.notes[0].contains("lowest"), "{:?}", r.notes);
    assert_eq!(r.options, ["Matte Black", "Silver", "Copper"]);
    let e = read(&web, &clock, &state, "https://woo.test/product/osprey-solid-lamp/", Some("Gold"), None).unwrap_err();
    assert!(matches!(e, Stop::VariantNotFound { ref options, .. } if options.len() == 3));
    assert!(!web.urls().iter().any(|u| u.ends_with("/products/601")), "no variation read without a match");
}

#[test]
fn a_site_without_the_store_api_is_read_from_its_page() {
    let web = FakeWeb::new()
        .robots("https://wren.test")
        .get("https://wren.test/wp-json/wc/store/v1/products?slug=wren-clock", vec![resp(404, &[], "{\"code\":\"rest_no_route\"}")])
        .get("https://wren.test/product/wren-clock/", vec![ok(LD_GRAPH)]);
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    let r = read(&web, &clock, &state, "https://wren.test/product/wren-clock/", Some("white"), None).unwrap();
    assert_eq!((r.snapshot.source, r.snapshot.price_cents, r.snapshot.in_stock), (ReadSource::JsonLd, Some(2499), Some(false)));
    assert!(r.notes[0].contains("WooCommerce"));
}

// ------------------------------------------------------------------------------------------
// JSON-LD and Open Graph
// ------------------------------------------------------------------------------------------

fn page_read(url: &str, html: &str, variant: Option<&str>) -> Result<Read, Stop> {
    let origin = url::Url::parse(url).unwrap().origin().ascii_serialization();
    let web = FakeWeb::new().robots(&origin).get(url, vec![ok(html)]);
    read(&web, &FakeClock::at(T0), &MemoryHostState::new(), url, variant, None)
}

#[test]
fn json_ld_graph_offers_are_matched_by_name_and_refused_when_unclear() {
    let url = "https://wren.test/shop/wren-clock/";
    let r = page_read(url, LD_GRAPH, Some("White")).unwrap();
    assert_eq!(r.snapshot.variant.as_deref(), Some("Wren Desk Clock - White"));
    assert_eq!((r.snapshot.price_cents, r.snapshot.in_stock), (Some(2499), Some(false)));
    assert_eq!(r.snapshot.image_url.as_deref(), Some("https://wren.test/img/clock.jpg"));
    let gold = page_read(url, LD_GRAPH, Some("gold edition")).unwrap();
    assert_eq!(gold.snapshot.price_cents, Some(3499));
    let e = page_read(url, LD_GRAPH, None).unwrap_err();
    let Stop::Ambiguous { candidates, .. } = &e else { panic!("{e:?}") };
    assert_eq!(candidates.len(), 3, "{candidates:?}");
    assert!(candidates.iter().all(|c| !c.contains("Not me")), "breadcrumb items are not the product");
    assert!(e.to_string().contains("won't guess"));
}

#[test]
fn aggregate_offers_give_a_price_only_when_low_and_high_agree() {
    let e = page_read("https://finch.test/p/bubbler", LD_AGGREGATE, None).unwrap_err();
    assert!(matches!(&e, Stop::Ambiguous { candidates, .. } if candidates[0].contains("39.00 to 59.00 USD")), "{e:?}");
    let r = page_read("https://finch.test/p/bubbler", LD_AGGREGATE_SAME, None).unwrap();
    assert_eq!((r.snapshot.price_cents, r.snapshot.in_stock, r.snapshot.currency.as_str()), (Some(4500), Some(true), "USD"));
}

#[test]
fn product_group_variants_are_matched_exactly_before_by_words() {
    let url = "https://swift.test/p/swift-lamp";
    let r = page_read(url, LD_GROUP, Some("Matte Black")).unwrap();
    assert_eq!((r.snapshot.price_cents, r.snapshot.in_stock), (Some(4400), Some(true)));
    assert_eq!(r.snapshot.image_url.as_deref(), Some("https://swift.test/img/mb.jpg"));
    assert_eq!(r.snapshot.variant.as_deref(), Some("Swift Desk Lamp (Matte Black)"));
    assert!(matches!(page_read(url, LD_GROUP, Some("black")), Err(Stop::Ambiguous { .. })), "Matte Black 44 vs Black Chrome 49");
    assert!(matches!(page_read(url, LD_GROUP, None), Err(Stop::Ambiguous { .. })));
    assert!(matches!(page_read(url, LD_GROUP, Some("Rose Gold")), Err(Stop::VariantNotFound { ref options, .. }) if options.len() == 3));
}

#[test]
fn open_graph_tags_when_there_is_no_json_ld() {
    let r = page_read("https://tern.test/mat", OG_ONLY, None).unwrap();
    let s = &r.snapshot;
    assert_eq!((s.title.as_str(), s.price_cents, s.currency.as_str(), s.in_stock), ("Tern Desk Mat", Some(1200), "USD", Some(false)));
    assert_eq!((s.source, s.url.as_str()), (ReadSource::OpenGraph, "https://tern.test/mat"));
    assert!(matches!(page_read("https://tern.test/mat", OG_ONLY, Some("Large")), Err(Stop::VariantNotFound { .. })));
}

#[test]
fn several_prices_and_no_variant_is_ambiguous_not_a_guess() {
    let e = page_read("https://gull.test/set", MULTI_PRICE, None).unwrap_err();
    let msg = e.to_string();
    assert!(matches!(e, Stop::Ambiguous { ref candidates, .. } if candidates.len() == 3));
    assert!(msg.contains("15.00 USD") && msg.contains("25.00 USD") && msg.contains("35.00 USD, out of stock"), "{msg}");
}

// Review 1, #6: a price whose currency nobody stated is kept as ISO 4217 "XXX", never as USD.
#[test]
fn walmart_gives_its_own_price_for_the_item_in_the_link() {
    let url = "https://www.walmart.com/ip/Quill-Soap/123";
    let page = |id: &str, seller: &str| {
        format!(
            r#"<html><script id="__NEXT_DATA__" type="application/json">{{"props":{{"pageProps":{{"initialData":{{"data":{{"product":{{"usItemId":"{id}","name":"Quill Soap 12 oz","sellerName":"{seller}","availabilityStatus":"IN_STOCK","priceInfo":{{"currentPrice":{{"price":5.38,"currencyUnit":"USD"}}}}}}}}}}}}}}}}</script></html>"#
        )
    };
    let r = page_read(url, &page("123", "Walmart.com"), None).unwrap().snapshot;
    assert_eq!((&*r.title, r.price_cents, &*r.currency, r.in_stock), ("Quill Soap 12 oz", Some(538), "USD", Some(true)));
    assert!(page_read(url, &page("999", "Walmart.com"), None).is_err(), "another item");
    assert!(page_read(url, &page("123", "Some Reseller"), None).is_err(), "another seller");
    assert!(page_read("https://shop.test/ip/Quill-Soap/123", &page("123", "Walmart.com"), None).is_err(), "another store");
}

#[test]
fn a_page_that_names_no_currency_is_kept_as_xxx_not_usd() {
    let og = "<html><head><meta property=\"og:title\" content=\"Kite Mug\"><meta property=\"product:price:amount\" content=\"18.00\"></head></html>";
    let r = page_read("https://kite.test/mug", og, None).unwrap();
    assert_eq!((r.snapshot.price_cents, r.snapshot.currency.as_str()), (Some(1800), "XXX"));
    assert!(r.notes.iter().any(|n| n.contains("XXX")), "{:?}", r.notes);
    // JSON-LD with a currency that isn't a currency code counts as none.
    let ld = "<script type=\"application/ld+json\">{\"@type\":\"Product\",\"name\":\"Kite Bowl\",\"offers\":{\"price\":\"9.00\",\"priceCurrency\":\"$\"}}</script>";
    assert_eq!(page_read("https://kite.test/bowl", ld, None).unwrap().snapshot.currency, "XXX");
    // A stated one is kept, in upper case.
    assert_eq!(page_read("https://tern.test/mat", OG_ONLY, None).unwrap().snapshot.currency, "USD");
}

const QUILL_PAGE: &str = "https://quill.test/products/kestrel-solid-lamp";

fn page_with_currency(code: &str) -> String {
    format!("<html><head><title>Kestrel</title><meta property=\"og:price:amount\" content=\"59.99\"><meta property=\"og:price:currency\" content=\"{code}\"></head></html>")
}

#[test]
fn shopify_first_check_learns_the_currency_from_the_product_page() {
    let web = FakeWeb::new().robots("https://quill.test").get(QUILL_JS, vec![ok(SHOPIFY_JS)]).get(QUILL_PAGE, vec![ok(&page_with_currency("cad"))]);
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    let r = read(&web, &clock, &state, QUILL_PAGE, Some("Matte Black"), None).unwrap();
    assert_eq!((r.snapshot.currency.as_str(), r.snapshot.price_cents), ("CAD", Some(5999)));
    assert_eq!(r.snapshot.source, ReadSource::ShopifyProductJs, "the price still comes from the product data");
    assert!(r.notes.iter().any(|n| n.contains("CAD") && n.contains("product page")), "{:?}", r.notes);
    assert_eq!(web.urls(), ["GET https://quill.test/robots.txt", &format!("GET {QUILL_JS}"), &format!("GET {QUILL_PAGE}")]);
    assert_eq!(*clock.sleeps.borrow(), [5_000, 5_000]);
    // A JSON-LD page names it too.
    let web = FakeWeb::new().robots("https://quill.test").get(QUILL_JS, vec![ok(SHOPIFY_JS)]).get(QUILL_PAGE, vec![ok(LD_SIMPLE)]);
    let r = read(&web, &FakeClock::at(T0), &MemoryHostState::new(), QUILL_PAGE, Some("Gold"), None).unwrap();
    assert_eq!((r.snapshot.currency.as_str(), r.snapshot.price_cents), ("USD", Some(6499)), "price from .js, currency from the page");
}

#[test]
fn shopify_later_checks_take_the_currency_hint_and_ask_nothing_more() {
    let web = FakeWeb::new().robots("https://quill.test").get(QUILL_JS, vec![ok(SHOPIFY_JS)]).get(QUILL_PAGE, vec![ok(&page_with_currency("CAD"))]);
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    let r = read_hinted(&web, &clock, &state, QUILL_PAGE, Some("Gold"), None, Some("EUR")).unwrap();
    assert_eq!(r.snapshot.currency, "EUR");
    assert_eq!(web.urls(), ["GET https://quill.test/robots.txt", &format!("GET {QUILL_JS}")], "no page read");
    // A hint that isn't a currency ("XXX": still unknown) means the page is asked again.
    for hint in ["XXX", "$", ""] {
        let r = read_hinted(&web, &clock, &state, QUILL_PAGE, Some("Gold"), None, Some(hint)).unwrap();
        assert_eq!(r.snapshot.currency, "CAD", "{hint:?}");
    }
}

#[test]
fn shopify_currency_stays_unknown_when_the_page_cannot_say() {
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    let no_currency = "<html><head><title>Kestrel</title></head><body>Kestrel lamp</body></html>";
    for answer in [ok(no_currency), resp(404, &[], "not found"), resp(500, &[], "oops")] {
        let web = FakeWeb::new().robots("https://quill.test").get(QUILL_JS, vec![ok(SHOPIFY_JS)]).get(QUILL_PAGE, vec![answer.clone()]);
        let r = read(&web, &clock, &state, QUILL_PAGE, Some("Gold"), None).unwrap();
        assert_eq!((r.snapshot.currency.as_str(), r.snapshot.price_cents), ("XXX", Some(6499)), "{}", answer.status);
        assert!(r.notes.iter().any(|n| n.contains("XXX") && n.contains("again in 7 days")), "{:?}", r.notes);
    }
    // robots.txt may allow the .js but not the page: the read stands, currency unknown.
    let robots = "User-agent: *\nAllow: /products/*.js$\nDisallow: /products/\n";
    let web = FakeWeb::new().get("https://quill.test/robots.txt", vec![ok(robots)]).get(QUILL_JS, vec![ok(SHOPIFY_JS)]);
    let r = read(&web, &clock, &MemoryHostState::new(), QUILL_PAGE, Some("Gold"), None).unwrap();
    assert_eq!(r.snapshot.currency, "XXX");
    assert!(!web.urls().contains(&format!("GET {QUILL_PAGE}")), "{:?}", web.urls());
}

// Review 2, #5: a bot check or a refusal on the page read only for the currency keeps the good
// `.js` read (currency XXX), still pauses the site for a day, and the notes say so.
#[test]
fn a_bot_check_or_refusal_on_the_currency_page_keeps_the_js_price() {
    let answers = [
        ("bot check", resp(403, &[("cf-mitigated", "challenge")], CLOUDFLARE)),
        ("refused", resp(403, &[("Server", "nginx")], WAF_403)),
        ("refused", resp(401, &[], "Sign in required")),
    ];
    for (said, answer) in answers {
        let web = FakeWeb::new().robots("https://quill.test").get(QUILL_JS, vec![ok(SHOPIFY_JS)]).get(QUILL_PAGE, vec![answer.clone()]);
        let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
        let r = read(&web, &clock, &state, QUILL_PAGE, Some("Gold"), None).unwrap_or_else(|e| panic!("{}: {e:?}", answer.status));
        assert_eq!((r.snapshot.currency.as_str(), r.snapshot.price_cents, r.snapshot.source), ("XXX", Some(6499), ReadSource::ShopifyProductJs), "{}", answer.status);
        assert!(state.record("quill.test").blocked_until_ms.is_some_and(|t| t >= T0 + 23 * 3_600_000), "{}: the site is still paused", answer.status);
        assert!(r.notes.iter().any(|n| n.contains(said) && n.contains("a day") && n.contains("XXX")), "{}: {:?}", answer.status, r.notes);
    }
}

// Review 2, #5: a page that names no currency is read for it at most once every 7 days per item
// (the time is kept in core's counters table), not on every check.
#[test]
fn a_page_without_a_currency_is_read_for_it_at_most_once_a_week_per_item() {
    let db = shop_core::Db::open_in_memory().unwrap();
    let no_currency = "<html><head><title>Kestrel</title></head><body>Kestrel lamp</body></html>";
    let web = FakeWeb::new().robots("https://quill.test").get(QUILL_JS, vec![ok(SHOPIFY_JS)]).get(QUILL_PAGE, vec![ok(no_currency)]);
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    let page_reads = || web.urls().iter().filter(|u| **u == format!("GET {QUILL_PAGE}")).count();
    let check = |item: i64, hint: Option<&str>| {
        let probes = DbCurrencyProbes::new(&db, item);
        Polite::new(&web, &clock, &state).read_product_full(QUILL_PAGE, Some("Gold"), None, hint, Some(&probes)).unwrap()
    };
    // The first check reads the page; it names no currency.
    assert_eq!(check(1, None).snapshot.currency, "XXX");
    assert_eq!(page_reads(), 1);
    // Later checks (the latest price point says XXX) keep the price and leave the page alone.
    for _ in 0..13 {
        clock.sleep_ms(12 * 3_600_000);
        let r = check(1, Some("XXX"));
        assert_eq!((r.snapshot.currency.as_str(), r.snapshot.price_cents), ("XXX", Some(6499)));
        assert!(r.notes.iter().any(|n| n.contains("XXX") && n.contains("7 days")), "{:?}", r.notes);
    }
    assert_eq!(page_reads(), 1, "six and a half days of checks: the page was read once");
    clock.sleep_ms(12 * 3_600_000);
    check(1, Some("XXX"));
    assert_eq!(page_reads(), 2, "a week after the first read it is read again");
    // Another item keeps its own week.
    check(2, Some("XXX"));
    assert_eq!(page_reads(), 3);
    let at = db.last_counted_at(crate::read::CURRENCY_PROBE_SERVICE, "1").unwrap();
    assert!(at.is_some_and(|t| t >= T0 as i64 + 7 * 86_400_000), "{at:?}");

    // When that memory can't be read, nothing is asked of the store.
    struct Broken;
    impl CurrencyProbes for Broken {
        fn last_probe_ms(&self) -> Result<Option<u64>, String> {
            Err("database is locked".into())
        }
        fn record_probe(&self, _: u64) -> Result<(), String> {
            Err("database is locked".into())
        }
    }
    let web = FakeWeb::new().robots("https://quill.test").get(QUILL_JS, vec![ok(SHOPIFY_JS)]).get(QUILL_PAGE, vec![ok(no_currency)]);
    let e = Polite::new(&web, &clock, &MemoryHostState::new()).read_product_full(QUILL_PAGE, Some("Gold"), None, Some("XXX"), Some(&Broken)).unwrap_err();
    assert!(matches!(e, Stop::Storage(_)), "{e:?}");
    assert!(!web.urls().contains(&format!("GET {QUILL_PAGE}")), "{:?}", web.urls());
}

#[test]
fn a_page_without_product_data_says_so() {
    let e = page_read("https://plain.test/about", "<html><head><title>About</title></head></html>", None).unwrap_err();
    assert!(matches!(e, Stop::NoProductData { .. }));
    assert!(e.to_string().contains("Add the price by hand"));
}

// ------------------------------------------------------------------------------------------
// Manners: bot checks, 429, robots.txt, redirects, spacing
// ------------------------------------------------------------------------------------------

#[test]
fn a_cloudflare_challenge_stops_at_once_and_the_host_is_left_alone_for_a_day() {
    let web = FakeWeb::new().robots("https://shop.test").get("https://shop.test/item/1", vec![resp(403, &[("cf-mitigated", "challenge"), ("Server", "cloudflare")], CLOUDFLARE)]);
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    let e = read(&web, &clock, &state, "https://shop.test/item/1", None, None).unwrap_err();
    assert!(matches!(e, Stop::Challenge { .. }) && e.is_check_stopped());
    assert_eq!(e.open_instead(), Some("https://shop.test/item/1"));
    let msg = e.to_string();
    assert!(msg.starts_with("This store showed a bot check") && msg.contains("never tries to get around it") && msg.contains("Open https://shop.test/item/1 in your own browser"), "{msg}");
    assert_eq!(web.urls().len(), 2, "no retry");
    let rec = state.record("shop.test");
    assert_eq!(rec.blocked_until_ms, Some(T0 + 5_000 + BOT_CHECK_COOLDOWN_MS));
    // A later run doesn't ask at all.
    let again = read(&web, &clock, &state, "https://shop.test/item/2", None, None).unwrap_err();
    assert!(matches!(again, Stop::CoolingDown { .. }), "{again:?}");
    assert_eq!(web.urls().len(), 2);
}

#[test]
fn a_challenge_page_with_status_200_and_shopify_430_also_stop() {
    let web = FakeWeb::new()
        .robots("https://a.test")
        .robots("https://b.test")
        .get("https://a.test/x", vec![ok(CLOUDFLARE)])
        .get("https://b.test/products/x.js", vec![resp(430, &[], "Security Rejection")]);
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    assert!(matches!(read(&web, &clock, &state, "https://a.test/x", None, None), Err(Stop::Challenge { .. })));
    let e = read(&web, &clock, &state, "https://b.test/products/x", None, None).unwrap_err();
    assert!(matches!(e, Stop::Challenge { ref why, .. } if why.contains("430")), "{e:?}");
    assert!(!web.urls().contains(&"GET https://b.test/products/x".to_string()), "no fallback past a bot check");
}

#[test]
fn one_429_is_waited_out_then_the_read_succeeds() {
    let web = FakeWeb::new().robots("https://plover.test").get("https://plover.test/jar", vec![resp(429, &[("Retry-After", "30")], ""), ok(LD_SIMPLE)]);
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    let r = read(&web, &clock, &state, "https://plover.test/jar", None, None).unwrap();
    assert_eq!(r.snapshot.price_cents, Some(1850));
    assert_eq!(*clock.sleeps.borrow(), [5_000, 30_000], "the spacing, then exactly the Retry-After");
    assert_eq!(web.urls().len(), 3);
}

#[test]
fn a_second_429_stops_and_the_wait_is_remembered_for_the_next_run() {
    let web = FakeWeb::new().robots("https://plover.test").get("https://plover.test/jar", vec![resp(429, &[("Retry-After", "10")], ""), resp(429, &[("Retry-After", "900")], "")]);
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    let e = read(&web, &clock, &state, "https://plover.test/jar", None, None).unwrap_err();
    assert!(matches!(e, Stop::RateLimited { ref why, .. } if why.contains("again")), "{e:?}");
    assert_eq!(web.urls().len(), 3);
    let now = clock.now_ms();
    assert_eq!(state.record("plover.test").retry_not_before_ms, Some(now + 900_000));
    let next = read(&web, &clock, &state, "https://plover.test/jar", None, None).unwrap_err();
    assert!(matches!(next, Stop::WaitAsked { .. }) && next.is_check_stopped());
    assert_eq!(web.urls().len(), 3, "nothing asked while told to wait");
}

#[test]
fn a_429_asking_for_more_than_two_minutes_is_not_waited() {
    let web = FakeWeb::new().robots("https://plover.test").get("https://plover.test/jar", vec![resp(429, &[("Retry-After", "600")], "")]);
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    let e = read(&web, &clock, &state, "https://plover.test/jar", None, None).unwrap_err();
    assert!(matches!(e, Stop::RateLimited { ref why, .. } if why.contains("600 s")));
    assert_eq!(*clock.sleeps.borrow(), [5_000], "no 600 s wait");
    // With the stricter manners, even a short Retry-After stops at once.
    let web = FakeWeb::new().robots("https://q.test").get("https://q.test/jar", vec![resp(429, &[("Retry-After", "5")], ""), ok(LD_SIMPLE)]);
    let mut p = Polite::new(&web, &clock, &state).with_manners(Manners { wait_out_one_429: false, ..Manners::default() });
    assert!(matches!(p.read_product("https://q.test/jar", None, None), Err(Stop::RateLimited { .. })));
    assert_eq!(web.urls().len(), 2);
}

#[test]
fn robots_disallow_is_obeyed_for_the_shop_hub_group() {
    let robots = "User-agent: *\nAllow: /\n\nUser-agent: Shop-Hub\nDisallow: /products/\n";
    let web = FakeWeb::new().get("https://quill.test/robots.txt", vec![ok(robots)]).get(QUILL_JS, vec![ok(SHOPIFY_JS)]);
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    let e = read(&web, &clock, &state, "https://quill.test/products/kestrel-solid-lamp", None, None).unwrap_err();
    assert!(matches!(e, Stop::Disallowed { .. }) && e.is_check_stopped(), "{e:?}");
    assert_eq!(web.urls(), ["GET https://quill.test/robots.txt"]);
}

#[test]
fn a_disallowed_product_js_falls_back_to_an_allowed_page() {
    let robots = "User-agent: *\nDisallow: /*.js$\n";
    let web = FakeWeb::new()
        .get("https://plover.test/robots.txt", vec![ok(robots)])
        .get("https://plover.test/products/stash-jar", vec![ok(LD_SIMPLE)]);
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    let r = read(&web, &clock, &state, "https://plover.test/products/stash-jar", None, None).unwrap();
    assert_eq!(r.snapshot.source, ReadSource::JsonLd);
    assert_eq!(web.urls().len(), 2, "the .js was never requested");
}

#[test]
fn robots_5xx_means_nothing_is_fetched() {
    let web = FakeWeb::new().get("https://quill.test/robots.txt", vec![resp(503, &[], "down")]).get(QUILL_JS, vec![ok(SHOPIFY_JS)]);
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    let e = read(&web, &clock, &state, "https://quill.test/products/kestrel-solid-lamp", None, None).unwrap_err();
    assert!(matches!(e, Stop::RobotsUnreachable { .. }) && e.is_check_stopped(), "{e:?}");
    assert_eq!(web.urls().len(), 1);
    assert!(state.record("quill.test").robots.is_none(), "an unreadable robots.txt isn't kept");
}

#[test]
fn robots_404_allows_and_robots_are_kept_at_most_a_day() {
    let web = FakeWeb::new().get("https://quill.test/robots.txt", vec![resp(404, &[], "")]).get(QUILL_JS, vec![ok(SHOPIFY_JS)]);
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    read(&web, &clock, &state, "https://quill.test/products/kestrel-solid-lamp", None, None).unwrap();
    clock.sleep_ms(3_600_000);
    read(&web, &clock, &state, "https://quill.test/products/kestrel-solid-lamp", None, None).unwrap();
    let robots_reads = || web.urls().iter().filter(|u| u.ends_with("/robots.txt")).count();
    assert_eq!(robots_reads(), 1, "kept from the first run");
    clock.sleep_ms(ROBOTS_TTL_MS);
    read(&web, &clock, &state, "https://quill.test/products/kestrel-solid-lamp", None, None).unwrap();
    assert_eq!(robots_reads(), 2, "re-read after 24 h");
}

#[test]
fn crawl_delay_lengthens_the_spacing_and_too_long_a_delay_stops() {
    let web = FakeWeb::new().get("https://quill.test/robots.txt", vec![ok("User-agent: *\nCrawl-delay: 12\n")]).get(QUILL_JS, vec![ok(SHOPIFY_JS)]);
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    read_hinted(&web, &clock, &state, "https://quill.test/products/kestrel-solid-lamp", None, None, Some("USD")).unwrap();
    assert_eq!(*clock.sleeps.borrow(), [12_000]);
    assert_eq!(state.record("quill.test").gap_ms, Some(12_000), "kept for later runs");
    let web = FakeWeb::new().get("https://slow.test/robots.txt", vec![ok("User-agent: shop-hub\nCrawl-delay: 90\n")]);
    let e = read(&web, &clock, &state, "https://slow.test/products/x", None, None).unwrap_err();
    assert!(matches!(e, Stop::CrawlDelay { secs, .. } if secs == 90.0));
    assert_eq!(web.urls().len(), 1);
}

#[test]
fn redirects_stay_on_the_site_and_are_capped() {
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    // Another site: refused, never requested.
    let web = FakeWeb::new().robots("https://shop.test").get("https://shop.test/item", vec![resp(301, &[("Location", "https://elsewhere.test/item")], "")]);
    let e = read(&web, &clock, &state, "https://shop.test/item", None, None).unwrap_err();
    assert!(matches!(e, Stop::Redirect { ref why, .. } if why == "another site"), "{e:?}");
    assert!(!web.urls().iter().any(|u| u.contains("elsewhere.test")));
    // https down to http: refused.
    let web = FakeWeb::new().robots("https://shop.test").get("https://shop.test/item", vec![resp(302, &[("Location", "http://shop.test/item")], "")]);
    assert!(matches!(read(&web, &clock, &state, "https://shop.test/item", None, None), Err(Stop::Redirect { .. })));
    // A renamed Shopify handle on the same site (www and bare are one site): followed, robots
    // read for the new host too.
    let web = FakeWeb::new()
        .robots("https://quill.test")
        .robots("https://www.quill.test")
        .get("https://quill.test/products/old-name.js", vec![resp(301, &[("Location", "https://www.quill.test/products/kestrel-solid-lamp.js")], "")])
        .get("https://www.quill.test/products/kestrel-solid-lamp.js", vec![ok(SHOPIFY_JS)]);
    let r = read(&web, &clock, &state, "https://quill.test/products/old-name", Some("Gold"), None).unwrap();
    assert_eq!(r.snapshot.price_cents, Some(6499));
    assert!(r.snapshot.url.contains("/products/kestrel-solid-lamp"), "the new handle: {}", r.snapshot.url);
    assert!(web.urls().contains(&"GET https://www.quill.test/robots.txt".to_string()));
    // More than three hops: stopped.
    let hop = |n: u32| resp(302, &[("Location", Box::leak(format!("/h{n}").into_boxed_str()))], "");
    let web = FakeWeb::new()
        .robots("https://loop.test")
        .get("https://loop.test/h0", vec![hop(1)])
        .get("https://loop.test/h1", vec![hop(2)])
        .get("https://loop.test/h2", vec![hop(3)])
        .get("https://loop.test/h3", vec![hop(4)]);
    let e = read(&web, &clock, &state, "https://loop.test/h0", None, None).unwrap_err();
    assert!(matches!(e, Stop::Redirect { ref why, .. } if why.contains("more than 3")), "{e:?}");
    assert!(!web.urls().iter().any(|u| u.ends_with("/h4")));
}

#[test]
fn spacing_is_kept_between_runs_through_host_state() {
    let web = FakeWeb::new().robots("https://quill.test").get(QUILL_JS, vec![ok(SHOPIFY_JS)]);
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    read_hinted(&web, &clock, &state, "https://quill.test/products/kestrel-solid-lamp", None, None, Some("USD")).unwrap();
    clock.sleep_ms(1_000);
    clock.sleeps.borrow_mut().clear();
    // A new run 1 s later: robots.txt is kept, and the product waits the remaining 4 s.
    read_hinted(&web, &clock, &state, "https://quill.test/products/kestrel-solid-lamp", None, None, Some("USD")).unwrap();
    assert_eq!(*clock.sleeps.borrow(), [4_000]);
    assert_eq!(state.record("quill.test").last_request_ms, Some(clock.now_ms()));
}

// Review 1, #2: www.<site> and <site> are one site for pauses and spacing.
#[test]
fn pauses_and_spacing_hold_for_the_whole_site_www_or_not() {
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    // A bot check on www.shop.test pauses shop.test too: nothing is sent there.
    let web = FakeWeb::new()
        .robots("https://www.shop.test")
        .robots("https://shop.test")
        .get("https://www.shop.test/item/1", vec![resp(403, &[("cf-mitigated", "challenge")], CLOUDFLARE)])
        .get("https://shop.test/item/2", vec![ok(LD_SIMPLE)]);
    assert!(matches!(read(&web, &clock, &state, "https://www.shop.test/item/1", None, None), Err(Stop::Challenge { .. })));
    let e = read(&web, &clock, &state, "https://shop.test/item/2", None, None).unwrap_err();
    assert!(matches!(e, Stop::CoolingDown { .. }) && e.is_check_stopped(), "{e:?}");
    assert_eq!(web.urls().len(), 2, "nothing sent to the bare host while www is paused: {:?}", web.urls());
    // A Retry-After from the bare host holds for www too.
    let web = FakeWeb::new()
        .robots("https://plover.test")
        .robots("https://www.plover.test")
        .get("https://plover.test/jar", vec![resp(429, &[("Retry-After", "900")], "")])
        .get("https://www.plover.test/jar", vec![ok(LD_SIMPLE)]);
    assert!(read(&web, &clock, &state, "https://plover.test/jar", None, None).is_err());
    let e = read(&web, &clock, &state, "https://www.plover.test/jar", None, None).unwrap_err();
    assert!(matches!(e, Stop::WaitAsked { .. }), "{e:?}");
    assert!(!web.urls().iter().any(|u| u.contains("www.plover.test")), "{:?}", web.urls());
    // Spacing: www then bare, 5 s apart even though they are two host names.
    let web = FakeWeb::new()
        .get("https://www.wren.test/robots.txt", vec![ok(ROBOTS_DEFAULT)])
        .get("https://wren.test/robots.txt", vec![ok(ROBOTS_DEFAULT)])
        .get("https://www.wren.test/a", vec![ok(LD_SIMPLE)])
        .get("https://wren.test/b", vec![ok(LD_SIMPLE)]);
    let clock = FakeClock::at(T0);
    read(&web, &clock, &state, "https://www.wren.test/a", None, None).unwrap();
    read(&web, &clock, &state, "https://wren.test/b", None, None).unwrap();
    assert_eq!(*clock.sleeps.borrow(), [5_000, 5_000, 5_000], "every request to the site spaced, across both names");
    // robots.txt is still per host name (RFC 9309): both were read.
    assert_eq!(web.urls().iter().filter(|u| u.ends_with("/robots.txt")).count(), 2);
}

/// A web application firewall's plain refusal: no challenge markers, just "no".
const WAF_403: &str = "<html><head><title>403 Forbidden</title></head><body><h1>Request blocked</h1><p>This request was blocked by the site's firewall.</p></body></html>";

// Review 1, #4: 401, 403 and 451 are a stop with a pause, not a status to ask again in 6 h.
#[test]
fn a_plain_refusal_stops_and_pauses_the_site() {
    for (status, body) in [(403, WAF_403), (401, "Sign in required"), (451, "Unavailable For Legal Reasons")] {
        let web = FakeWeb::new().robots("https://shop.test").get("https://shop.test/item/1", vec![resp(status, &[("Server", "nginx")], body)]);
        let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
        let e = read(&web, &clock, &state, "https://shop.test/item/1", None, None).unwrap_err();
        assert!(matches!(e, Stop::Refused { status: s, .. } if s == status) && e.is_check_stopped(), "{status}: {e:?}");
        assert_eq!(e.open_instead(), Some("https://shop.test/item/1"));
        assert!(e.to_string().contains(&status.to_string()), "{e}");
        let paused = state.record("shop.test").blocked_until_ms;
        assert!(paused.is_some_and(|t| t >= T0 + 23 * 3_600_000), "{status}: {paused:?}");
        // Asked again inside the pause (another item on the same site, www or not): nothing sent.
        clock.sleep_ms(6 * 3_600_000);
        for again in ["https://shop.test/item/2", "https://www.shop.test/item/1"] {
            let e = read(&web, &clock, &state, again, None, None).unwrap_err();
            assert!(matches!(e, Stop::CoolingDown { .. }), "{status} {again}: {e:?}");
        }
        assert_eq!(web.urls().len(), 2, "{status}: {:?}", web.urls());
    }
}

// Review 2, #4: a 401/403 from a product API route (Shopify `.js`, the WooCommerce Store API)
// means that route is closed, not that the store said no: the public page is read instead, with
// no pause. Only a refusal of the page itself stops and pauses the site.
#[test]
fn an_api_route_refusal_falls_back_to_the_page_without_a_pause() {
    for status in [401, 403] {
        let web = FakeWeb::new().robots("https://quill.test").get(QUILL_JS, vec![resp(status, &[], WAF_403)]).get(QUILL_PAGE, vec![ok(LD_SIMPLE)]);
        let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
        let r = read(&web, &clock, &state, QUILL_PAGE, None, None).unwrap_or_else(|e| panic!("{status}: {e:?}"));
        assert_eq!((r.snapshot.source, r.snapshot.price_cents), (ReadSource::JsonLd, Some(1850)), "{status}");
        assert!(r.notes[0].contains("Shopify") && r.notes[0].contains(&status.to_string()), "{status}: {:?}", r.notes);
        assert_eq!(state.record("quill.test").blocked_until_ms, None, "{status}: no pause");
        assert_eq!(web.urls(), ["GET https://quill.test/robots.txt", &format!("GET {QUILL_JS}"), &format!("GET {QUILL_PAGE}")]);
        assert_eq!(*clock.sleeps.borrow(), [5_000, 5_000], "{status}: the page read is spaced too");

        // WordPress REST lock plugins answer the Store API with 401/403.
        let page = "https://woo.test/product/heron-tray/";
        let web = FakeWeb::new().robots("https://woo.test").get(WOO_SLUG_SIMPLE, vec![resp(status, &[], r#"{"code":"rest_forbidden"}"#)]).get(page, vec![ok(LD_SIMPLE)]);
        let r = read(&web, &clock, &state, page, None, None).unwrap_or_else(|e| panic!("woo {status}: {e:?}"));
        assert_eq!(r.snapshot.source, ReadSource::JsonLd, "woo {status}");
        assert!(r.notes[0].contains("WooCommerce"), "{:?}", r.notes);
        assert_eq!(state.record("woo.test").blocked_until_ms, None, "woo {status}: no pause");
    }
    // The page refusing too is a stop, and the site is left alone for a day.
    let web = FakeWeb::new().robots("https://quill.test").get(QUILL_JS, vec![resp(403, &[], WAF_403)]).get(QUILL_PAGE, vec![resp(403, &[], WAF_403)]);
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    let e = read(&web, &clock, &state, QUILL_PAGE, None, None).unwrap_err();
    assert!(matches!(e, Stop::Refused { status: 403, ref url } if url == QUILL_PAGE) && e.is_check_stopped(), "{e:?}");
    assert!(state.record("quill.test").blocked_until_ms.is_some());
    // A bot check on the API route is still a stop: never routed around.
    let web = FakeWeb::new().robots("https://quill.test").get(QUILL_JS, vec![resp(403, &[("cf-mitigated", "challenge")], CLOUDFLARE)]).get(QUILL_PAGE, vec![ok(LD_SIMPLE)]);
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    assert!(matches!(read(&web, &clock, &state, QUILL_PAGE, None, None), Err(Stop::Challenge { .. })));
    assert_eq!(web.urls().len(), 2, "the page was not read: {:?}", web.urls());
}

// Review 2 (weak test): RFC 9309 says a 4xx robots.txt, 401 and 403 included, means "no rules".
// It is not a refusal: nothing is paused and the read goes on.
#[test]
fn robots_401_or_403_means_no_rules_and_no_pause() {
    for status in [401, 403] {
        let web = FakeWeb::new().get("https://quill.test/robots.txt", vec![resp(status, &[], WAF_403)]).get(QUILL_JS, vec![ok(SHOPIFY_JS)]);
        let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
        let r = read_hinted(&web, &clock, &state, QUILL_PAGE, Some("Gold"), None, Some("USD")).unwrap_or_else(|e| panic!("{status}: {e:?}"));
        assert_eq!(r.snapshot.price_cents, Some(6499));
        let rec = state.record("quill.test");
        assert_eq!((rec.blocked_until_ms, rec.retry_not_before_ms), (None, None), "{status}: no pause");
        assert_eq!(rec.robots.map(|c| c.text), Some(None), "{status}: kept as 'no robots.txt'");
    }
}

// Review 2, #3: when the site's next free slot is more than a minute away (a 60 s crawl-delay
// while another shop-hub process reads it), nothing is sent and nobody waits: the read stops
// without an alert, for the next run.
#[test]
fn a_site_busy_for_more_than_a_minute_is_left_for_the_next_run() {
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    let robots = RobotsCache { fetched_at_ms: T0, text: Some("User-agent: *\nCrawl-delay: 60\n".into()) };
    // Another process took the slot 50 s from now.
    state.save("slow.test", &HostRecord { last_request_ms: Some(T0 + 50_000), gap_ms: Some(60_000), robots: Some(robots), ..Default::default() }).unwrap();
    let web = FakeWeb::new().get("https://slow.test/item", vec![ok(LD_SIMPLE)]);
    let e = read(&web, &clock, &state, "https://slow.test/item", None, None).unwrap_err();
    assert!(matches!(e, Stop::SiteBusy { ref host, gap_ms: 60_000 } if host == "slow.test"), "{e:?}");
    assert!(!e.is_check_stopped(), "no CheckStopped alert: {e:?}");
    assert_eq!(e.open_instead(), None);
    let msg = e.to_string();
    assert!(msg.contains("another shop-hub") && msg.contains("60 s") && msg.contains("next"), "{msg}");
    assert!(web.urls().is_empty(), "{:?}", web.urls());
    assert!(clock.sleeps.borrow().is_empty(), "no wait: {:?}", clock.sleeps.borrow());
    assert_eq!(state.record("slow.test").last_request_ms, Some(T0 + 50_000), "no slot taken");
    // Once the other process's slot has passed, the read goes ahead, a full gap after it.
    clock.sleep_ms(50_000);
    clock.sleeps.borrow_mut().clear();
    read(&web, &clock, &state, "https://slow.test/item", None, None).unwrap();
    assert_eq!(*clock.sleeps.borrow(), [60_000]);
}

// Review 1, #12: one 429 per site per day is waited out, whichever `Polite` meets it.
#[test]
fn a_429_is_remembered_across_polite_objects_and_runs() {
    let web = FakeWeb::new().robots("https://plover.test").get(
        "https://plover.test/jar",
        vec![resp(429, &[("Retry-After", "10")], ""), ok(LD_SIMPLE), resp(429, &[("Retry-After", "10")], ""), resp(429, &[("Retry-After", "10")], ""), ok(LD_SIMPLE)],
    );
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    // Run 1: the first 429 is waited out.
    read(&web, &clock, &state, "https://plover.test/jar", None, None).unwrap();
    assert_eq!(*clock.sleeps.borrow(), [5_000, 10_000]);
    // Run 2, an hour later, a new `Polite`: a second 429 within the day stops at once.
    clock.sleep_ms(3_600_000);
    clock.sleeps.borrow_mut().clear();
    let e = read(&web, &clock, &state, "https://plover.test/jar", None, None).unwrap_err();
    assert!(matches!(e, Stop::RateLimited { .. }) && e.is_check_stopped(), "{e:?}");
    assert!(!clock.sleeps.borrow().contains(&10_000), "not waited out again: {:?}", clock.sleeps.borrow());
    let sent = web.urls().len();
    // A day after that slow-down ended, a 429 is waited out once more.
    clock.sleep_ms(25 * 3_600_000);
    clock.sleeps.borrow_mut().clear();
    read(&web, &clock, &state, "https://plover.test/jar", None, None).unwrap();
    assert!(clock.sleeps.borrow().contains(&10_000), "{:?}", clock.sleeps.borrow());
    assert_eq!(web.urls().len(), sent + 3, "robots.txt (a day old), the 429 and the read after waiting");
}

// Review 1, #17: a stored request time in the future (a clock moved back, a bad row) never
// makes a read sleep longer than the longest spacing.
#[test]
fn a_last_request_time_in_the_future_never_sleeps_past_a_minute() {
    let web = FakeWeb::new().robots("https://quill.test").get("https://quill.test/item", vec![ok(LD_SIMPLE)]);
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    state.save("quill.test", &HostRecord { last_request_ms: Some(T0 + 10 * 86_400_000), gap_ms: Some(5_000), ..Default::default() }).unwrap();
    read(&web, &clock, &state, "https://quill.test/item", None, None).unwrap();
    let sleeps = clock.sleeps.borrow().clone();
    assert!(sleeps.iter().all(|s| *s <= crate::polite::MAX_CRAWL_DELAY_MS), "{sleeps:?}");
    assert!(clock.now_ms() < T0 + 3 * 60_000, "the read finished within minutes, not days");
}

// ------------------------------------------------------------------------------------------
// Review 1, #3: spacing holds between threads (the window's workers, a `shop check` run)
// ------------------------------------------------------------------------------------------

/// A clock several threads share: a sleep moves everyone's time.
struct SharedClock(std::sync::atomic::AtomicU64);

impl Clock for SharedClock {
    fn now_ms(&self) -> u64 {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
    fn sleep_ms(&self, ms: u64) {
        self.0.fetch_add(ms, std::sync::atomic::Ordering::SeqCst);
    }
}

/// A fake web that notes when (on the shared clock) each request went out.
struct TimedWeb<'a> {
    web: FakeWeb,
    clock: &'a SharedClock,
    sent: &'a std::sync::Mutex<Vec<(String, u64)>>,
}

impl Transport for TimedWeb<'_> {
    fn get(&self, url: &str) -> Result<Response, String> {
        self.sent.lock().unwrap().push((url.to_string(), self.clock.now_ms()));
        Transport::get(&self.web, url)
    }
}

impl Web for TimedWeb<'_> {
    fn post_json(&self, url: &str, body: &str) -> Result<Response, String> {
        self.sent.lock().unwrap().push((url.to_string(), self.clock.now_ms()));
        self.web.post_json(url, body)
    }
}

/// Host manners shared by threads, kept in a map. `save` waits (up to a second) for another
/// thread to reach `save` too, so a read-sleep-write sequence is caught racing.
#[derive(Default)]
struct RacingState {
    map: std::sync::Mutex<std::collections::HashMap<String, HostRecord>>,
    at_save: std::sync::Mutex<u32>,
    cv: std::sync::Condvar,
}

impl HostState for RacingState {
    fn load(&self, host: &str) -> Result<HostRecord, String> {
        Ok(self.map.lock().unwrap().get(host).cloned().unwrap_or_default())
    }
    fn save(&self, host: &str, record: &HostRecord) -> Result<(), String> {
        let mut n = self.at_save.lock().unwrap();
        *n += 1;
        self.cv.notify_all();
        let _ = self.cv.wait_timeout_while(n, std::time::Duration::from_secs(1), |n| *n < 2).unwrap();
        self.map.lock().unwrap().insert(host.to_string(), record.clone());
        Ok(())
    }
    fn reserve(&self, host: &str, gap_ms: u64, now_ms: u64) -> Result<Option<u64>, String> {
        let mut map = self.map.lock().unwrap();
        let rec = map.entry(host.to_string()).or_default();
        let slot = crate::polite::next_slot(rec.last_request_ms, gap_ms, now_ms);
        if slot.is_some() {
            rec.last_request_ms = slot;
        }
        Ok(slot)
    }
}

#[test]
fn two_threads_reading_one_site_stay_five_seconds_apart() {
    let clock = SharedClock(std::sync::atomic::AtomicU64::new(T0));
    let state = RacingState::default();
    let robots = RobotsCache { fetched_at_ms: T0, text: Some(ROBOTS_DEFAULT.into()) };
    state.map.lock().unwrap().insert("quill.test".into(), HostRecord { robots: Some(robots), ..Default::default() });
    let sent = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..2 {
            s.spawn(|| {
                let web = TimedWeb { web: FakeWeb::new().get(QUILL_JS, vec![ok(SHOPIFY_JS)]), clock: &clock, sent: &sent };
                let mut p = Polite::new(&web, &clock, &state);
                assert_eq!(p.get(QUILL_JS).unwrap().response.status, 200);
            });
        }
    });
    let times: Vec<u64> = sent.lock().unwrap().iter().map(|(_, t)| *t).collect();
    assert_eq!(times.len(), 2, "robots.txt was kept, so one request each");
    assert!(times[0].abs_diff(times[1]) >= 5_000, "two requests to one site {} ms apart", times[0].abs_diff(times[1]));
}

#[test]
fn amazon_is_refused_before_any_request() {
    let web = FakeWeb::new();
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    let e = read(&web, &clock, &state, "https://www.amazon.com/dp/B000TEST", None, None).unwrap_err();
    assert!(matches!(e, Stop::Amazon { .. }));
    assert!(e.to_string().contains("never reads Amazon"));
    assert!(read(&web, &clock, &state, "https://shop.test/p", None, Some(StoreKind::Amazon)).is_err());
    assert!(web.urls().is_empty());
}

#[test]
fn a_failing_host_store_stops_before_asking_the_store() {
    struct Broken;
    impl HostState for Broken {
        fn load(&self, _: &str) -> Result<HostRecord, String> {
            Err("database is locked".into())
        }
        fn save(&self, _: &str, _: &HostRecord) -> Result<(), String> {
            Err("database is locked".into())
        }
        fn reserve(&self, _: &str, _: u64, _: u64) -> Result<Option<u64>, String> {
            Err("database is locked".into())
        }
    }
    let web = FakeWeb::new().robots("https://quill.test");
    let clock = FakeClock::at(T0);
    let mut p = Polite::new(&web, &clock, &Broken);
    assert!(matches!(p.read_product("https://quill.test/products/x", None, None), Err(Stop::Storage(_))));
    assert!(web.urls().is_empty());
}

// ------------------------------------------------------------------------------------------
// Shopify UCP
// ------------------------------------------------------------------------------------------

fn catalog_answer(title: &str) -> Response {
    ok(&format!(
        r#"{{"jsonrpc":"2.0","id":1,"result":{{"content":[{{"type":"text","text":"1 product"}}],"structuredContent":{{"products":[
        {{"id":"gid://shopify/p/1","handle":"kestrel","title":"{title}","url":"https://quill.test/products/kestrel-solid-lamp",
          "price_range":{{"min":{{"amount":5999,"currency":"USD"}},"max":{{"amount":6499,"currency":"USD"}}}},
          "variants":[{{"id":"gid://shopify/v/11","title":"Matte Black","price":{{"amount":"5999","currency":"USD"}},"availability":{{"available":true}},"seller":{{"name":"Quill Test Shop"}}}},
                      {{"id":"gid://shopify/v/12","title":"Silver","price":{{"amount":"5999","currency":"USD"}},"availability":{{"available":false}}}}]}}],
        "pagination":{{"cursor":"c1","has_next_page":true,"total_count":7}}}}}}}}"#
    ))
}

#[test]
fn global_catalog_find_sends_the_documented_request_and_keeps_results_ten_minutes_at_most() {
    let web = FakeWeb::new().post("https://catalog.shopify.com/api/ucp/mcp", vec![catalog_answer("Kestrel Lamp")]);
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    let mut p = Polite::new(&web, &clock, &state);
    let mut ucp = Ucp::new(Some("https://me.test/shop-hub-agent.json")).unwrap();
    let hits = ucp.find(&mut p, "  kestrel lamp ", 10).unwrap();
    assert_eq!(hits.len(), 1);
    let h = &hits[0];
    assert_eq!((h.title.as_str(), h.shop.as_deref(), h.price_min_cents, h.price_max_cents, h.available), ("Kestrel Lamp", Some("Quill Test Shop"), Some(5999), Some(6499), Some(true)));
    assert_eq!((h.variants.len(), h.variants[1].available), (2, Some(false)));
    assert_eq!(h.live_until_ms, T0 + 10 * 60 * 1000);
    let seen = web.seen.borrow().clone();
    assert_eq!(seen.len(), 1, "no robots.txt for the catalog API");
    let body: serde_json::Value = serde_json::from_str(seen[0].body.as_deref().unwrap()).unwrap();
    assert_eq!(body["method"], "tools/call");
    assert_eq!(body["params"]["name"], "search_catalog");
    assert_eq!(body["params"]["arguments"]["meta"]["ucp-agent"]["profile"], "https://me.test/shop-hub-agent.json");
    assert_eq!(body["params"]["arguments"]["catalog"]["query"], "kestrel lamp");
    assert_eq!(body["params"]["arguments"]["catalog"]["context"]["address_country"], "US");
    // Within 10 minutes the same search is answered from memory...
    clock.sleep_ms(9 * 60 * 1000);
    ucp.find(&mut p, "kestrel lamp", 10).unwrap();
    assert_eq!(web.seen.borrow().len(), 1);
    // ...and after 10 minutes it is gone.
    clock.sleep_ms(60 * 1000);
    assert_eq!(ucp.cached(clock.now_ms()), 0);
    ucp.find(&mut p, "kestrel lamp", 10).unwrap();
    assert_eq!(web.seen.borrow().len(), 2);
}

#[test]
fn global_catalog_gets_at_most_five_requests_a_second() {
    let web = FakeWeb::new().post("https://catalog.shopify.com/api/ucp/mcp", vec![catalog_answer("X")]);
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    let mut p = Polite::new(&web, &clock, &state);
    let mut ucp = Ucp::new(Some("https://me.test/agent.json")).unwrap();
    let mut times = Vec::new();
    for i in 0..7 {
        ucp.find(&mut p, &format!("query {i}"), 5).unwrap();
        times.push(clock.now_ms());
    }
    for w in times.windows(6) {
        assert!(w[5] - w[0] >= 1_000, "six requests inside one second: {times:?}");
    }
    assert_eq!(*clock.sleeps.borrow(), [200; 6]);
}

#[test]
fn only_read_tools_ever_leave_the_client() {
    let web = FakeWeb::new()
        .robots("https://quill.test")
        .post("https://catalog.shopify.com/api/ucp/mcp", vec![catalog_answer("X")])
        .post("https://quill.test/api/ucp/mcp", vec![catalog_answer("Y")]);
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    let mut p = Polite::new(&web, &clock, &state);
    let mut ucp = Ucp::new(Some("https://me.test/agent.json")).unwrap();
    ucp.find(&mut p, "a", 5).unwrap();
    let store = Endpoint::Store("quill.test".into());
    ucp.search(&mut p, &store, "b", 5).unwrap();
    ucp.lookup(&mut p, &store, &["gid://shopify/p/1"]).unwrap();
    let one = ucp.product(&mut p, &Endpoint::Global, "gid://shopify/p/1").unwrap();
    assert!(one.is_some());
    assert!(web.urls().contains(&"GET https://quill.test/robots.txt".to_string()), "a store's endpoint is robots-checked");
    for s in web.seen.borrow().iter().filter(|s| s.method == "POST") {
        let v: serde_json::Value = serde_json::from_str(s.body.as_deref().unwrap()).unwrap();
        assert_eq!(v["method"], "tools/call");
        let name = v["params"]["name"].as_str().unwrap();
        assert!(READ_TOOLS.contains(&name), "{name} left the client");
        assert!(s.url.ends_with("/api/ucp/mcp"));
    }
}

// Review 1, #17: a clock that moves back never panics the catalog cache, and results kept
// from "the future" are dropped rather than kept past ten minutes of real time.
#[test]
fn a_clock_moving_back_drops_cached_catalog_results() {
    let web = FakeWeb::new().post("https://catalog.shopify.com/api/ucp/mcp", vec![catalog_answer("X")]);
    let state = MemoryHostState::new();
    let mut ucp = Ucp::new(Some("https://me.test/agent.json")).unwrap();
    let later = FakeClock::at(T0 + 3_600_000);
    ucp.find(&mut Polite::new(&web, &later, &state), "kestrel", 5).unwrap();
    let earlier = FakeClock::at(T0);
    let hits = ucp.find(&mut Polite::new(&web, &earlier, &state), "kestrel", 5).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(web.seen.borrow().len(), 2, "asked again, not served from a cache it can't date");
    assert_eq!(hits[0].live_until_ms, earlier.now_ms() + 10 * 60 * 1000);
    assert_eq!(*earlier.sleeps.borrow(), [200], "the request time kept from 'the future' costs one catalog gap, not an hour");
}

#[test]
fn catalog_errors_and_rate_limits_are_reported() {
    let web = FakeWeb::new().post(
        "https://catalog.shopify.com/api/ucp/mcp",
        vec![resp(429, &[("Retry-After", "2")], r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"Rate limit exceeded"}}"#), ok(r#"{"jsonrpc":"2.0","id":2,"error":{"code":-32602,"message":"Invalid params: profile not found"}}"#)],
    );
    let (clock, state) = (FakeClock::at(T0), MemoryHostState::new());
    let mut p = Polite::new(&web, &clock, &state);
    let mut ucp = Ucp::new(Some("https://me.test/agent.json")).unwrap();
    let e = ucp.find(&mut p, "x", 5).unwrap_err();
    assert!(matches!(e, Stop::Api { ref message, .. } if message.contains("profile not found")), "{e:?}");
    assert_eq!(*clock.sleeps.borrow(), [2_000], "the one 429 was waited out");
}

// ------------------------------------------------------------------------------------------
// The real HTTP client, against a server on 127.0.0.1
// ------------------------------------------------------------------------------------------

#[test]
fn the_http_client_identifies_honestly_and_never_follows_redirects_itself() {
    let server = std::sync::Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
    let port = server.server_addr().to_ip().unwrap().port();
    let s2 = server.clone();
    let worker = std::thread::spawn(move || {
        let mut seen = Vec::new();
        for _ in 0..2 {
            let req = s2.recv().unwrap();
            let ua = req.headers().iter().find(|h| h.field.equiv("User-Agent")).map(|h| h.value.to_string()).unwrap_or_default();
            let cookie = req.headers().iter().any(|h| h.field.equiv("Cookie"));
            seen.push((req.url().to_string(), ua, cookie));
            let resp = if req.url() == "/moved" {
                tiny_http::Response::from_string("").with_status_code(301).with_header(tiny_http::Header::from_bytes("Location", "/elsewhere").unwrap())
            } else {
                tiny_http::Response::from_string("{}").with_status_code(200)
            };
            let _ = req.respond(resp);
        }
        seen
    });
    let http = Http::for_local_tests();
    let r = Transport::get(&http, &format!("http://127.0.0.1:{port}/moved")).unwrap();
    assert_eq!((r.status, r.header("location")), (301, Some("/elsewhere")));
    let r = http.post_json(&format!("http://127.0.0.1:{port}/api/ucp/mcp"), "{}").unwrap();
    assert_eq!(r.status, 200);
    let seen = worker.join().unwrap();
    assert_eq!(seen.len(), 2, "the redirect was not followed");
    for (url, ua, cookie) in seen {
        assert_eq!(ua, shop_core::USER_AGENT, "{url}");
        assert!(!cookie);
    }
    assert!(Transport::get(&Http::new(), &format!("http://127.0.0.1:{port}/x")).is_err(), "the real client is https-only");
}

// ------------------------------------------------------------------------------------------
// Live: two real product reads (plus their robots.txt, and the Shopify product page once for its
// currency), run once by hand:
//   cargo test -p shop_sources live_two_reads -- --ignored --nocapture
// Stricter manners than usual: no redirects followed, the first 429 stops, no fallbacks.
// ------------------------------------------------------------------------------------------

#[test]
#[ignore = "makes two real requests; run by hand only"]
fn live_two_reads() {
    let http = Http::new();
    let clock = SystemClock;
    let state = MemoryHostState::new();
    let strict = Manners { max_redirects: 0, wait_out_one_429: false };
    let report = |what: &str, r: &Result<Read, Stop>, p: &Polite| {
        println!("== {what}");
        match r {
            Ok(r) => {
                let s = &r.snapshot;
                println!("title: {}\nvariant: {:?}\nprice: {:?} {}\ncompare_at: {:?}\nin_stock: {:?}\nurl: {}\nsource: {:?}", s.title, s.variant, s.price_cents.map(money::show), s.currency, s.compare_at_cents.map(money::show), s.in_stock, s.url, s.source);
                println!("notes: {:?}\noptions: {:?}", r.notes, r.options);
            }
            Err(e) => println!("stopped: {e}"),
        }
        println!("requests: {}\nlog: {:#?}", p.requests, p.log);
    };
    let mut p = Polite::new(&http, &clock, &state).with_manners(strict.clone());
    let r = p.read_shopify("https://gadgetgeek.test/products/bright-lamp9-v2-solid-body-2-2-lamp", Some("Matte Black"), None);
    report("gadgetgeek.test (Shopify .js)", &r, &p);
    assert!(p.requests <= 3, "robots.txt, the .js and the product page for the currency");
    let mut p = Polite::new(&http, &clock, &state).with_manners(strict);
    // No variant named: a named one would cost a third request (the variation read).
    let r = p.read_woo("https://acme.test/product/lamp9-solid-body-lamp/", None);
    report("acme.test (WooCommerce Store API)", &r, &p);
    assert!(p.requests <= 2);
}
