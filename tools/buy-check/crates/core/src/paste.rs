//! Reads a listing's pasted text (Facebook Marketplace, OfferUp, Craigslist or any
//! store page) into an item. These sites have no API buy-check may use, so the
//! person copies the text and nothing is fetched.
//!
//! The same rule as `extract`: a fact the text doesn't state stays unknown. A
//! private seller's name is never read, and the description itself isn't kept.

use crate::extract::{self, Extracted, PageFacts};

/// Far more than a listing; a whole site copied by accident is refused.
pub const MAX_CHARS: usize = 60_000;

/// Lines that are the site's own buttons and headings, never a title.
const CHROME: &[&str] = &[
    "marketplace", "search marketplace", "browse all", "message", "message seller", "send", "send message", "save", "saved", "share", "details",
    "description", "about this item", "seller", "home", "log in", "login", "sign up", "back", "menu", "notifications", "inbox", "previous", "next", "see more",
    "see less", "make offer", "make an offer", "ask", "buy now", "add to cart", "report", "report this listing", "condition", "location", "price",
    "reply", "favorite", "hide", "flag", "print", "sell", "categories", "filters", "is this still available?", "hi, is this available?", "more",
    "pending", "sold", "free", "new", "offerup", "facebook", "craigslist", "mercari", "poshmark",
];

/// Everything from one of these on is about other listings or the seller.
const TAIL: &[&str] = &[
    "seller information", "seller details", "meet the seller", "about the seller", "similar listings", "similar items", "today's picks", "related items",
    "related listings", "more from this seller", "more listings", "other listings", "sponsored", "people also viewed", "you may also like", "you might also like",
    "more like this",
];

/// Labels some sites put on their own line, with the value on the next one.
const STACKED_LABELS: &[&str] = &[
    "condition", "brand", "model", "model number", "item model number", "mpn", "connectivity technology", "hardware interface", "interface", "form factor", "sold by",
];

/// The marketplace a link or the text belongs to, worded as who's selling.
pub fn private_seller(url: &str, text: &str) -> Option<&'static str> {
    let host = url.split("://").nth(1).unwrap_or("").split(['/', '?']).next().unwrap_or("").to_ascii_lowercase();
    let on = |site: &str| host == site || host.ends_with(&format!(".{site}"));
    let t = text.to_ascii_lowercase();
    if on("facebook.com") || on("fb.com") {
        Some("a private seller on Facebook")
    } else if on("offerup.com") {
        Some("a private seller on OfferUp")
    } else if on("craigslist.org") {
        Some("a private seller on Craigslist")
    } else if on("mercari.com") {
        Some("a private seller on Mercari")
    } else if on("poshmark.com") {
        Some("a private seller on Poshmark")
    } else if !host.is_empty() {
        None
    } else if t.contains("joined facebook in") || t.contains("search marketplace") {
        Some("a private seller on Facebook")
    } else if t.contains("qr code link to this post") {
        Some("a private seller on Craigslist")
    } else if t.contains("offerup") {
        Some("a private seller on OfferUp")
    } else {
        None
    }
}

fn is_chrome(line: &str) -> bool {
    let l = line.to_ascii_lowercase();
    let l = l.trim_end_matches(':').trim();
    CHROME.contains(&l)
        || l.starts_with("http://")
        || l.starts_with("https://")
        || ["listed ", "posted ", "updated ", "photo ", "image ", "qr code link"].iter().any(|p| l.starts_with(p))
        || !l.contains(|c: char| c.is_alphabetic())
}

/// "$60", "$1,200 · In stock", "Price: $60", "$60$80" (now, was). Not a shipping
/// charge, a monthly payment or a discount.
fn price_line(line: &str) -> Option<f64> {
    let l = line.to_ascii_lowercase();
    let l = l.strip_prefix("price").map(|r| r.trim_start_matches([':', ' '])).unwrap_or(&l);
    let l = l.strip_prefix("asking").map(str::trim_start).unwrap_or(l);
    let l = l.strip_prefix("us ").unwrap_or(l);
    if !l.starts_with('$') || l.len() > 60 || ["ship", "deliver", "/mo", "month", " off", "save"].iter().any(|w| l.contains(w)) {
        return None;
    }
    dollars(l)
}

