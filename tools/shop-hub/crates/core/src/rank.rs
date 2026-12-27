//! "Best real price across stores": offers ranked by what they would really cost, with the
//! reasons for each rank in plain words.
//!
//! The total is the price after a code *shown on the page* (never a guessed or tested code),
//! plus shipping when known (free over the store's threshold when the price reaches it).
//! Member prices need an account the user would make themselves, so they are mentioned but never
//! counted. Unknown shipping stays unknown: such an offer is marked `plus_shipping`, and it is
//! never treated as free.
//!
//! Order, best first:
//! 1. offers in the group's main currency (others cannot be compared and go last);
//! 2. not doubtful sellers (signs of fakes or grey market go last, whatever the price);
//! 3. not out of stock;
//! 4. a known delivered total before unknown shipping: $41.00 plus shipping shown only at
//!    checkout may well cost more than $43.26 delivered, so those offers form their own band;
//! 5. lowest total (within each band);
//! 6. the maker's store, then listed dealers, then the rest;
//! 7. the longer return window;
//! 8. store name, then id (so the order is stable).

use std::cmp::Reverse;
use std::collections::BTreeMap;

use crate::db::Db;
use crate::error::Result;
use crate::model::{Authorized, Cents, Offer, RankedOffer};
use crate::money::{after_pct_off, format_cents};

/// An offer whose total is under this percentage of the other stores' middle total gets a
/// warning reason (it may be a different product, a fake, or a grey-market seller).
pub const FAR_BELOW_PCT: i64 = 70;

/// The price after the code shown on the page (the list price when no percentage is stated).
pub fn price_after_code(o: &Offer) -> Cents {
    match (&o.code, o.code_pct_off) {
        (Some(_), Some(pct)) => after_pct_off(o.price_cents, pct),
        _ => o.price_cents,
    }
}

/// Shipping for an order of `subtotal` at this store: free from the stated threshold, else what
/// the offer says. `None` = unknown.
pub fn shipping_for(o: &Offer, subtotal: Cents) -> Option<Cents> {
    match o.free_shipping_over_cents {
        Some(min) if subtotal >= min => Some(0),
        _ => o.shipping_cents,
    }
}

/// The offer's best known total and whether shipping is still to be added.
pub fn total_for(o: &Offer) -> (Cents, bool) {
    let subtotal = price_after_code(o);
    match shipping_for(o, subtotal) {
        Some(s) => (subtotal.saturating_add(s), false),
        None => (subtotal, true),
    }
}

/// The currency most offers use (ties: USD, then alphabetical). `None` for no offers.
pub fn main_currency(offers: &[Offer]) -> Option<String> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for o in offers {
        *counts.entry(o.currency.to_ascii_uppercase()).or_default() += 1;
    }
    let best = counts.values().copied().max()?;
    if counts.get("USD") == Some(&best) {
        return Some("USD".to_string());
    }
    counts.into_iter().find(|(_, n)| *n == best).map(|(c, _)| c)
}

fn authorized_rank(a: Authorized) -> u8 {
    match a {
        Authorized::Maker => 0,
        Authorized::Listed => 1,
        Authorized::Unknown => 2,
        Authorized::Doubtful => 3,
    }
}

fn median(mut v: Vec<Cents>) -> Option<Cents> {
    if v.is_empty() {
        return None;
    }
    v.sort_unstable();
    let mid = v.len() / 2;
    Some(if v.len() % 2 == 1 { v[mid] } else { v[mid - 1] / 2 + v[mid] / 2 + (v[mid - 1] % 2 + v[mid] % 2) / 2 })
}

