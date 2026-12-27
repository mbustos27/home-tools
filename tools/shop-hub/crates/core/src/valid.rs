//! Validation rules shared by storage, ingest and (later) the window and CLI.
//!
//! Every function names the field it rejects and the rule it broke, in plain English. Storage
//! runs the model validators on every write, so hand-added and imported data obey the same rules.

use crate::date;
use crate::error::{invalid, Result};
use crate::model::{
    Alert, Carrier, Cents, Deadline, HostState, Ms, Offer, Order, PricePoint, ReadSource, Shipment, TrackingEvent,
    WatchItem, MIN_CHECK_HOURS,
};

/// Longest title (product, item, listing, alert title), in characters.
pub const MAX_TITLE: usize = 300;
/// Longest note or alert body, in characters.
pub const MAX_NOTE: usize = 1000;
/// Longest name (merchant, store, variant), in characters.
pub const MAX_NAME: usize = 200;
/// Longest URL, in characters.
pub const MAX_URL: usize = 2048;
/// Largest money amount accepted: $1,000,000,000.00. Keeps every sum far from overflow.
pub const MAX_CENTS: Cents = 100_000_000_000;
/// Most items one order may list.
pub const MAX_ITEMS_PER_ORDER: usize = 200;
/// Largest quantity per order line.
pub const MAX_QTY: u32 = 10_000;
/// Longest return window accepted, in days (ten years).
pub const MAX_RETURN_DAYS: u32 = 3650;
/// Longest warranty accepted, in months (a hundred years).
pub const MAX_WARRANTY_MONTHS: u32 = 1200;
/// Slowest automatic check: once every 30 days.
pub const MAX_CHECK_HOURS: u32 = 24 * 30;
/// Longest robots.txt kept per host (RFC 9309 parsers must read at least 500 KiB).
pub const MAX_ROBOTS_BYTES: usize = 512 * 1024;

/// Optional text: at most `max` characters and no control characters (no newlines or tabs).
pub fn text(field: &str, s: &str, max: usize) -> Result<()> {
    let n = s.chars().count();
    if n > max {
        return invalid(format!("{field}: {n} characters is over the {max}-character limit"));
    }
    if let Some(c) = s.chars().find(|c| c.is_control()) {
        return invalid(format!("{field}: contains a control character (U+{:04X})", u32::from(c)));
    }
    Ok(())
}

/// Like [`text`], and not empty or only spaces.
pub fn required_text(field: &str, s: &str, max: usize) -> Result<()> {
    if s.trim().is_empty() {
        return invalid(format!("{field}: is empty"));
    }
    text(field, s, max)
}

/// A money amount: 0 or more, at most [`MAX_CENTS`].
pub fn cents(field: &str, c: Cents) -> Result<()> {
    if c < 0 {
        return invalid(format!("{field}: {c} cents is negative"));
    }
    if c > MAX_CENTS {
        return invalid(format!("{field}: {c} cents is over the {MAX_CENTS}-cent limit"));
    }
    Ok(())
}

/// [`cents`] for an optional amount.
pub fn opt_cents(field: &str, c: Option<Cents>) -> Result<()> {
    c.map_or(Ok(()), |c| cents(field, c))
}

/// A three-letter ISO 4217 code. Returns it in upper case (`usd` becomes `USD`).
pub fn currency(field: &str, s: &str) -> Result<String> {
    if s.len() == 3 && s.bytes().all(|b| b.is_ascii_alphabetic()) {
        Ok(s.to_ascii_uppercase())
    } else {
        invalid(format!("{field}: {:?} is not a three-letter currency code", clip(s)))
    }
}