/// The amount after the first `$`; "$1.2k" is left unread.
fn dollars(text: &str) -> Option<f64> {
    let after = &text[text.find('$')? + 1..];
    let rest = after.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ',');
    if rest.starts_with(['k', 'K']) {
        return None;
    }
    extract::money(text)
}

/// "4-bay enclosure - $60 (Springfield)" or "4-bay enclosure $60" → title and price.
fn title_with_price(line: &str) -> Option<(String, f64)> {
    let i = line.find('$')?;
    let title = line[..i].trim_end().trim_end_matches(['-', '–', '—', '·', '|', ':']).trim();
    if line.len() > 160 || title.chars().filter(|c| c.is_alphabetic()).count() < 3 {
        return None;
    }
    Some((title.to_string(), dollars(&line[i..])?))
}

/// Marketplace condition words, in the words `extract` knows. Craigslist's "like new"
/// and "good" are used goods.
fn condition_words(value: &str) -> String {
    let v = value.to_ascii_lowercase();
    if v.contains("salvage") {
        "for parts".into()
    } else if v.contains("reconditioned") {
        "refurbished".into()
    } else if ["like new", "excellent", "good", "fair"].iter().any(|w| v.starts_with(w)) {
        "used".into()
    } else {
        value.into()
    }
}

/// A short "Label: value" or "Label<tab>value" line.
fn labelled(line: &str) -> Option<(String, String)> {
    let (k, v) = line.split_once('\t').or_else(|| line.split_once(':'))?;
    let (k, v) = (k.trim(), v.trim());
    let label = !k.is_empty() && k.len() <= 40 && k.split_whitespace().count() <= 5 && !k.contains(['.', ',', '!', '?', '$']);
    (label && !v.is_empty() && v.len() <= 200 && !v.starts_with("//")).then(|| (k.to_string(), v.to_string()))
}

fn sentences(lines: &[String]) -> Vec<String> {
    lines
        .iter()
        .flat_map(|l| l.split(". ").flat_map(|s| s.split("! ")).flat_map(|s| s.split(';')))
        .map(|s| s.trim().trim_start_matches(['-', '•', '*', '·']).trim().trim_end_matches(['.', '!']).to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// The rest of the sentence after the first of these phrases. Works on lowercase
/// text, which is all the checks compare anyway.
fn after<'a>(s: &'a str, phrases: &[&str]) -> Option<&'a str> {
    phrases.iter().find_map(|p| s.find(p).map(|i| s[i + p.len()..].trim_start_matches([':', ' '])))
}

fn things(list: &str) -> Vec<String> {
    list.split([',', '+', '&'])
        .flat_map(|p| p.split(" and "))
        .map(|p| {
            let p = p.trim();
            let p = p.strip_prefix("and ").unwrap_or(p);
            let p = ["the ", "a ", "an ", "its ", "original "].iter().fold(p, |p, w| p.strip_prefix(w).unwrap_or(p));
            p.trim().to_string()
        })
        .filter(|p| !p.is_empty() && p.len() <= 60)
        .collect()
}

