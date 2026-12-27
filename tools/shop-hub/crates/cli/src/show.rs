//! Plain, factual text for the terminal: money from cents, local dates and times, statuses.

use shop_core::date;
use shop_core::model::{Authorized, Cents, Ms, ShipStatus, StoreKind, CURRENCY_NOT_STATED};
use shop_core::money::format_cents;

/// `$43.26`, or `unknown` when there is no amount.
pub fn money(c: Option<Cents>, currency: &str) -> String {
    match c {
        Some(c) => format_cents(c, currency),
        None => "unknown".into(),
    }
}

/// A price range from a live catalog (`59.99 to 64.99 CAD`), in the currency the catalog named;
/// when it named none, `(currency not stated)`: never a guess.
pub fn price_range(lo: Option<Cents>, hi: Option<Cents>, currency: Option<&str>) -> String {
    let cur = currency.map(str::trim).filter(|c| !c.is_empty()).unwrap_or(CURRENCY_NOT_STATED);
    match (lo, hi) {
        (Some(lo), Some(hi)) if lo != hi && cur.eq_ignore_ascii_case(CURRENCY_NOT_STATED) => {
            format!("{} to {} (currency not stated)", amount(lo), amount(hi))
        }
        (Some(lo), Some(hi)) if lo != hi => format!("{} to {}", format_cents(lo, cur), format_cents(hi, cur)),
        (Some(c), _) | (None, Some(c)) => format_cents(c, cur),
        (None, None) => "price not given".into(),
    }
}

/// A watch item's target in the item's own currency (its latest price point's), or, before
/// the first read, as a plain amount in the store's currency: never a guessed `$`.
pub fn target(cents: Cents, currency: Option<&str>) -> String {
    match currency {
        Some(c) => format_cents(cents, c),
        None => format!("{} in the store's currency", amount(cents)),
    }
}

/// `1,234.56`: an amount with no currency sign.
fn amount(cents: Cents) -> String {
    format_cents(cents, "USD").replacen('$', "", 1)
}

/// The local date and time of an instant, `2026-11-17 14:05`.
pub fn local_time(ms: Ms) -> String {
    let offset = date::local_offset_seconds_at(ms);
    let local = ms + i64::from(offset) * 1000;
    let day = date::date_at_offset(ms, offset).map(|d| d.to_string()).unwrap_or_else(|_| "unknown day".into());
    let in_day = local.rem_euclid(date::MS_PER_DAY);
    format!("{day} {:02}:{:02}", in_day / date::MS_PER_HOUR, (in_day % date::MS_PER_HOUR) / date::MS_PER_MINUTE)
}

/// Today's date in the user's calendar at `now`.
pub fn local_day(now: Ms) -> String {
    date::local_date_of(now).or_else(|_| date::utc_date_of(now)).map(|d| d.to_string()).unwrap_or_else(|_| date::today_local())
}

pub fn status(s: ShipStatus) -> &'static str {
    match s {
        ShipStatus::Unknown => "status unknown",
        ShipStatus::LabelCreated => "label created",
        ShipStatus::InTransit => "in transit",
        ShipStatus::OutForDelivery => "out for delivery",
        ShipStatus::Delivered => "delivered",
        ShipStatus::Exception => "problem",
        ShipStatus::ReturnToSender => "returning to sender",
    }
}

pub fn kind(k: StoreKind) -> &'static str {
    match k {
        StoreKind::Shopify => "Shopify",
        StoreKind::WooCommerce => "WooCommerce",
        StoreKind::Ebay => "eBay",
        StoreKind::Amazon => "Amazon",
        StoreKind::Other => "page data",
    }
}

pub fn authorized(a: Authorized) -> &'static str {
    match a {
        Authorized::Maker => "maker's store",
        Authorized::Listed => "listed dealer",
        Authorized::Unknown => "authorized: unknown",
        Authorized::Doubtful => "doubtful seller",
    }
}

pub fn stock(s: Option<bool>) -> &'static str {
    match s {
        Some(true) => "in stock",
        Some(false) => "out of stock",
        None => "stock not stated",
    }
}

/// `1 deadline`, `2 deadlines`.
pub fn count(n: usize, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}

/// Days left in words: `today`, `tomorrow`, `in 5 days`, `2 days ago`.
pub fn days_left(n: i64) -> String {
    match n {
        0 => "today".into(),
        1 => "tomorrow".into(),
        -1 => "yesterday".into(),
        n if n < 0 => format!("{} days ago", -n),
        n => format!("in {n} days"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words() {
        assert_eq!(money(Some(4326), "USD"), "$43.26");
        assert_eq!(money(None, "USD"), "unknown");
        assert_eq!(days_left(0), "today");
        assert_eq!(days_left(-3), "3 days ago");
        assert_eq!(days_left(12), "in 12 days");
        let t = local_time(1_794_916_800_000);
        assert_eq!(t.len(), "2026-11-17 12:00".len(), "{t}");
    }
}

#[cfg(test)]
mod currency_tests {
    use super::*;

    // Review 2, #8: no currency is ever guessed in what is shown.
    #[test]
    fn catalog_prices_and_targets_never_guess_a_currency() {
        assert_eq!(price_range(Some(5999), Some(6499), None), "59.99 to 64.99 (currency not stated)");
        assert_eq!(price_range(Some(5999), Some(5999), Some("")), "59.99 (currency not stated)");
        assert_eq!(price_range(None, Some(123_456), Some("cad")), "1,234.56 CAD");
        assert_eq!(price_range(Some(5999), Some(6499), Some("USD")), "$59.99 to $64.99");
        assert_eq!(price_range(None, None, Some("USD")), "price not given");
        assert_eq!(target(5000, Some("EUR")), "50.00 EUR");
        assert_eq!(target(5000, Some("XXX")), "50.00 (currency not stated)");
        assert_eq!(target(129_900, None), "1,299.00 in the store's currency");
    }
}