fn reasons_for(o: &Offer, total: Cents, plus_shipping: bool, main: &str, others_median: Option<Cents>) -> Vec<String> {
    let cur = o.currency.as_str();
    let money = |c: Cents| format_cents(c, cur);
    let subtotal = price_after_code(o);
    let mut r = Vec::new();

    if plus_shipping {
        r.push(format!("Total {} plus shipping, which the store does not state.", money(total)));
        r.push("Shipping is not shown until checkout, so this ranks after the offers whose delivered total is known.".to_string());
    } else {
        r.push(format!("Total {} with shipping.", money(total)));
    }

    match (&o.code, o.code_pct_off) {
        (Some(code), Some(pct)) => r.push(format!(
            "Code {code} is shown on the page: {pct}% off brings {} to {}.",
            money(o.price_cents),
            money(subtotal)
        )),
        (Some(code), None) => {
            r.push(format!("Code {code} is shown on the page, but its discount is not stated, so it is not counted."))
        }
        _ => {}
    }

    match (o.free_shipping_over_cents, shipping_for(o, subtotal)) {
        (Some(min), Some(0)) if subtotal >= min => r.push(format!("Free shipping on orders from {}.", money(min))),
        (_, Some(0)) => r.push("Free shipping.".to_string()),
        (_, Some(s)) => r.push(format!("Shipping {}.", money(s))),
        (_, None) => {}
    }
    if let Some(min) = o.free_shipping_over_cents.filter(|m| subtotal < *m) {
        r.push(format!("Free shipping starts at {}; this is {} short.", money(min), money(min - subtotal)));
    }

    if let Some(m) = o.member_price_cents {
        r.push(format!(
            "Member price {} needs an account with {} that you would make yourself; not counted.",
            money(m),
            o.store_name
        ));
    }

    match o.in_stock {
        Some(false) => r.push("Out of stock when last seen.".to_string()),
        None => r.push("Stock is not stated.".to_string()),
        Some(true) => {}
    }

    let from = if o.return_from_delivery { "from delivery" } else { "from the order" };
    match o.return_days {
        Some(0) => r.push("No returns (final sale).".to_string()),
        Some(d) => r.push(format!("{d}-day returns {from}.")),
        None => r.push("Return window not stated.".to_string()),
    }
    if !o.return_note.trim().is_empty() {
        r.push(format!("Returns: {}", o.return_note.trim()));
    }

    r.push(
        match o.authorized {
            Authorized::Maker => "The maker's own store.",
            Authorized::Listed => "On the maker's dealer list.",
            Authorized::Unknown => "Not confirmed as an authorized seller.",
            Authorized::Doubtful => "Signs of a fake or grey-market seller; ranked last whatever the price.",
        }
        .to_string(),
    );

    if !cur.eq_ignore_ascii_case(main) {
        r.push(format!("Priced in {}, so it is not compared with the {main} offers.", cur.to_ascii_uppercase()));
    } else if let Some(mid) = others_median {
        if i128::from(total) * 100 < i128::from(mid) * i128::from(FAR_BELOW_PCT) {
            let pct_below = (i128::from(mid) - i128::from(total)) * 100 / i128::from(mid.max(1));
            r.push(format!(
                "{pct_below}% below the other stores' middle price ({}): check it is the same product from a real seller.",
                money(mid)
            ));
        }
    }
    r
}

/// Ranks offers best first (see the module docs for the order), each with its total and reasons.
pub fn rank_offers(offers: Vec<Offer>) -> Vec<RankedOffer> {
    let Some(main) = main_currency(&offers) else {
        return Vec::new();
    };
    let totals: Vec<(Cents, bool)> = offers.iter().map(total_for).collect();
    let mut ranked: Vec<RankedOffer> = offers
        .iter()
        .enumerate()
        .map(|(i, o)| {
            let (total, plus_shipping) = totals[i];
            let others: Vec<Cents> = offers
                .iter()
                .enumerate()
                .filter(|(j, x)| *j != i && x.currency.eq_ignore_ascii_case(&main))
                .map(|(j, _)| totals[j].0)
                .collect();
            let others_median = if others.len() >= 2 { median(others) } else { None };
            RankedOffer {
                reasons: reasons_for(o, total, plus_shipping, &main, others_median),
                total_cents: total,
                plus_shipping,
                offer: o.clone(),
            }
        })
        .collect();
    ranked.sort_by_key(|r| {
        let o = &r.offer;
        (
            !o.currency.eq_ignore_ascii_case(&main),
            o.authorized == Authorized::Doubtful,
            o.in_stock == Some(false),
            r.plus_shipping,
            r.total_cents,
            authorized_rank(o.authorized),
            Reverse(o.return_days.unwrap_or(0)),
            o.store_name.to_ascii_lowercase(),
            o.id,
        )
    });
    ranked
}