/// Reads pasted text into an item. `url` is the listing's link, or empty.
pub fn to_item(text: &str, url: &str, today: &str) -> Result<Extracted, String> {
    if text.chars().count() > MAX_CHARS {
        return Err("That's more text than one listing. Copy just the listing: its title, price and description.".into());
    }
    let lines: Vec<String> = text
        .lines()
        .map(|l| l.split('\t').map(|c| c.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|c| !c.is_empty()).collect::<Vec<_>>().join("\t"))
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() {
        return Err("There's no text to read.".into());
    }
    let mut notes = Vec::new();

    // Title and price. The price has its own line on most sites, right under the title.
    let first = lines.iter().position(|l| !is_chrome(l));
    let mut price = None;
    let mut title = None;
    let mut start = 0;
    for (i, l) in lines.iter().enumerate() {
        if let Some(p) = price_line(l) {
            // The nearest real line above it; below it when the price was copied first.
            let above = (0..i).rev().find(|j| !is_chrome(&lines[*j]));
            let at = above.or_else(|| (i + 1..lines.len()).find(|j| !is_chrome(&lines[*j]) && price_line(&lines[*j]).is_none()));
            (price, title, start) = (Some(p), at.map(|j| lines[j].clone()), at.unwrap_or(i).max(i) + 1);
            break;
        }
        if Some(i) == first || (l.contains(" - $") && i < 8) {
            if let Some((t, p)) = title_with_price(l) {
                (price, title, start) = (Some(p), Some(t), i + 1);
                break;
            }
        }
    }
    if title.is_none() {
        if let Some(i) = first {
            title = Some(lines[i].clone());
            start = start.max(i + 1);
        }
    }
    let title = title.ok_or("No title found. Copy the listing's title along with the rest.")?;
    let title = title.replace('\t', " ").chars().take(300).collect::<String>();
    if price.is_none() && lines.iter().any(|l| l.eq_ignore_ascii_case("free")) {
        price = Some(0.0);
    }

    let end = (start..lines.len())
        .find(|i| {
            let l = lines[*i].to_ascii_lowercase().replace('\u{2019}', "'");
            TAIL.iter().any(|t| l == *t || l.trim_end_matches(':') == *t)
        })
        .unwrap_or(lines.len());

    // Labelled facts; everything else in the listing is its description.
    let mut f = PageFacts { url: url.trim().to_string(), title: Some(title.clone()), ..Default::default() };
    if f.url.is_empty() {
        // A line that's only a link is the listing's; one inside the description may not be.
        let link = |l: &&String| (l.starts_with("https://") || l.starts_with("http://")) && !l.contains([' ', '\t']);
        f.url = lines.iter().find(link).cloned().unwrap_or_default();
    }
    let mut detail: Vec<String> = Vec::new();
    let mut i = start;
    while i < end {
        let l = &lines[i];
        let low = l.to_ascii_lowercase();
        let stacked = STACKED_LABELS.contains(&low.trim_end_matches(':')) && i + 1 < end;
        let pair = if stacked { Some((l.trim_end_matches(':').to_string(), lines[i + 1].clone())) } else { labelled(l) };
        i += if stacked { 2 } else { 1 };
        if let Some((k, v)) = pair {
            match k.to_ascii_lowercase().as_str() {
                "condition" => f.condition = Some(condition_words(&v)),
                "seller" | "sold by" => f.seller = Some(v),
                "ships from" => f.ships_from = Some(v),
                "shipping" | "delivery" => f.shipping = Some(v),
                "returns" | "return policy" => f.returns = Some(v),
                "price" | "asking" => price = price.or_else(|| dollars(&v)),
                "make / manufacturer" => f.specs.push(("Brand".into(), v)),
                "model name / number" => f.specs.push(("Model".into(), v)),
                _ => {
                    // "Includes: cable, adapter" is description; so is any other prose with a colon.
                    detail.push(l.replace('\t', ": "));
                    f.specs.push((k, v));
                }
            }
        } else if low.starts_with("used - ") || low.starts_with("used (") || low.starts_with("open box (") {
            f.condition.get_or_insert_with(|| l.clone());
        } else if !is_chrome(l) {
            detail.push(l.replace('\t', " "));
        }
    }
    f.specs.truncate(100);

    let listing = lines[start..end].join("\n").to_ascii_lowercase().replace('\u{2019}', "'");
    let says = |list: &[&str]| list.iter().any(|w| listing.contains(w));
    let said: Vec<String> = sentences(&detail).iter().map(|s| s.to_ascii_lowercase().replace('\u{2019}', "'")).collect();

    // Working order, returns, availability.
    if says(&["for parts", "parts only", "parts or repair"]) && !says(&["not for parts"]) {
        f.condition = Some("for parts".into());
        notes.push("Condition: the text says it's for parts.".into());
    }
    let faults = ["not working", "doesn't work", "does not work", "won't turn on", "doesn't turn on", "does not turn on", "doesn't power on", "broken", "untested", "as is", "as-is"];
    if let Some(w) = faults.iter().find(|w| listing.contains(**w)) {
        notes.push(format!("The text says \"{w}\": read that part again before buying."));
    }
    if f.returns.is_none() && says(&["no returns", "no refunds", "all sales final", "all sales are final", "final sale"]) {
        f.returns = Some("no returns".into());
    }
    if let Some(l) = lines[..end].iter().find(|l| ["sold", "pending", "sale pending"].contains(&l.to_ascii_lowercase().as_str())) {
        notes.push(format!("The listing is marked {}.", l.to_ascii_lowercase()));
    }

    // Shipping, or none because you pick it up.
    let pickup = says(&["local pickup", "pickup only", "pick up only", "pick-up only", "local pick up", "door pickup", "public meetup", "meet up", "cash only"]);
    if f.shipping.is_none() {
        f.shipping = lines[start..end].iter().find(|l| {
            let l = l.to_ascii_lowercase();
            l.len() <= 80 && (l.contains("free shipping") || (l.contains('$') && (l.contains("shipping") || l.contains("ships for"))))
        }).cloned();
        if f.shipping.is_none() && pickup {
            f.shipping = Some("free".into());
            notes.push("Shipping: none, it's a local pickup.".into());
        }
    }

    // Who sells it. Names of private sellers stay out of the item and its reports.
    if let Some(who) = private_seller(&f.url, text) {
        f.seller = Some(who.into());
        notes.push(format!("Seller: {who}. Names aren't kept."));
    }

    // Box contents, in the way people write them.
    let mut missing: Vec<String> = Vec::new();
    for s in &said {
        if ["package includes", "package contents", "in the box", "not included"].iter().any(|k| s.contains(k)) {
            continue; // `extract` reads these from the bullets.
        }
        if let Some(rest) = after(s, &["does not come with", "doesn't come with", "does not include", "doesn't include", "missing", "without"]) {
            missing.extend(things(rest));
        } else if let Some(rest) = after(s, &["comes with", "comes w/", "includes", "included:", "including"]) {
            let (has, not) = rest.split_once(" but no ").map_or((rest, None), |(a, b)| (a, Some(b)));
            f.in_box.extend(things(has));
            missing.extend(not.map(things).unwrap_or_default());
        } else if let Some(rest) = s.strip_prefix("no ").filter(|r| ["cable", "cord", "adapter", "charger", "power supply", "bracket"].iter().any(|w| r.contains(w))) {
            missing.extend(things(rest));
        }
    }
    f.in_box.truncate(40);
    f.bullets = detail.iter().filter(|d| d.len() <= 2_000).take(300).cloned().collect();

    let mut read = extract::to_item(&f, today);
    let item = &mut read.item;
    item.price = price;
    if item.condition.is_none() && f.condition.is_some() {
        notes.push(format!("Condition: \"{}\" isn't one buy-check knows; pick one.", f.condition.as_deref().unwrap_or("")));
    }
    item.not_included.extend(missing.iter().take(40).cloned());
    if item.power.is_none() && missing.iter().any(|m| m.contains("power") || m.contains("charger")) {
        item.power = Some("not-included".into());
    }
    if !missing.is_empty() {
        notes.push(format!("Not included: {}.", missing.join(", ")));
    }

    // People put the details in the description, not the title: use it for what's still missing.
    let mut from_text = Vec::new();
    if matches!(item.category.as_deref(), Some("drive-enclosure" | "drive-dock" | "nas")) {
        if item.bays.is_none() {
            item.bays = said.iter().find_map(|s| extract::bays(s));
            from_text.extend(item.bays.map(|b| format!("{b} bays")));
        }
        // "I ran two 2.5 inch SSDs in it" isn't the bay size; "fits 3.5 inch drives" is.
        let fits: Vec<&String> = said.iter().filter(|s| ["bay", "fit", "holds", "support", "accepts", "takes", "compatible"].iter().any(|w| s.contains(w))).collect();
        if item.bay_size.is_none() {
            let says = |size: &str| fits.iter().any(|s| extract::mentions_size(s, size));
            item.bay_size = if says("3.5") { Some("3.5".into()) } else if says("2.5") { Some("2.5".into()) } else { None };
            from_text.extend(item.bay_size.as_ref().map(|s| format!("{s}\" bays")));
        }
        if item.bay_interface.is_none() {
            let has = |w: &str| said.iter().any(|s| extract::has_word(s, w));
            item.bay_interface = match (has("sata"), has("nvme")) {
                (true, false) => Some("sata".into()),
                (false, true) => Some("nvme".into()),
                _ => None,
            };
            from_text.extend(item.bay_interface.as_ref().map(|s| s.to_uppercase()));
        }
    }
    match item.category.as_deref() {
        Some("ram") => {
            let all = said.join("\n");
            if item.memory_type.is_none() {
                item.memory_type = match (extract::has_word(&all, "ddr4"), extract::has_word(&all, "ddr5")) {
                    (true, false) => Some("ddr4".into()),
                    (false, true) => Some("ddr5".into()),
                    _ => None,
                };
                from_text.extend(item.memory_type.as_ref().map(|s| s.to_uppercase()));
            }
            if item.modules.is_none() {
                if let Some((n, gb)) = extract::memory_kit(&all) {
                    (item.modules, item.module_gb) = (Some(n), Some(gb));
                    from_text.push(format!("{n} × {gb} GB"));
                }
            }
            if item.speed_mts.is_none() {
                item.speed_mts = extract::memory_speed(&extract::words(&all));
                from_text.extend(item.speed_mts.map(|s| format!("{s} MT/s")));
            }
        }
        Some("m2-ssd" | "gpu" | "monitor") | None => {}
        _ if item.connection.is_none() && item.wireless.is_none() => {
            // A cable in the box, or what it works with, isn't the device's own port.
            let own: Vec<&str> = said
                .iter()
                .filter(|s| !["cable", "cord", "includ", "comes w", "come with", "adapter", "works with", "compatible", "charg", "missing", "without"].iter().any(|w| s.contains(w)))
                .map(String::as_str)
                .collect();
            item.connection = own.iter().find_map(|s| extract::connection(s));
            from_text.extend(item.connection.as_ref().map(|c| format!("connects by {c}")));
        }
        _ => {}
    }
    if !from_text.is_empty() {
        notes.push(format!("From the description: {}.", from_text.join(", ")));
    }
    if item.category.is_none() {
        notes.push("Category: not recognized from the title. Pick one if it's tech gear.".into());
    }
    if item.price.is_none() {
        notes.push("Price: not found in US dollars.".into());
    }
    // Facts filled in from the description replace the "not stated" line.
    if item.category.as_deref() == Some("ram") && !from_text.is_empty() {
        read.notes.retain(|n| !n.starts_with("Memory:"));
    }
    read.notes.extend(notes);
    read.item.validate()?;
    Ok(read)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TODAY: &str = "2026-12-26";

    fn read(text: &str) -> Extracted {
        to_item(text, "", TODAY).unwrap()
    }

    // Made-up listings in the order each site's page text comes out when copied.
    const FACEBOOK: &str = "Marketplace\nSearch Marketplace\nDOCKMATE hard drive enclosure\n$60$80\nListed 3 days ago in Springfield, CA\nMessage\nSave\nShare\nDetails\nCondition\nUsed - like new\n4 bay enclosure, fits 3.5\u{201d} SATA drives. USB-C 10Gbps. Comes with power adapter and USB-C to USB-C cable. No returns\nSee less\nSpringfield, CA\nLocation is approximate\nSeller information\nSeller details\nPat Example\nJoined Facebook in 2012\nToday\u{2019}s picks\n$5\nNVMe enclosure";

    #[test]
    fn a_facebook_page_is_read() {
        let e = read(FACEBOOK);
        let it = &e.item;
        assert_eq!((it.title.as_str(), it.price), ("DOCKMATE hard drive enclosure", Some(60.0)));
        assert_eq!(it.condition.as_deref(), Some("used"));
        assert_eq!((it.bays, it.bay_size.as_deref(), it.bay_interface.as_deref()), (Some(4), Some("3.5"), Some("sata")), "{:?}", e.notes);
        assert_eq!(it.connection.as_deref(), Some("usb-c-10gbps"));
        assert_eq!((it.power.as_deref(), it.returns_accepted), (Some("included"), Some(false)));
        assert_eq!(it.includes, ["power adapter", "usb-c to usb-c cable"]);
        assert_eq!(it.seller.as_deref(), Some("a private seller on Facebook"));
        assert!(!format!("{e:?}").contains("Pat"), "the seller's name isn't kept");
    }

    #[test]
    fn offerup_and_craigslist_are_read() {
        let e = to_item(
            "Corsair Vengeance desktop memory\n$45\nPosted 2 days ago in Springfield, CA\nCondition: Used (normal wear)\nDescription\nDDR4 kit, 2x16GB at 3200MHz. Pickup only.\nSimilar listings\nDDR5 kit\n$200",
            "https://offerup.com/item/detail/123",
            TODAY,
        )
        .unwrap();
        let it = &e.item;
        assert_eq!((it.price, it.shipping, it.condition.as_deref()), (Some(45.0), Some(0.0), Some("used")));
        assert_eq!((it.memory_type.as_deref(), it.modules, it.module_gb, it.speed_mts), (Some("ddr4"), Some(2), Some(16), Some(3200)));
        assert_eq!(it.seller.as_deref(), Some("a private seller on OfferUp"));

        let it = read("2-bay hard drive dock - $1,020 (Springfield)\ncondition: like new\nmodel name / number: DK-2\nQR Code Link to This Post\nWorks great. Missing the power adapter.").item;
        assert_eq!((it.title.as_str(), it.price), ("2-bay hard drive dock", Some(1020.0)));
        assert_eq!((it.condition.as_deref(), it.model.as_deref()), (Some("used"), Some("DK-2")), "like new isn't new");
        assert_eq!((it.power.as_deref(), it.not_included.as_slice()), (Some("not-included"), &["power adapter".to_string()][..]));
    }

    #[test]
    fn price_first_and_title_only_both_work() {
        let it = read("$60\nLogitech webcam\nCondition\nNew").item;
        assert_eq!((it.title.as_str(), it.price, it.condition.as_deref()), ("Logitech webcam", Some(60.0), Some("new")));
        let it = read("Logitech webcam").item;
        assert_eq!((it.title.as_str(), it.price), ("Logitech webcam", None));
        assert_eq!(read("Logitech webcam $25").item.title, "Logitech webcam");
        assert_eq!(read("Free\nLogitech webcam").item.price, Some(0.0));
    }

    #[test]
    fn other_dollar_amounts_are_not_the_price() {
        assert_eq!(read("Webcam\n$5.99 shipping\n$20").item.price, Some(20.0));
        assert_eq!(read("Webcam\n$5.99 shipping\n$20").item.shipping, None, "above the price, outside the listing");
        assert_eq!(read("Webcam\n$20\n$5.99 shipping").item.shipping, Some(5.99));
        assert_eq!(read("Webcam\n$10/month").item.price, None);
        assert_eq!(read("Webcam\nPaid $120 for it new").item.price, None, "what they paid isn't the asking price");
        assert_eq!(read("Webcam\n$1.2k").item.price, None);
        assert_eq!(read("Webcam\nCA$20").item.price, None);
    }

    #[test]
    fn descriptions_dont_become_guesses() {
        // The cable in the box and the drives they used aren't the device's port or bay size.
        let it = read("Hard drive enclosure\n$20\nComes with a USB-C cable. I ran two 2.5 inch SSDs in it").item;
        assert_eq!((it.connection, it.bay_size), (None, None));
        let it = read("Desktop memory\n$20\nMoved to DDR5 so selling my DDR4").item;
        assert_eq!(it.memory_type, None);
        assert_eq!(read("Webcam\n$20\nFor parts or repair").item.condition.as_deref(), Some("for-parts"));
        assert!(read("Webcam\n$20\nIt doesn\u{2019}t turn on").notes.iter().any(|n| n.contains("doesn't turn on")));
    }

    #[test]
    fn bad_pastes_get_a_message() {
        assert!(to_item(" \n\n", "", TODAY).is_err());
        assert!(to_item("Message\nSave\n$20", "", TODAY).unwrap_err().contains("No title"));
        assert!(to_item(&"x".repeat(MAX_CHARS + 1), "", TODAY).unwrap_err().contains("more text than one listing"));
        // Odd characters around the cut points mustn't panic.
        for t in ["é$", "$", "–$5", "İ comes with İ", "Webcam\n$20\nİİ missing ß", "a\t\t:\n:\t$"] {
            let _ = to_item(t, "", TODAY);
        }
    }

    #[test]
    fn the_link_decides_the_marketplace() {
        assert_eq!(private_seller("https://www.facebook.com/marketplace/item/1/", ""), Some("a private seller on Facebook"));
        assert_eq!(private_seller("https://facebook.com.example.net/x", ""), None);
        assert_eq!(private_seller("https://www.bestbuy.com/x", "sold on offerup too"), None);
        let e = read("Webcam\n$20\nhttps://springfield.craigslist.org/x/1.html");
        assert_eq!(e.item.url.as_deref(), Some("https://springfield.craigslist.org/x/1.html"));
        assert_eq!(e.item.seller.as_deref(), Some("a private seller on Craigslist"));
    }
}
