//! Turns Browse API replies into search hits and buy-check item files. Field names
//! follow eBay's published Browse API spec (ItemSummary, Item, ConvertedAmount,
//! Seller, ShippingOption, ItemReturnTerms). Anything eBay doesn't give stays
//! unknown, so the checks ask about it instead of assuming.

use buy_check_core::links;
use buy_check_core::model::Item;
use serde::Deserialize;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Amount {
    value: Option<String>,
    currency: Option<String>,
}

impl Amount {
    /// The amount in US dollars, or `None` for another currency or a bad number.
    fn usd(&self) -> Option<f64> {
        if self.currency.as_deref().is_some_and(|c| c != "USD") {
            return None;
        }
        self.value.as_deref()?.trim().parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0)
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Seller {
    username: Option<String>,
    feedback_percentage: Option<String>,
    feedback_score: Option<i64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Shipping {
    shipping_cost: Option<Amount>,
    max_estimated_delivery_date: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Location {
    city: Option<String>,
    state_or_province: Option<String>,
    postal_code: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReturnTerms {
    returns_accepted: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Summary {
    legacy_item_id: Option<String>,
    title: Option<String>,
    price: Option<Amount>,
    condition: Option<String>,
    condition_id: Option<String>,
    item_web_url: Option<String>,
    seller: Option<Seller>,
    #[serde(default)]
    shipping_options: Vec<Shipping>,
    item_location: Option<Location>,
    #[serde(default)]
    buying_options: Vec<String>,
    current_bid_price: Option<Amount>,
    item_group_href: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchReply {
    #[serde(default)]
    item_summaries: Vec<Summary>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FullItem {
    legacy_item_id: Option<String>,
    title: Option<String>,
    price: Option<Amount>,
    condition: Option<String>,
    condition_id: Option<String>,
    item_web_url: Option<String>,
    seller: Option<Seller>,
    #[serde(default)]
    shipping_options: Vec<Shipping>,
    item_location: Option<Location>,
    #[serde(default)]
    buying_options: Vec<String>,
    current_bid_price: Option<Amount>,
    brand: Option<String>,
    mpn: Option<String>,
    return_terms: Option<ReturnTerms>,
    category_path: Option<String>,
}

/// One search result, ready to print.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Hit {
    pub item_number: Option<String>,
    pub title: String,
    pub price: Option<f64>,
    pub shipping: Option<f64>,
    pub condition: String,
    pub seller: String,
    pub feedback: Option<String>,
    pub location: Option<String>,
    pub auction: bool,
    /// The listing has variations (size, colour): pick one on eBay and use that link.
    pub has_variations: bool,
    pub url: Option<String>,
}

/// eBay condition ids → buy-check condition words.
pub fn condition(id: Option<&str>, text: Option<&str>) -> Option<String> {
    let word = match id.map(str::trim) {
        Some("1000") => "new",
        Some("1500") => "open-box",
        // "New with defects": not intact, so treated like used.
        Some("1750") => "used",
        Some("2000") | Some("2010") | Some("2020") | Some("2030") | Some("2500") => "renewed",
        Some("7000") => "for-parts",
        Some(i) if i.starts_with(['2', '3', '4', '5', '6']) && i.len() == 4 => "used",
        _ => {
            let t = text?.to_ascii_lowercase();
            return Some(if t.contains("parts") {
                "for-parts".into()
            } else if t == "new" || t.starts_with("brand new") {
                "new".into()
            } else if t.contains("open box") {
                "open-box".into()
            } else if t.contains("refurbished") {
                "renewed".into()
            } else {
                "used".into()
            });
        }
    };
    Some(word.into())
}

fn clean_url(u: Option<&str>) -> Option<String> {
    u.and_then(|u| links::clean(u).ok()).map(|c| c.url)
}

fn feedback(s: &Seller) -> Option<String> {
    match (&s.feedback_percentage, s.feedback_score) {
        (Some(p), Some(n)) => Some(format!("{p}% of {n}")),
        (Some(p), None) => Some(format!("{p}%")),
        (None, Some(n)) => Some(format!("score {n}")),
        (None, None) => None,
    }
}

fn place(l: &Location) -> Option<String> {
    let parts: Vec<&str> = [l.city.as_deref(), l.state_or_province.as_deref(), l.postal_code.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    (!parts.is_empty()).then(|| parts.join(", "))
}

pub fn hits(json: &str) -> Result<Vec<Hit>, String> {
    let reply: SearchReply = serde_json::from_str(json).map_err(|e| format!("eBay's search reply didn't parse: {e}"))?;
    Ok(reply
        .item_summaries
        .into_iter()
        .map(|s| Hit {
            item_number: s.legacy_item_id,
            title: s.title.unwrap_or_else(|| "(no title)".into()),
            price: s.price.as_ref().or(s.current_bid_price.as_ref()).and_then(Amount::usd),
            shipping: s.shipping_options.first().and_then(|o| o.shipping_cost.as_ref()).and_then(Amount::usd),
            condition: condition(s.condition_id.as_deref(), s.condition.as_deref()).unwrap_or_else(|| "unknown".into()),
            seller: s.seller.as_ref().and_then(|x| x.username.clone()).unwrap_or_else(|| "unknown".into()),
            feedback: s.seller.as_ref().and_then(feedback),
            location: s.item_location.as_ref().and_then(place),
            auction: s.buying_options.iter().any(|b| b == "AUCTION"),
            has_variations: s.item_group_href.is_some(),
            url: clean_url(s.item_web_url.as_deref()),
        })
        .collect())
}

/// A full listing as a buy-check item. Category, bays, connection and box contents
/// aren't structured in eBay's data, so they're left for you (or price-scout) to
/// fill in from the listing; until then the report asks about them.
pub fn item(json: &str) -> Result<Item, String> {
    let it: FullItem = serde_json::from_str(json).map_err(|e| format!("eBay's item reply didn't parse: {e}"))?;
    let title = it.title.clone().filter(|t| !t.trim().is_empty()).ok_or("eBay's item reply has no title")?;

    let mut notes: Vec<String> = vec!["From eBay".into()];
    if let Some(n) = &it.legacy_item_id {
        notes[0].push_str(&format!(" item {n}"));
    }
    if let Some(c) = &it.category_path {
        notes.push(format!("category {c}"));
    }
    if let Some(f) = it.seller.as_ref().and_then(feedback) {
        notes.push(format!("seller feedback {f}"));
    }
    if let Some(p) = it.item_location.as_ref().and_then(place) {
        notes.push(format!("located in {p}"));
    }
    if let Some(c) = &it.condition {
        notes.push(format!("eBay condition \"{c}\""));
    }
    let auction = it.buying_options.iter().any(|b| b == "AUCTION");
    // Auctions may only carry the current bid.
    let price = it.price.as_ref().or(it.current_bid_price.as_ref()).and_then(Amount::usd);
    if price.is_none() {
        if let Some(cur) = it.price.as_ref().and_then(|p| p.currency.clone()) {
            notes.push(format!("priced in {cur}, not USD"));
        }
    }
    let first_ship = it.shipping_options.first();
    let delivery = first_ship
        .and_then(|o| o.max_estimated_delivery_date.as_deref())
        .map(|d| d.chars().take(10).collect::<String>())
        .filter(|d| buy_check_core::date::is_valid(d));
    let model = it
        .mpn
        .clone()
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty() && !m.eq_ignore_ascii_case("does not apply"));
    if let Some(b) = &it.brand {
        notes.push(format!("brand {b}"));
    }

    let item = Item {
        title,
        url: clean_url(it.item_web_url.as_deref()),
        model,
        price,
        shipping: first_ship.and_then(|o| o.shipping_cost.as_ref()).and_then(Amount::usd),
        seller: it.seller.as_ref().and_then(|s| s.username.clone()),
        condition: condition(it.condition_id.as_deref(), it.condition.as_deref()),
        returns_accepted: it.return_terms.as_ref().and_then(|r| r.returns_accepted),
        auction: auction.then_some(true),
        delivery_date: delivery,
        notes: Some(notes.join("; ")),
        ..Default::default()
    };
    item.validate()?;
    Ok(item)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEARCH: &str = r#"{
      "href": "x", "total": 2, "limit": 10, "offset": 0,
      "itemSummaries": [
        {"itemId": "v1|315123456789|0", "legacyItemId": "315123456789",
         "title": "4-Bay 3.5in USB-C Enclosure",
         "price": {"value": "89.99", "currency": "USD"},
         "condition": "Used", "conditionId": "3000",
         "itemWebUrl": "https://www.ebay.com/itm/315123456789?hash=item1&_trkparms=abc",
         "seller": {"username": "drivesrus", "feedbackPercentage": "99.6", "feedbackScore": 5120},
         "shippingOptions": [{"shippingCostType": "FIXED", "shippingCost": {"value": "0.00", "currency": "USD"}}],
         "itemLocation": {"postalCode": "900**", "country": "US"},
         "buyingOptions": ["FIXED_PRICE", "BEST_OFFER"]},
        {"itemId": "v1|2|0", "title": "Enclosure (auction)", "price": {"value": "12.00", "currency": "GBP"},
         "condition": "For parts or not working", "buyingOptions": ["AUCTION"],
         "itemGroupHref": "https://api.ebay.com/buy/browse/v1/item/get_items_by_item_group?item_group_id=2"}
      ]
    }"#;

    const ITEM: &str = r#"{
      "itemId": "v1|315123456789|0", "legacyItemId": "315123456789",
      "title": "DOCKMATE 4-Bay Enclosure D4",
      "brand": "DOCKMATE", "mpn": "D4-100200A",
      "price": {"value": "94.50", "currency": "USD"},
      "condition": "New", "conditionId": "1000",
      "itemWebUrl": "https://www.ebay.com/itm/315123456789?var=0&mkevt=1",
      "seller": {"username": "dockmate_official", "feedbackPercentage": "98.9", "feedbackScore": 20311},
      "shippingOptions": [{"shippingCost": {"value": "5.99", "currency": "USD"},
                           "minEstimatedDeliveryDate": "2026-10-28T07:00:00.000Z",
                           "maxEstimatedDeliveryDate": "2026-10-31T07:00:00.000Z"}],
      "returnTerms": {"returnsAccepted": true, "returnPeriod": {"value": 30, "unit": "CALENDAR_DAY"}},
      "itemLocation": {"city": "Columbus", "stateOrProvince": "Ohio", "postalCode": "432**", "country": "US"},
      "categoryPath": "Computers/Tablets & Networking|Drives, Storage & Blank Media|Hard Drive Enclosures & Docks",
      "buyingOptions": ["FIXED_PRICE"]
    }"#;

    #[test]
    fn search_hits_map_and_clean() {
        let h = hits(SEARCH).unwrap();
        assert_eq!(h.len(), 2);
        assert_eq!(h[0].item_number.as_deref(), Some("315123456789"));
        assert_eq!(h[0].price, Some(89.99));
        assert_eq!(h[0].shipping, Some(0.0));
        assert_eq!(h[0].condition, "used");
        assert_eq!(h[0].feedback.as_deref(), Some("99.6% of 5120"));
        assert_eq!(h[0].url.as_deref(), Some("https://www.ebay.com/itm/315123456789"));
        assert!(!h[0].auction);
        // Non-USD prices aren't shown as dollars; for-parts is recognised from text.
        assert_eq!(h[1].price, None);
        assert_eq!(h[1].condition, "for-parts");
        assert!(h[1].auction);
        assert!(h[1].has_variations && !h[0].has_variations);
    }

    #[test]
    fn auctions_use_the_current_bid_and_say_so() {
        let it = item(r#"{"title":"Box","buyingOptions":["AUCTION"],"currentBidPrice":{"value":"41.00","currency":"USD"}}"#).unwrap();
        assert_eq!(it.price, Some(41.0));
        assert_eq!(it.auction, Some(true));
    }

    #[test]
    fn a_full_item_becomes_an_item_file_with_unknowns_left_unknown() {
        let it = item(ITEM).unwrap();
        assert_eq!(it.title, "DOCKMATE 4-Bay Enclosure D4");
        assert_eq!(it.model.as_deref(), Some("D4-100200A"));
        assert_eq!((it.price, it.shipping), (Some(94.5), Some(5.99)));
        assert_eq!(it.condition.as_deref(), Some("new"));
        assert_eq!(it.returns_accepted, Some(true));
        assert_eq!(it.delivery_date.as_deref(), Some("2026-10-31"));
        assert_eq!(it.url.as_deref(), Some("https://www.ebay.com/itm/315123456789"));
        assert!(it.notes.as_deref().unwrap().contains("Hard Drive Enclosures"));
        assert!(it.notes.as_deref().unwrap().contains("eBay condition \"New\""));
        assert_eq!(it.auction, None);
        // Not in eBay's structured data: left for the listing reader.
        assert!(it.category.is_none() && it.bays.is_none() && it.connection.is_none() && it.includes.is_empty());
    }

    #[test]
    fn condition_ids_map() {
        assert_eq!(condition(Some("1000"), None).as_deref(), Some("new"));
        assert_eq!(condition(Some("1500"), None).as_deref(), Some("open-box"));
        assert_eq!(condition(Some("1750"), None).as_deref(), Some("used"));
        assert_eq!(condition(Some("2500"), None).as_deref(), Some("renewed"));
        assert_eq!(condition(Some("3000"), None).as_deref(), Some("used"));
        assert_eq!(condition(Some("7000"), None).as_deref(), Some("for-parts"));
        assert_eq!(condition(None, None), None);
    }

    #[test]
    fn junk_replies_are_errors_not_empty_results() {
        assert!(hits("<html>").is_err());
        assert!(item("{}").is_err());
        assert!(item(r#"{"title":"x","price":{"value":"-3","currency":"USD"}}"#).unwrap().price.is_none());
    }
}