/// The stored offers of one group, ranked.
pub fn rank_group(db: &Db, group: &str) -> Result<Vec<RankedOffer>> {
    Ok(rank_offers(db.offers_in_group(group)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_support::offer;

    fn hosts(r: &[RankedOffer]) -> Vec<&str> {
        r.iter().map(|x| x.offer.store_host.as_str()).collect()
    }

    #[test]
    fn code_and_shipping_make_the_real_total() {
        // The lamp case: $50.89 less a visible 15% code = $43.26, free shipping over $40.
        let mut maker = offer("g", "maker.example.com", 5089);
        maker.code = Some("SAVE15".into());
        maker.code_pct_off = Some(15);
        maker.free_shipping_over_cents = Some(4000);
        maker.shipping_cents = Some(799);
        maker.authorized = Authorized::Maker;
        let (total, plus) = total_for(&maker);
        assert_eq!((total, plus), (4326, false));

        let mut dealer = offer("g", "dealer.example.net", 4499);
        dealer.shipping_cents = Some(0);
        dealer.authorized = Authorized::Listed;

        let mut unknown_ship = offer("g", "cheap.example.org", 4100);
        unknown_ship.shipping_cents = None;

        let ranked = rank_offers(vec![dealer, unknown_ship, maker]);
        // $41.00 plus shipping not shown until checkout is not a known $41.00: it ranks after
        // every offer whose delivered total is known.
        assert_eq!(hosts(&ranked), vec!["maker.example.com", "dealer.example.net", "cheap.example.org"]);
        assert!(ranked[2].plus_shipping);
        assert!(ranked[2].reasons[0].contains("plus shipping"), "{:?}", ranked[2].reasons);
        let m = &ranked[0];
        assert_eq!(m.total_cents, 4326);
        assert!(m.reasons.iter().any(|r| r.contains("SAVE15") && r.contains("$50.89") && r.contains("$43.26")), "{:?}", m.reasons);
        assert!(m.reasons.iter().any(|r| r.contains("Free shipping on orders from $40.00")), "{:?}", m.reasons);
        assert!(m.reasons.iter().any(|r| r == "The maker's own store."));
    }

    #[test]
    fn unknown_shipping_ranks_after_a_known_delivered_total() {
        // $41.00 + shipping the store shows only at checkout vs $43.26 delivered.
        let cheap = offer("g", "cheap.example.org", 4100);
        let mut known = offer("g", "known.example.com", 4326);
        known.shipping_cents = Some(0);
        let ranked = rank_offers(vec![cheap.clone(), known.clone()]);
        assert_eq!(hosts(&ranked), vec!["known.example.com", "cheap.example.org"]);
        let c = &ranked[1];
        assert!(c.plus_shipping);
        assert!(
            c.reasons.iter().any(|r| r.contains("not shown until checkout") && r.contains("after")),
            "{:?}",
            c.reasons
        );
        assert!(!ranked[0].reasons.iter().any(|r| r.contains("until checkout")), "{:?}", ranked[0].reasons);
        // Within the unknown-shipping band the lower known part still leads.
        let mut dearer = offer("g", "dearer.example.net", 4500);
        dearer.shipping_cents = None;
        let ranked = rank_offers(vec![dearer, known, cheap]);
        assert_eq!(hosts(&ranked), vec!["known.example.com", "cheap.example.org", "dearer.example.net"]);
        // Out of stock still goes after unknown shipping that can be bought.
        let mut gone = offer("g", "gone.example.com", 3000);
        gone.shipping_cents = Some(0);
        gone.in_stock = Some(false);
        let ranked = rank_offers(vec![gone, offer("g", "cheap.example.org", 4100)]);
        assert_eq!(hosts(&ranked), vec!["cheap.example.org", "gone.example.com"]);
    }

    #[test]
    fn below_free_shipping_threshold_pays_shipping_and_says_how_short() {
        let mut o = offer("g", "a.example.com", 3500);
        o.free_shipping_over_cents = Some(5000);
        o.shipping_cents = Some(500);
        assert_eq!(total_for(&o), (4000, false));
        let r = &rank_offers(vec![o])[0];
        assert!(r.reasons.iter().any(|x| x.contains("$15.00 short")), "{:?}", r.reasons);
        assert!(r.reasons.iter().any(|x| x == "Shipping $5.00."), "{:?}", r.reasons);
    }

    #[test]
    fn known_shipping_beats_unknown_at_the_same_total_and_authority_breaks_ties() {
        let mut a = offer("g", "a.example.com", 4000);
        a.shipping_cents = None;
        let mut b = offer("g", "b.example.com", 4000);
        b.shipping_cents = Some(0);
        let mut c = offer("g", "c.example.com", 4000);
        c.shipping_cents = Some(0);
        c.authorized = Authorized::Maker;
        let mut d = offer("g", "d.example.com", 4000);
        d.shipping_cents = Some(0);
        d.return_days = Some(60);
        let ranked = rank_offers(vec![a, b, c, d]);
        assert_eq!(hosts(&ranked), vec!["c.example.com", "d.example.com", "b.example.com", "a.example.com"]);
    }

    #[test]
    fn doubtful_out_of_stock_and_foreign_currency_go_last() {
        let mut fake = offer("g", "fake.example.com", 1000);
        fake.shipping_cents = Some(0);
        fake.authorized = Authorized::Doubtful;
        let mut gone = offer("g", "gone.example.com", 2000);
        gone.shipping_cents = Some(0);
        gone.in_stock = Some(false);
        let mut euro = offer("g", "euro.example.com", 100);
        euro.currency = "EUR".into();
        let mut ok = offer("g", "ok.example.com", 5000);
        ok.shipping_cents = Some(0);
        let mut ok2 = offer("g", "ok2.example.com", 5200);
        ok2.shipping_cents = Some(0);
        let ranked = rank_offers(vec![euro, fake, gone, ok2, ok]);
        assert_eq!(
            hosts(&ranked),
            vec!["ok.example.com", "ok2.example.com", "gone.example.com", "fake.example.com", "euro.example.com"]
        );
        let fake_r = &ranked[3];
        assert!(fake_r.reasons.iter().any(|r| r.contains("grey-market")));
        assert!(fake_r.reasons.iter().any(|r| r.contains("below the other stores' middle price")), "{:?}", fake_r.reasons);
        assert!(ranked[2].reasons.iter().any(|r| r.contains("Out of stock")));
        assert!(ranked[4].reasons.iter().any(|r| r.contains("Priced in EUR")), "{:?}", ranked[4].reasons);
        assert!(!ranked[0].reasons.iter().any(|r| r.contains("middle price")));
    }

    #[test]
    fn member_prices_and_codes_without_a_percentage_are_not_counted() {
        let mut o = offer("g", "a.example.com", 5000);
        o.shipping_cents = Some(0);
        o.member_price_cents = Some(3000);
        o.code = Some("HELLO".into());
        let r = &rank_offers(vec![o])[0];
        assert_eq!(r.total_cents, 5000);
        assert!(r.reasons.iter().any(|x| x.contains("Member price $30.00") && x.contains("not counted")));
        assert!(r.reasons.iter().any(|x| x.contains("HELLO") && x.contains("not counted")));
    }

    #[test]
    fn helpers() {
        assert_eq!(main_currency(&[]), None);
        let mut e1 = offer("g", "a.example.com", 1);
        e1.currency = "eur".into();
        let mut e2 = e1.clone();
        e2.store_host = "b.example.com".into();
        let u = offer("g", "c.example.com", 1);
        assert_eq!(main_currency(&[e1.clone(), e2, u.clone()]).as_deref(), Some("EUR"));
        assert_eq!(main_currency(&[e1, u]).as_deref(), Some("USD"), "ties go to USD");
        assert_eq!(median(vec![3, 1, 2]), Some(2));
        assert_eq!(median(vec![1, 4]), Some(2));
        assert_eq!(median(vec![3, 4]), Some(3));
        assert_eq!(median(vec![]), None);
        assert!(rank_offers(vec![]).is_empty());
    }

    #[test]
    fn ranks_a_stored_group() {
        let db = Db::open_in_memory().unwrap();
        let mut a = offer("g", "a.example.com", 5000);
        a.shipping_cents = Some(0);
        let mut b = offer("g", "b.example.com", 4000);
        b.shipping_cents = Some(0);
        db.upsert_offer(&a).unwrap();
        db.upsert_offer(&b).unwrap();
        assert_eq!(hosts(&rank_group(&db, "g").unwrap()), vec!["b.example.com", "a.example.com"]);
        assert!(rank_group(&db, "none").unwrap().is_empty());
    }
}