/// A host name such as `example-store.com`: lower case letters, digits, dots and hyphens,
/// at least two labels, no label starting or ending with a hyphen.
pub fn host(field: &str, s: &str) -> Result<()> {
    let bad = |why: &str| invalid(format!("{field}: {:?} is not a host name ({why})", clip(s)));
    if s.is_empty() || s.len() > 253 {
        return bad("length");
    }
    if !s.contains('.') {
        return bad("needs a dot, like example.com");
    }
    for label in s.split('.') {
        if label.is_empty() || label.len() > 63 {
            return bad("empty or long label");
        }
        if !label.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
            return bad("only a-z, 0-9, '-' and '.' are allowed");
        }
        if label.starts_with('-') || label.ends_with('-') {
            return bad("a label starts or ends with '-'");
        }
    }
    Ok(())
}

/// An `https://` URL with a host and no user name or password in it. Returns the host in lower
/// case. Rejects spaces, control characters, backslashes and IP-literal hosts in brackets.
pub fn https_url(field: &str, s: &str) -> Result<String> {
    text(field, s, MAX_URL)?;
    if s.chars().any(|c| c.is_whitespace() || c == '\\') {
        return invalid(format!("{field}: URL contains spaces or backslashes"));
    }
    let rest = match s.get(..8) {
        Some(p) if p.eq_ignore_ascii_case("https://") => &s[8..],
        _ => return invalid(format!("{field}: {:?} is not an https:// URL", clip(s))),
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return invalid(format!("{field}: URL must not contain a user name or password"));
    }
    if authority.starts_with('[') {
        return invalid(format!("{field}: URL host must be a name, not an IP literal"));
    }
    let host_part = match authority.rsplit_once(':') {
        Some((h, port)) => {
            let port_ok = !port.is_empty() && port.len() <= 5 && port.bytes().all(|b| b.is_ascii_digit())
                && port.parse::<u32>().is_ok_and(|p| (1..=65_535).contains(&p));
            if !port_ok {
                return invalid(format!("{field}: URL has a bad port"));
            }
            h
        }
        None => authority,
    };
    let h = host_part.trim_end_matches('.').to_ascii_lowercase();
    host(field, &h).map_err(|_| {
        crate::error::Error::Invalid(format!("{field}: {:?} has no valid host", clip(s)))
    })?;
    Ok(h)
}

/// Query parameters that carry an affiliate or referral id. shop-hub never adds or keeps them.
/// (Amazon `tag`/`ascsubtag`, eBay Partner Network `campid`/`mkcid`/`mkrid`, Commission Junction
/// `cjevent`, Awin `awc`, ShareASale `sscid`, Refersion `rfsn`, UpPromote `sca_ref`, Impact
/// `irclickid`/`irgwc`, Rakuten `ransiteid`/`ranmid`, Partnerize `clickref`, and generic names.)
pub const AFFILIATE_PARAMS: &[&str] = &[
    "tag", "ascsubtag", "affid", "aff_id", "affiliate", "affiliate_id", "irclickid", "irgwc", "ransiteid", "ranmid",
    "clickref", "campid", "mkcid", "mkrid", "cjevent", "awc", "sscid", "rfsn", "sca_ref",
];

/// Hosts of affiliate short links and redirectors. Their links hide an affiliate id behind a
/// redirect, so they are refused: open the link in a browser and use the product page it lands on.
pub const AFFILIATE_SHORTENER_HOSTS: &[&str] = &[
    "amzn.to", "amzn.eu", "amzn.asia", "a.co", "rstyle.me", "shopstyle.it", "howl.me", "ebay.us", "rover.ebay.com",
    "go.skimresources.com", "go.redirectingat.com", "click.linksynergy.com", "anrdoezrs.net", "jdoqocy.com",
    "tkqlhce.com", "dpbolvw.net", "kqzyfj.com", "awin1.com", "shareasale.com", "sjv.io", "pxf.io", "prf.hn",
];

/// The affiliate short-link host a URL points at, if any (the host itself or a subdomain of it).
pub fn affiliate_shortener(url: &str) -> Option<&'static str> {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = host_port.split(':').next().unwrap_or("").trim_end_matches('.').to_ascii_lowercase();
    AFFILIATE_SHORTENER_HOSTS
        .iter()
        .copied()
        .find(|s| host == *s || host.strip_suffix(*s).is_some_and(|p| p.ends_with('.')))
}

/// The first affiliate parameter in a URL's query, if any (names compared ignoring case).
pub fn affiliate_param(url: &str) -> Option<String> {
    let query = url.split_once('?')?.1;
    let query = query.split('#').next().unwrap_or("");
    query
        .split('&')
        .map(|pair| pair.split('=').next().unwrap_or("").to_ascii_lowercase())
        .find(|name| AFFILIATE_PARAMS.contains(&name.as_str()))
}

/// Refuses a URL that carries an affiliate tag or is an affiliate short link.
pub fn no_affiliate(field: &str, url: &str) -> Result<()> {
    if let Some(h) = affiliate_shortener(url) {
        return invalid(format!(
            "{field}: {h} links are affiliate short links; open it in your browser and use the product page it lands on"
        ));
    }
    match affiliate_param(url) {
        Some(p) => invalid(format!("{field}: the URL carries an affiliate tag ({p}=); use the plain product URL")),
        None => Ok(()),
    }
}

/// How far ahead of this computer's clock a time from a file may be (clocks differ a little).
pub const MAX_CLOCK_AHEAD_MS: Ms = 5 * 60_000;

/// Refuses a time more than [`MAX_CLOCK_AHEAD_MS`] after `now`: a reading "seen" in the future
/// would outrank every real later reading.
pub fn not_ahead(field: &str, at: Ms, now: Ms) -> Result<()> {
    if at > now.saturating_add(MAX_CLOCK_AHEAD_MS) {
        let mins = (i128::from(at) - i128::from(now)) / 60_000;
        return invalid(format!("{field}: {at} is {mins} minutes ahead of this computer's clock"));
    }
    Ok(())
}

/// True when two hosts are the same site, ignoring a leading `www.` on either.
pub fn same_site(a: &str, b: &str) -> bool {
    let strip = |h: &str| -> String {
        let h = h.to_ascii_lowercase();
        h.strip_prefix("www.").map(str::to_string).unwrap_or(h)
    };
    strip(a) == strip(b)
}

/// A slug: 1..=`max` characters of `a-z`, `0-9`, `.`, `_`, `-`, starting and ending with a
/// letter or digit.
pub fn slug(field: &str, s: &str, max: usize) -> Result<()> {
    let ok = !s.is_empty()
        && s.len() <= max
        && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-'))
        && s.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric())
        && s.bytes().last().is_some_and(|b| b.is_ascii_alphanumeric());
    if ok {
        Ok(())
    } else {
        invalid(format!(
            "{field}: {:?} must be 1-{max} characters of a-z, 0-9, '.', '_' or '-', starting and ending with a letter or digit",
            clip(s)
        ))
    }
}

/// An order key: `order:<host-or-merchant-slug>:<order-no>` or
/// `order:<host-or-merchant-slug>:<YYYY-MM-DD>:<total-cents>` when the receipt has no number.
/// The order number is 1-64 characters of letters, digits, `-`, `_`, `.` and `#`.
pub fn order_key(field: &str, key: &str) -> Result<()> {
    let bad = |why: &str| {
        invalid(format!(
            "{field}: {:?} is not an order key ({why}); use order:<store-host>:<order-no> or order:<store-host>:<YYYY-MM-DD>:<total-cents>",
            clip(key)
        ))
    };
    if key.len() > 200 {
        return bad("too long");
    }
    let mut parts = key.splitn(3, ':');
    let (Some("order"), Some(merchant), Some(rest)) = (parts.next(), parts.next(), parts.next()) else {
        return bad("it must start with order: and have three parts");
    };
    if slug("order key store", merchant, 100).is_err() {
        return bad("the store part must be a lower-case host or slug");
    }
    if let Some((day, total)) = rest.split_once(':') {
        if !date::is_valid(day) {
            return bad("the date part is not a real YYYY-MM-DD date");
        }
        if total.is_empty() || total.len() > 12 || !total.bytes().all(|b| b.is_ascii_digit()) {
            return bad("the total part must be whole cents");
        }
        return Ok(());
    }
    let order_no_ok = !rest.is_empty()
        && rest.len() <= 64
        && rest.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'#'));
    if order_no_ok {
        Ok(())
    } else {
        bad("the order number may use letters, digits, '-', '_', '.' and '#', up to 64 characters")
    }
}

/// Tidies a tracking number (drops spaces, upper case) and checks it is 6-40 letters, digits and
/// inner hyphens. Hyphens are kept: some formats need them (LaserShip's `1LS…-1`). Removing
/// them for detection is `shop_track::normalize`'s job, not storage's.
pub fn tracking_no(field: &str, s: &str) -> Result<String> {
    let n: String = s.chars().filter(|c| *c != ' ').map(|c| c.to_ascii_uppercase()).collect();
    let ok = (6..=40).contains(&n.len())
        && n.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'-')
        && !n.starts_with('-')
        && !n.ends_with('-');
    if ok {
        Ok(n)
    } else {
        invalid(format!("{field}: {:?} is not a tracking number (6-40 letters, digits and inner hyphens)", clip(s)))
    }
}

/// A watch item about to be stored.
pub fn watch_item(item: &WatchItem) -> Result<()> {
    text("title", &item.title, MAX_TITLE)?;
    let url_host = https_url("url", &item.url)?;
    no_affiliate("url", &item.url)?;
    host("store_host", &item.store_host)?;
    if !same_site(&url_host, &item.store_host) {
        return invalid(format!("store_host: {} does not match the URL's host {url_host}", item.store_host));
    }
    if let Some(v) = &item.variant {
        required_text("variant", v, MAX_NAME)?;
    }
    opt_cents("target_cents", item.target_cents)?;
    if !(MIN_CHECK_HOURS..=MAX_CHECK_HOURS).contains(&item.check_every_hours) {
        return invalid(format!(
            "check_every_hours: {} is outside {MIN_CHECK_HOURS}..={MAX_CHECK_HOURS} (one product read at most every {MIN_CHECK_HOURS} hours)",
            item.check_every_hours
        ));
    }
    text("notes", &item.notes, MAX_NOTE)
}

/// A price point about to be stored. Shopify Global Catalog results are shown live and never
/// stored (Shopify's catalog terms), so a point from the catalog is refused.
pub fn price_point(p: &PricePoint) -> Result<()> {
    if p.source == ReadSource::ShopifyCatalog {
        return invalid(
            "source: Shopify Global Catalog results are shown live and never stored; read the product page itself to watch it",
        );
    }
    if p.at < 0 {
        return invalid("at: negative");
    }
    opt_cents("price_cents", p.price_cents)?;
    opt_cents("compare_at_cents", p.compare_at_cents)?;
    currency("currency", &p.currency)?;
    Ok(())
}

/// An offer about to be stored.
pub fn offer(o: &Offer) -> Result<()> {
    slug("group", &o.group, 100)?;
    required_text("store_name", &o.store_name, MAX_NAME)?;
    host("store_host", &o.store_host)?;
    let url_host = https_url("url", &o.url)?;
    no_affiliate("url", &o.url)?;
    if !same_site(&url_host, &o.store_host) {
        return invalid(format!("store_host: {} does not match the URL's host {url_host}", o.store_host));
    }
    text("listing", &o.listing, MAX_TITLE)?;
    cents("price_cents", o.price_cents)?;
    currency("currency", &o.currency)?;
    opt_cents("shipping_cents", o.shipping_cents)?;
    opt_cents("free_shipping_over_cents", o.free_shipping_over_cents)?;
    if let Some(code) = &o.code {
        let ok = !code.is_empty()
            && code.len() <= 40
            && code.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
        if !ok {
            return invalid(format!("code: {:?} must be 1-40 letters, digits, '-' or '_'", clip(code)));
        }
    }
    if let Some(p) = o.code_pct_off {
        if o.code.is_none() {
            return invalid("code_pct_off: a percentage needs the code it belongs to");
        }
        if p == 0 || p > 100 {
            return invalid(format!("code_pct_off: {p} is outside 1..=100"));
        }
    }
    opt_cents("member_price_cents", o.member_price_cents)?;
    if o.return_days.is_some_and(|d| d > MAX_RETURN_DAYS) {
        return invalid(format!("return_days: over {MAX_RETURN_DAYS}"));
    }
    text("return_note", &o.return_note, MAX_NOTE)?;
    if o.seen_at < 0 {
        return invalid("seen_at: negative");
    }
    text("notes", &o.notes, MAX_NOTE)
}

/// An order about to be stored.
pub fn order(o: &Order) -> Result<()> {
    order_key("key", &o.key)?;
    required_text("merchant", &o.merchant, MAX_NAME)?;
    if let Some(h) = &o.merchant_host {
        host("merchant_host", h)?;
    }
    if let Some(n) = &o.order_no {
        required_text("order_no", n, 64)?;
    }
    if let Some(d) = &o.ordered_on {
        date::validate("ordered_on", d)?;
    }
    opt_cents("total_cents", o.total_cents)?;
    currency("currency", &o.currency)?;
    if o.items.len() > MAX_ITEMS_PER_ORDER {
        return invalid(format!("items: {} items is over the {MAX_ITEMS_PER_ORDER}-item limit", o.items.len()));
    }
    for (i, item) in o.items.iter().enumerate() {
        let n = i + 1;
        required_text(&format!("items[{n}].title"), &item.title, MAX_TITLE)?;
        if item.qty == 0 || item.qty > MAX_QTY {
            return invalid(format!("items[{n}].qty: {} is outside 1..={MAX_QTY}", item.qty));
        }
        opt_cents(&format!("items[{n}].price_cents"), item.price_cents)?;
    }
    if o.return_days.is_some_and(|d| d > MAX_RETURN_DAYS) {
        return invalid(format!("return_days: over {MAX_RETURN_DAYS}"));
    }
    text("return_note", &o.return_note, MAX_NOTE)?;
    if o.warranty_months.is_some_and(|m| m > MAX_WARRANTY_MONTHS) {
        return invalid(format!("warranty_months: over {MAX_WARRANTY_MONTHS}"));
    }
    slug("source", &o.source, 40)?;
    if let Some(r) = &o.email_ref {
        required_text("email_ref", r, MAX_TITLE)?;
    }
    Ok(())
}

/// A shipment about to be stored. The tracking number must already be normalised.
pub fn shipment(s: &Shipment) -> Result<()> {
    let n = tracking_no("tracking_no", &s.tracking_no)?;
    if n != s.tracking_no {
        return invalid(format!("tracking_no: store it normalised as {n}"));
    }
    if let Carrier::Other(name) = &s.carrier {
        required_text("carrier", name, 60)?;
    }
    if let Some(k) = &s.order_key {
        order_key("order_key", k)?;
    }
    if let Some(d) = &s.eta {
        date::validate("eta", d)?;
    }
    if let Some(d) = &s.delivered_on {
        date::validate("delivered_on", d)?;
    }
    if let Some(e) = &s.last_event {
        text("last_event", e, MAX_TITLE)?;
    }
    if !s.link.is_empty() {
        https_url("link", &s.link)?;
    }
    Ok(())
}

/// A tracking event about to be stored.
pub fn tracking_event(e: &TrackingEvent) -> Result<()> {
    if e.at < 0 {
        return invalid("at: negative");
    }
    if let Some(l) = &e.location {
        text("location", l, MAX_NAME)?;
    }
    required_text("description", &e.description, MAX_NOTE)
}

/// A host key for per-host manners: a [`host`] name, optionally with `:port`.
pub fn host_key(field: &str, s: &str) -> Result<()> {
    match s.rsplit_once(':') {
        Some((h, port)) => {
            let port_ok = !port.is_empty()
                && port.len() <= 5
                && port.bytes().all(|b| b.is_ascii_digit())
                && port.parse::<u32>().is_ok_and(|p| (1..=65_535).contains(&p));
            if !port_ok {
                return invalid(format!("{field}: {:?} has a bad port", clip(s)));
            }
            host(field, h)
        }
        None => host(field, s),
    }
}

/// Per-host manners about to be stored.
pub fn host_state(h: &HostState) -> Result<()> {
    host_key("host", &h.host)?;
    for (field, v) in [
        ("last_request_ms", h.last_request_ms),
        ("gap_ms", h.gap_ms),
        ("retry_not_before_ms", h.retry_not_before_ms),
        ("blocked_until_ms", h.blocked_until_ms),
        ("robots_fetched_ms", h.robots_fetched_ms),
    ] {
        if v.is_some_and(|t| t < 0) {
            return invalid(format!("{field}: negative"));
        }
    }
    if let Some(why) = &h.blocked_why {
        text("blocked_why", why, MAX_NOTE)?;
    }
    if let Some(t) = &h.robots_text {
        if t.len() > MAX_ROBOTS_BYTES {
            return invalid(format!(
                "robots_text: {} bytes is over the {MAX_ROBOTS_BYTES}-byte limit; keep the first 500 KiB",
                t.len()
            ));
        }
        if t.contains('\0') {
            return invalid("robots_text: contains a NUL byte");
        }
        if h.robots_fetched_ms.is_none() {
            return invalid("robots_fetched_ms: needed with robots_text");
        }
    }
    Ok(())
}

/// A deadline about to be stored.
pub fn deadline(d: &Deadline) -> Result<()> {
    if let Some(k) = &d.order_key {
        order_key("order_key", k)?;
    }
    date::validate("due_on", &d.due_on)?;
    required_text("what", &d.what, MAX_TITLE)
}

/// An alert about to be stored.
pub fn alert(a: &Alert) -> Result<()> {
    if a.at < 0 {
        return invalid("at: negative");
    }
    required_text("key", &a.key, MAX_TITLE)?;
    required_text("title", &a.title, MAX_TITLE)?;
    text("body", &a.body, MAX_NOTE)?;
    if let Some(u) = &a.url {
        https_url("url", u)?;
    }
    Ok(())
}

/// First 60 characters, for error messages.
fn clip(s: &str) -> String {
    let mut out: String = s.chars().take(60).collect();
    if s.chars().count() > 60 {
        out.push('…');
    }
    out
}

/// Cuts `s` to at most `max` characters, adding `…` when it cut.
pub fn shorten(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_limits_and_control_characters() {
        assert!(text("t", "", 5).is_ok());
        assert!(text("t", "héllo", 5).is_ok());
        assert!(text("t", "toolong", 5).is_err());
        assert!(text("t", "a\nb", 50).is_err());
        assert!(text("t", "a\tb", 50).is_err());
        assert!(text("t", "a\u{7f}b", 50).is_err());
        assert!(text("t", "a\u{85}b", 50).is_err());
        assert!(required_text("t", "   ", 5).is_err());
        let e = text("notes", "x\u{0}", 10).unwrap_err();
        assert!(e.message().contains("notes") && e.message().contains("U+0000"), "{e}");
    }

    #[test]
    fn money_and_currency() {
        assert!(cents("p", 0).is_ok());
        assert!(cents("p", -1).is_err());
        assert!(cents("p", MAX_CENTS + 1).is_err());
        assert!(opt_cents("p", None).is_ok());
        assert_eq!(currency("c", "usd").unwrap(), "USD");
        for bad in ["US", "USDD", "U$D", "", "ÜSD"] {
            assert!(currency("c", bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn hosts_and_urls() {
        assert!(host("h", "example-store.com").is_ok());
        assert!(host("h", "shop.example.co.uk").is_ok());
        for bad in ["", "localhost", "Example.com", "-x.com", "x-.com", "a..b", "a b.com", "x.com/", "é.com"] {
            assert!(host("h", bad).is_err(), "{bad}");
        }
        assert_eq!(https_url("u", "https://www.Example-Store.com/products/x?v=1").unwrap(), "www.example-store.com");
        assert_eq!(https_url("u", "HTTPS://example.com").unwrap(), "example.com");
        assert_eq!(https_url("u", "https://example.com:8443/p").unwrap(), "example.com");
        for bad in [
            "http://example.com/p",
            "https://",
            "https:///p",
            "https://user:pw@example.com/",
            "https://example.com /p",
            "https://example.com\\@evil.com",
            "https://[::1]/",
            "https://example.com:0/",
            "https://example.com:99999/",
            "https://example.com:/",
            "ftp://example.com",
            "example.com",
            "javascript:alert(1)",
            "https://exa mple.com",
        ] {
            assert!(https_url("u", bad).is_err(), "{bad}");
        }
        assert_eq!(affiliate_param("https://example.com/dp/X?tag=someone-20&th=1").as_deref(), Some("tag"));
        assert_eq!(affiliate_param("https://example.com/p?th=1&AffID=9#tag=x").as_deref(), Some("affid"));
        assert_eq!(affiliate_param("https://example.com/p?variant=123#tag=x"), None);
        assert_eq!(affiliate_param("https://example.com/p"), None);
        assert!(no_affiliate("url", "https://example.com/p?irclickid=abc").is_err());
        assert!(same_site("www.example.com", "example.com"));
        assert!(same_site("Example.com", "www.example.com"));
        assert!(!same_site("shop.example.com", "example.com"));
        assert!(!same_site("example.com.evil.net", "example.com"));
    }

    #[test]
    fn order_keys() {
        for ok in [
            "order:example-store.com:1001",
            "order:example-store.com:#1001",
            "order:sample-outfitters:2026-11-02:4999",
            "order:books.example.net:AB-77_x.9",
        ] {
            assert!(order_key("k", ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "order:",
            "order:example.com",
            "order:example.com:",
            "Order:example.com:1",
            "order:Example.com:1",
            "order:example.com:1 2",
            "order:example.com:2026-02-30:100",
            "order:example.com:2026-02-03:1.5",
            "order:example.com:2026-02-03:",
            "invoice:example.com:1",
            "order:-x:1",
        ] {
            assert!(order_key("k", bad).is_err(), "{bad}");
        }
        let long = format!("order:example.com:{}", "9".repeat(65));
        assert!(order_key("k", &long).is_err());
    }

    #[test]
    fn tracking_numbers_keep_their_dashes() {
        // LaserShip's "-1" suffix is part of the number: dropping it loses the format match.
        assert_eq!(tracking_no("t", "1LS7119013618127-1").unwrap(), "1LS7119013618127-1");
        assert_eq!(tracking_no("t", " 1ls7119013618127-1 ").unwrap(), "1LS7119013618127-1");
        assert_eq!(tracking_no("t", "1Z 999 AA1 0123456784").unwrap(), "1Z999AA10123456784", "spaces still go");
        for bad in ["-1LS7119013618127", "1LS7119013618127-", "------"] {
            assert!(tracking_no("t", bad).is_err(), "{bad}");
        }
        let mut s = crate::model::Shipment {
            id: 0,
            tracking_no: "1LS7119013618127-1".into(),
            carrier: Carrier::Other("LaserShip".into()),
            order_key: None,
            status: crate::model::ShipStatus::InTransit,
            eta: None,
            delivered_on: None,
            last_event: None,
            last_checked_at: None,
            link: String::new(),
        };
        assert!(shipment(&s).is_ok());
        s.tracking_no = "1ls7119013618127-1".into();
        assert!(shipment(&s).is_err(), "stored normalised (upper case)");
    }

    #[test]
    fn catalog_results_are_never_stored_as_price_points() {
        use crate::model::ReadSource;
        let mut p = PricePoint {
            item_id: 1,
            at: 1,
            price_cents: Some(100),
            compare_at_cents: None,
            currency: "USD".into(),
            in_stock: Some(true),
            source: ReadSource::ShopifyCatalog,
        };
        let e = price_point(&p).unwrap_err();
        assert!(e.message().contains("source") && e.message().contains("never stored"), "{e}");
        p.source = ReadSource::ShopifyProductJs;
        assert!(price_point(&p).is_ok());
    }

    #[test]
    fn affiliate_parameters_and_short_links_are_refused() {
        for p in ["campid", "mkcid", "mkrid", "cjevent", "awc", "sscid", "rfsn", "sca_ref", "irgwc"] {
            let url = format!("https://shop.example.com/p/1?color=black&{p}=abc123");
            assert_eq!(affiliate_param(&url).as_deref(), Some(p), "{url}");
            assert!(no_affiliate("url", &url).is_err(), "{url}");
        }
        assert_eq!(affiliate_param("https://www.ebay.example/itm/1?CAMPID=5338&toolid=10001").as_deref(), Some("campid"));
        for short in ["https://amzn.to/x", "https://AMZN.TO/3abcDEF", "https://a.co/d/abc", "https://amzn.eu/d/x", "https://rstyle.me/n/abc"] {
            let e = no_affiliate("url", short).unwrap_err();
            assert!(e.message().contains("short link"), "{short}: {e}");
        }
        assert!(no_affiliate("url", "https://www.amazon.example/dp/B000").is_ok());
        assert!(no_affiliate("url", "https://notamzn.to.example.com/p").is_ok(), "only the shortener host itself");
        assert!(no_affiliate("url", "https://shop.example.com/products/a?variant=1").is_ok());
    }

    #[test]
    fn tracking_numbers_and_slugs() {
        assert_eq!(tracking_no("t", "1z 999-aa1 0123456784").unwrap(), "1Z999-AA10123456784");
        assert!(tracking_no("t", "12345").is_err());
        assert!(tracking_no("t", "1Z99/9").is_err());
        assert!(tracking_no("t", &"9".repeat(41)).is_err());
        assert!(slug("g", "lamp9-solid-black", 100).is_ok());
        assert!(slug("g", "Lamp9", 100).is_err());
        assert!(slug("g", "-x", 100).is_err());
        assert!(slug("g", "x-", 100).is_err());
        assert!(slug("g", "", 100).is_err());
        assert_eq!(shorten("abcdef", 4), "abc…");
        assert_eq!(shorten("abc", 4), "abc");
    }

    #[test]
    fn host_keys_and_host_state() {
        assert!(host_key("h", "example-store.com").is_ok());
        assert!(host_key("h", "example-store.com:8443").is_ok());
        for bad in ["example-store.com:", "example-store.com:0", "example-store.com:70000", "Example.com", ":443", "a:b:443"] {
            assert!(host_key("h", bad).is_err(), "{bad}");
        }
        let mut h = HostState { host: "example-store.com".into(), ..Default::default() };
        assert!(host_state(&h).is_ok());
        h.robots_text = Some("User-agent: *\nDisallow: /cart\n".into());
        assert!(host_state(&h).is_err(), "robots text needs the time it was read");
        h.robots_fetched_ms = Some(1);
        assert!(host_state(&h).is_ok(), "robots.txt keeps its newlines");
        h.robots_text = Some("x".repeat(MAX_ROBOTS_BYTES + 1));
        assert!(host_state(&h).is_err());
        h.robots_text = None;
        h.gap_ms = Some(-1);
        assert!(host_state(&h).is_err());
        h.gap_ms = Some(5000);
        h.blocked_why = Some("bot\ncheck".into());
        assert!(host_state(&h).is_err());
    }

    #[test]
    fn tracking_events() {
        use crate::model::ShipStatus;
        let mut e = TrackingEvent { at: 1, status: ShipStatus::InTransit, location: Some("Memphis, TN".into()), description: "Departed facility".into() };
        assert!(tracking_event(&e).is_ok());
        e.description = " ".into();
        assert!(tracking_event(&e).is_err());
        e.description = "ok".into();
        e.at = -1;
        assert!(tracking_event(&e).is_err());
    }
}
