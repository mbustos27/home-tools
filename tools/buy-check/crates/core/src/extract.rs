//! Turns what the browser extension read off a product page into an item for the
//! checks. The extension sends only product facts (title, price, spec table, bullet
//! points, box contents, variations); this module decides what they mean.
//!
//! It reads conservatively: a fact it can't pin down stays unknown and the check
//! asks about it. Every inference is listed in `notes`, so the panel can show what
//! was read and from where.

use crate::model::{Item, Revision, RevisionDetail};
use serde::{Deserialize, Serialize};

/// Raw facts from one product page.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PageFacts {
    /// `amazon`, `ebay` or `other`.
    #[serde(default)]
    pub site: String,
    pub url: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub price: Option<String>,
    /// e.g. "FREE delivery", "$5.99 delivery", "Free shipping".
    #[serde(default)]
    pub shipping: Option<String>,
    /// Just the date part, e.g. "Tuesday, October 28" or "Oct 28 - Nov 2".
    #[serde(default)]
    pub delivery: Option<String>,
    #[serde(default)]
    pub seller: Option<String>,
    #[serde(default)]
    pub ships_from: Option<String>,
    #[serde(default)]
    pub condition: Option<String>,
    #[serde(default)]
    pub returns: Option<String>,
    #[serde(default)]
    pub auction: bool,
    /// Spec table rows (label, value).
    #[serde(default)]
    pub specs: Vec<(String, String)>,
    #[serde(default)]
    pub bullets: Vec<String>,
    /// "What's in the box" lines, when the page has that section.
    #[serde(default)]
    pub in_box: Vec<String>,
    /// What the variation picker chooses between: "Style", "Model", "Color", "Size".
    #[serde(default)]
    pub variation_kind: Option<String>,
    #[serde(default)]
    pub variations: Vec<String>,
    #[serde(default)]
    pub selected_variation: Option<String>,
    /// The page's schema.org Product block, if it has one.
    #[serde(default)]
    pub json_ld: Option<serde_json::Value>,
}

const NL: &str = "\n";
const MAX_TEXT: usize = 2_000;
const MAX_LIST: usize = 300;

impl PageFacts {
    /// Bounds on what a page can send.
    pub fn validate(&self) -> Result<(), String> {
        let lists = [self.specs.len(), self.bullets.len(), self.in_box.len(), self.variations.len()];
        if lists.iter().any(|n| *n > MAX_LIST) {
            return Err("the page sent too many rows".into());
        }
        let long = |s: &Option<String>| s.as_ref().is_some_and(|t| t.len() > MAX_TEXT);
        let fields = [&self.title, &self.price, &self.shipping, &self.delivery, &self.seller, &self.ships_from, &self.condition, &self.returns];
        if fields.iter().any(|f| long(f))
            || self.url.len() > MAX_TEXT
            || self.bullets.iter().chain(&self.in_box).chain(&self.variations).any(|t| t.len() > MAX_TEXT)
            || self.specs.iter().any(|(k, v)| k.len() > MAX_TEXT || v.len() > MAX_TEXT)
        {
            return Err("the page sent text that's too long".into());
        }
        if self.json_ld.as_ref().is_some_and(|v| v.to_string().len() > 20_000) {
            return Err("the page's product data is too large".into());
        }
        Ok(())
    }
}

/// The item plus a plain list of what was read and how.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Extracted {
    pub item: Item,
    pub notes: Vec<String>,
}

fn clean(s: &Option<String>) -> Option<String> {
    s.as_ref().map(|t| t.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|t| !t.is_empty())
}

/// "$1,106.19" → 1106.19. Only US dollars.
pub fn money(text: &str) -> Option<f64> {
    let t = text.trim();
    let i = t.find('$')?;
    if t[..i].contains(|c: char| c.is_ascii_alphabetic()) && !t[..i].trim_end().ends_with("US") {
        return None; // "C$", "AU$"
    }
    let num: String = t[i + 1..].chars().take_while(|c| c.is_ascii_digit() || *c == '.' || *c == ',').filter(|c| *c != ',').collect();
    num.parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0)
}

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
const FULL_MONTHS: [&str; 12] = [
    "january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november", "december",
];

/// The latest date in text like "Tuesday, October 28" or "Oct 28 - Nov 2" or
/// "Oct 28 - 31", as YYYY-MM-DD. The year is the next time that date comes round.
pub fn delivery_date(text: &str, today: &str) -> Option<String> {
    let (ty, tm, td) = (today[0..4].parse::<i32>().ok()?, today[5..7].parse::<u32>().ok()?, today[8..10].parse::<u32>().ok()?);
    let words: Vec<String> = text
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    let mut found: Vec<(u32, u32)> = Vec::new();
    let mut month: Option<u32> = None;
    for w in &words {
        // Exact month words only, so "Decatur" or "Augusta" never read as months.
        if let Some(m) = MONTHS.iter().position(|m| w == m).or_else(|| FULL_MONTHS.iter().position(|m| w == m)).or((w == "sept").then_some(8)) {
            month = Some(m as u32 + 1);
        } else if let (Some(m), Ok(d)) = (month, w.parse::<u32>()) {
            if (1..=31).contains(&d) {
                found.push((m, d));
            }
        }
    }
    let (m, d) = found.into_iter().map(|(m, d)| {
        let y = if (m, d) < (tm, td) { ty + 1 } else { ty };
        (y, m, d)
    }).max().map(|(y, m, d)| ((y, m), d)).map(|((y, m), d)| (y * 100 + m as i32, d))?;
    let s = format!("{:04}-{:02}-{:02}", m / 100, m % 100, d);
    crate::date::is_valid(&s).then_some(s)
}

pub(crate) fn has_word(hay: &str, word: &str) -> bool {
    hay.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == word)
}

fn category(title: &str) -> Option<&'static str> {
    let t = title.to_ascii_lowercase().replace('&', " and ").split_whitespace().collect::<Vec<_>>().join(" ");
    let any = |list: &[&str]| list.iter().any(|w| t.contains(w));
    let word = |w: &str| has_word(&t, w);

    // Whole computers ("Gaming Laptop … 16GB DDR5, RTX 4060, backlit keyboard")
    // aren't gear for one. Parts and peripherals *for* a laptop or PC are, and
    // those say so: "laptop memory", "for laptop", "for PC/laptops".
    let for_a_computer = any(&[
        "for laptop", "for desktop", "for pc", "for notebook", "for computer", "laptop memory", "desktop memory",
        "notebook memory", "desktop ram", "laptop ram", "sodimm", "so-dimm", "laptop and desktop", "desktop and laptop", "pc/laptop", "laptop compatible",
    ]);
    let computer = any(&["laptop", "notebook", "desktop", "computer", "chromebook", "macbook", "mini pc", "gaming pc", "all-in-one", "workstation"]);
    // A computer listing also names its storage, processor, graphics or screen;
    // "Team 32GB DDR5 Desktop" (memory) doesn't.
    let computer_signs = any(&["ssd", "hard drive", "intel", "ryzen", "core i", "rtx", "geforce", "radeon", "fhd", "display", "touchscreen", "windows 11", "inch", "\""]);
    if computer && computer_signs && !for_a_computer {
        return None;
    }
    // "16GB DDR5 RAM, 512GB SSD" is a computer's spec line even without the word "laptop".
    if (word("ram") || word("ddr4") || word("ddr5")) && (word("ssd") || t.contains("hard drive")) && !for_a_computer {
        return None;
    }

    // Expansion cards (SATA/USB/RAID controllers) mention drives and PCIe but are neither.
    if any(&["controller card", "expansion card", "pcie card", "adapter card", "raid card", "host bus adapter"]) {
        return None;
    }
    // Graphics cards first ("GDDR5" isn't DDR5 RAM), but not their accessories.
    let gpu_accessory = any(&["riser", "bracket", "holder", "support", "sag", "cable", "mount", "stand", "cooler", "fan", "backplate", "waterblock", "water block"]);
    if !gpu_accessory && (any(&["graphics card", "video card"]) || any(&["geforce rtx", "geforce gtx", "radeon rx", "intel arc"])) {
        return Some("gpu");
    }
    // Memory: a whole word "ddr4"/"ddr5" ("gddr5" and "lpddr5" are other things),
    // or "memory" sold for a desktop or laptop. Not boards, coolers or storage.
    let not_ram = any(&[
        "motherboard", "mainboard", "cooler", "heatsink", "heat sink", "fan", "flash", "micro sd", "microsd", "sd card", "usb drive",
        "thumb drive", "ssd", "tester", "slot cover",
    ]);
    let ddr = word("ddr4") || word("ddr5");
    if !not_ram && (ddr || (t.contains("memory") && (any(&["desktop", "dimm", "laptop", "notebook"]) || word("ram")))) {
        return Some("ram");
    }

    let drive = t.contains("hard drive") || word("hdd") || word("ssd") || word("sata") || word("nvme");
    let holds_drives = t.contains("enclosure")
        || t.contains("diskstation")
        || (drive && (t.contains("bay") || t.contains("dock") || t.contains("adapter") || t.contains(" to usb") || (t.contains("caddy") && !t.contains("bracket"))));
    // Drive docks and enclosures before hubs: a "2-Bay Docking Station with USB Hub" is a drive dock.
    if holds_drives {
        return Some(if t.contains("dock") && !t.contains("enclosure") { "drive-dock" } else { "drive-enclosure" });
    }

    // Peripherals, before monitors and cables so "USB-C hub" or "keyboard with cable" land here.
    if word("keyboard") && !any(&["piano", "keyboard tray", "keyboard cover", "keyboard case", "keycap", "keyboard skin", "keyboard stand", "keyboard protector"]) {
        return Some("keyboard");
    }
    if word("mouse") && !any(&["mouse pad", "mousepad", "mouse mat", "jiggler", "bungee", "mouse trap"]) {
        return Some("mouse");
    }
    if t.contains("webcam") || t.contains("web camera") {
        return Some("webcam");
    }
    if word("headset") || t.contains("headphones") {
        return Some("headset");
    }
    if (t.contains("usb hub") || (word("hub") && t.contains("usb"))) && !t.contains("dock") {
        return Some("usb-hub");
    }
    let controller_accessory = any(&["charging", "charger", "stand", "card", "skin", "grip", "thumb", "case", "dock"]);
    if !controller_accessory
        && (word("gamepad") || (word("controller") && (["xbox", "switch", "playstation", "ps5", "ps4", "gaming", "game"].iter().any(|w| t.contains(w)) || word("pc") || word("wireless"))))
    {
        return Some("game-controller");
    }

    let monitor_accessory = ["arm", "stand", "mount", "light", "riser", "cable", "bracket", "dock", "hub", "switch", "kvm"].iter().any(|w| word(w))
        || t.contains("dual monitor")
        || t.contains("for monitor");
    Some(if drive {
        // A drive whose title says "NAS" (WD Red, IronWolf) is still a drive.
        let portable = t.contains("portable") || t.contains("external");
        if !portable && (t.contains("m.2") || word("nvme") || t.contains("pcie")) {
            "m2-ssd"
        } else if portable && word("ssd") {
            "external-ssd"
        } else if portable && (t.contains("hard drive") || word("hdd")) {
            "external-hdd"
        } else {
            "internal-drive"
        }
    } else if word("nas") {
        "nas"
    } else if t.contains("monitor") && !monitor_accessory {
        "monitor"
    } else if t.contains("printer") {
        "printer"
    } else if t.contains("scanner") {
        "scanner"
    } else if t.contains("bracket") || t.contains("mounting adapter") || t.contains("caddy") {
        "bracket"
    } else if t.contains("cable") {
        "cable"
    } else {
        return None;
    })
}

/// Words of a text, lowercase, split on anything but letters, digits and dots
/// ("usb-c" → ["usb", "c"], "2.5gbps" stays one word).
pub(crate) fn words(text: &str) -> Vec<String> {
    text.to_ascii_lowercase()
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '.'))
        .map(|w| w.trim_matches('.').to_string())
        .filter(|w| !w.is_empty())
        .collect()
}

/// Whether a drive size ("2.5" or "3.5") is mentioned *as a drive size*: followed
/// by an inch mark or word, and not part of a larger number ("12.5", "3.5mm",
/// "3.5 ounces", "2.5GbE").
pub(crate) fn mentions_size(text: &str, size: &str) -> bool {
    let t = text.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = t[from..].find(size).map(|i| i + from) {
        from = i + size.len();
        let before = t[..i].chars().last();
        if before.is_some_and(|c| c.is_ascii_digit() || c == '.') {
            continue;
        }
        let after = t[i + size.len()..].trim_start_matches([' ', '-']);
        let inch = ["\"", "''", "\u{201d}", "\u{2033}", "inch", "in.", "-in", "in "].iter().any(|u| after.starts_with(u))
            || after == "in"
            || (after.starts_with("in") && !after[2..].starts_with(|c: char| c.is_ascii_alphabetic()));
        // A "/" lists both sizes: "2.5/3.5 inch".
        let listed = after.starts_with('/') || t[..i].ends_with('/');
        if inch || listed {
            return true;
        }
    }
    false
}

/// The port the device plugs into on the computer. Reads only the title and the
/// interface rows of the spec table: free text ("compatible with Thunderbolt",
/// "comes with USB cable", "2.5Gbps Ethernet") would mislead it.
pub(crate) fn connection(text: &str) -> Option<String> {
    let w = words(text);
    let at = |i: usize| w.get(i).map(String::as_str).unwrap_or("");
    let pair = |a: &str, b: &str| (0..w.len()).any(|i| at(i) == a && at(i + 1) == b);
    let one = |a: &str| w.iter().any(|x| x == a);

    // "Compatible with Thunderbolt 3 and Thunderbolt 4" describes the host, not this device.
    let claimed = |i: usize| (i.saturating_sub(6)..i).any(|j| ["compatible", "with", "supports", "works"].contains(&at(j)));
    let thunderbolt = (0..w.len()).any(|i| at(i) == "thunderbolt" && !claimed(i));
    if thunderbolt {
        return Some("thunderbolt-4".into());
    }
    if one("usb4") || pair("usb", "4") {
        return Some("usb-c-40gbps".into());
    }
    let c = one("usbc") || one("type.c") || pair("usb", "c") || pair("type", "c");
    let a = one("usba") || pair("usb", "a") || pair("type", "a");
    if !(c || a || one("usb")) {
        return None;
    }
    // A speed that belongs to a network port doesn't count.
    let net = |i: usize| ["ethernet", "lan", "gbe", "network", "rj45"].contains(&at(i + 1)) || ["ethernet", "lan", "gbe", "network", "rj45"].contains(&at(i + 2));
    let speed_at = |n: &str| (0..w.len()).any(|i| (at(i) == format!("{n}gbps") || (at(i) == n && at(i + 1) == "gbps")) && !net(i));
    let gen = |g: &str| one(&format!("gen{g}")) || pair("gen", g);
    let speed = if speed_at("40") {
        "40gbps"
    } else if speed_at("20") || gen("2x2") {
        "20gbps"
    } else if speed_at("10") || gen("2") {
        "10gbps"
    } else if speed_at("5") || gen("1") || (one("3.0") && one("usb")) {
        "5gbps"
    } else {
        ""
    };
    // Without a stated connector type it stays unknown: many "USB 3.2" devices are
    // USB-C, many are USB-A, and guessing would give a false blocker.
    let kind = if c { "usb-c" } else if a { "usb-a" } else { return None };
    Some(if speed.is_empty() { kind.to_string() } else { format!("{kind}-{speed}") })
}

/// "4-Bay", "4 Bay", "4bay" in the title.
pub(crate) fn bays(title: &str) -> Option<u32> {
    let t = title.to_ascii_lowercase();
    let idx = t.find("bay")?;
    let before = t[..idx].trim_end().trim_end_matches('-').trim_end();
    let digits: String = before.chars().rev().take_while(|c| c.is_ascii_digit()).collect::<Vec<_>>().into_iter().rev().collect();
    digits.parse().ok().filter(|n| (1..=24).contains(n))
}

/// Memory kit size from text like "32GB (2x16GB)", "2 x 16GB" or "16GB x 2".
pub(crate) fn memory_kit(text: &str) -> Option<(u32, u32)> {
    // Word by word, so "CL30 2x16GB" can't run together into "302x16".
    let w = words(text);
    let gb = |s: &str| s.strip_suffix("gb").and_then(|n| n.parse::<u32>().ok());
    let count = |s: &str| s.parse::<u32>().ok().filter(|n| (1..=8).contains(n));
    let ok = |n: u32, size: u32| (1..=8).contains(&n) && (2..=256).contains(&size);
    for (i, x) in w.iter().enumerate() {
        let next = w.get(i + 1).map(String::as_str).unwrap_or("");
        let after = w.get(i + 2).map(String::as_str).unwrap_or("");
        // "2x16gb"
        if let Some((a, b)) = x.split_once('x') {
            if let (Some(n), Some(size)) = (count(a), gb(b)) {
                if ok(n, size) {
                    return Some((n, size));
                }
            }
            // "16gbx2"
            if let (Some(size), Some(n)) = (gb(a), count(b)) {
                if ok(n, size) {
                    return Some((n, size));
                }
            }
        }
        // "2 x 16gb" / "2x 16gb"
        if let (Some(n), Some(size)) = (count(x.trim_end_matches('x')), gb(if x.ends_with('x') { next } else if next == "x" { after } else { "" })) {
            if ok(n, size) {
                return Some((n, size));
            }
        }
        // "16gb x 2"
        if let (Some(size), true, Some(n)) = (gb(x), next == "x", count(after)) {
            if ok(n, size) {
                return Some((n, size));
            }
        }
    }
    // "32GB" alone could be one stick or a kit: say nothing rather than guess.
    None
}

/// Rated memory speed: "DDR5-6000", "6000MHz", "6000 MT/s".
pub(crate) fn memory_speed(w: &[String]) -> Option<u32> {
    let num = |s: &str| s.parse::<u32>().ok().filter(|n| (1600..=10_000).contains(n));
    for (i, x) in w.iter().enumerate() {
        let next = w.get(i + 1).map(String::as_str).unwrap_or("");
        if let Some(n) = x.strip_suffix("mhz").or_else(|| x.strip_suffix("mt")).and_then(num) {
            return Some(n);
        }
        if (next == "mhz" || next == "mt") && num(x).is_some() {
            return num(x);
        }
        if (x == "ddr5" || x == "ddr4") && num(next).is_some() {
            return num(next);
        }
    }
    None
}

/// PCIe generation from words like "gen4", "Gen 5", "PCIe 4.0", "PCIe5".
fn pcie_gen(w: &[String]) -> Option<u8> {
    // "4x4" (generation 4, four lanes) → 4.
    let g = |s: &str| match s.split('x').next().unwrap_or("").trim_end_matches(".0") {
        "3" => Some(3),
        "4" => Some(4),
        "5" => Some(5),
        _ => None,
    };
    for (i, x) in w.iter().enumerate() {
        let next = w.get(i + 1).map(String::as_str).unwrap_or("");
        let after_next = w.get(i + 2).map(String::as_str).unwrap_or("");
        let found = x
            .strip_prefix("gen")
            .and_then(g)
            .or_else(|| x.strip_prefix("pcie").and_then(g))
            .or_else(|| if x == "gen" || x == "pcie" { g(next) } else { None })
            .or_else(|| if x == "pcie" && next == "gen" { g(after_next) } else { None });
        if found.is_some() {
            return found;
        }
    }
    None
}

/// "750W", "750 W", "750 watts".
fn watts(w: &[String]) -> Option<u32> {
    let num = |s: &str| s.parse::<u32>().ok().filter(|n| (200..=2000).contains(n));
    w.iter().enumerate().find_map(|(i, x)| {
        let next = w.get(i + 1).map(String::as_str).unwrap_or("");
        x.strip_suffix('w').and_then(num).or_else(|| if matches!(next, "w" | "watts" | "watt") { num(x) } else { None })
    })
}

/// "305mm", "305 mm".
fn millimetres(w: &[String]) -> Option<u32> {
    let num = |s: &str| s.parse::<f64>().ok().filter(|n| (100.0..=500.0).contains(n)).map(|n| n.round() as u32);
    w.iter().enumerate().find_map(|(i, x)| {
        x.strip_suffix("mm").and_then(num).or_else(|| if w.get(i + 1).map(String::as_str) == Some("mm") { num(x) } else { None })
    })
}

/// Pieces of "X, Y and Z" lists.
fn split_list(s: &str) -> Vec<String> {
    s.split([',', ';', '\n', '•'])
        .flat_map(|p| p.split(" + "))
        .map(|p| p.trim().trim_start_matches("and ").trim_matches(|c: char| c == '.' || c == '*').trim().to_string())
        .filter(|p| !p.is_empty() && p.len() < 120)
        .collect()
}

/// Turns page facts into an item. `today` is YYYY-MM-DD.
pub fn to_item(f: &PageFacts, today: &str) -> Extracted {
    let mut notes = Vec::new();
    let ld = f.json_ld.as_ref();
    let ld_str = |key: &str| ld.and_then(|v| v.get(key)).and_then(|v| v.as_str()).map(str::to_string);
    let offer = ld.and_then(|v| v.get("offers")).map(|o| if o.is_array() { o[0].clone() } else { o.clone() });

    let title = clean(&f.title).or_else(|| ld_str("name")).unwrap_or_else(|| "(untitled product)".into());
    let cleaned = crate::links::clean(&f.url).ok();
    let mut item = Item {
        title: title.clone(),
        url: cleaned.as_ref().map(|c| c.url.clone()),
        asin: cleaned.as_ref().and_then(|c| c.asin.clone()),
        ..Default::default()
    };

    // Price and shipping
    item.price = clean(&f.price).as_deref().and_then(money).or_else(|| {
        let o = offer.as_ref()?;
        let cur = o.get("priceCurrency").and_then(|c| c.as_str()).unwrap_or("USD");
        if cur != "USD" {
            return None;
        }
        match o.get("price")? {
            serde_json::Value::String(s) => s.parse().ok(),
            serde_json::Value::Number(n) => n.as_f64(),
            _ => None,
        }
    });
    if let Some(s) = clean(&f.shipping) {
        let l = s.to_ascii_lowercase();
        item.shipping = if l.contains("free") { Some(0.0) } else { money(&s) };
    }

    // Seller, condition, returns, delivery
    item.seller = clean(&f.seller).or_else(|| {
        offer.as_ref().and_then(|o| o.get("seller")).and_then(|s| s.get("name")).and_then(|n| n.as_str()).map(str::to_string)
    });
    item.ships_from = clean(&f.ships_from);
    let cond_text = clean(&f.condition).or_else(|| {
        offer.as_ref().and_then(|o| o.get("itemCondition")).and_then(|c| c.as_str()).map(|c| c.rsplit('/').next().unwrap_or(c).to_string())
    });
    item.condition = match cond_text.as_deref().map(str::to_ascii_lowercase) {
        Some(c) if c.contains("parts") => Some("for-parts".into()),
        Some(c) if c.contains("open box") => Some("open-box".into()),
        Some(c) if c.contains("refurb") || c.contains("renewed") => Some("renewed".into()),
        Some(c) if c.contains("unused") || c.contains("brand new") => Some("new".into()),
        Some(c) if c.contains("used") || c.contains("pre-owned") || c.contains("defect") => Some("used".into()),
        Some(c) if c.contains("new") => Some("new".into()),
        Some(_) => None,
        None if title.to_ascii_lowercase().contains("(renewed") => Some("renewed".into()),
        None if f.site == "amazon" => {
            notes.push("Condition: new (Amazon's main offer; the page didn't show a used-only offer).".into());
            Some("new".into())
        }
        None => None,
    };
    if let Some(r) = clean(&f.returns).map(|r| r.to_ascii_lowercase()) {
        item.returns_accepted = if r.contains("no returns") || r.contains("non-returnable") || r.contains("not returnable") {
            Some(false)
        } else if r.contains("return") {
            Some(true)
        } else {
            None
        };
    }
    item.delivery_date = clean(&f.delivery).and_then(|d| delivery_date(&d, today));
    if f.auction {
        item.auction = Some(true);
    }

    // Model
    let spec = |names: &[&str]| {
        f.specs
            .iter()
            .find(|(k, _)| names.iter().any(|n| k.trim().trim_end_matches(':').eq_ignore_ascii_case(n)))
            .map(|(_, v)| v.trim().trim_start_matches('\u{200e}').trim().to_string())
            .filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case("does not apply"))
    };
    item.model = spec(&["Item model number", "Model Number", "Model", "MPN", "Manufacturer Part Number", "Mfr Part Number", "Part Number"])
        .or_else(|| ld_str("mpn"))
        .or_else(|| ld_str("model"));

    // What it is
    // Where facts about what it is and how it connects can come from: the title
    // and the labelled spec rows. Bullet points are marketing text full of other
    // numbers and "compatible with" claims, so they're only used for the box contents.
    let spec_rows = |labels: &[&str]| -> String {
        f.specs
            .iter()
            .filter(|(k, _)| {
                let k = k.to_ascii_lowercase();
                labels.iter().any(|l| k.contains(l))
            })
            .map(|(_, v)| v.as_str())
            .collect::<Vec<_>>()
            .join(NL)
    };
    let size_text = [title.as_str(), &spec_rows(&["form factor", "drive size", "compatible devices", "hard disk interface", "supported drive", "bay"])].join(NL);
    let iface_text = [
        title.as_str(),
        &spec_rows(&["hardware interface", "connectivity technology", "interface", "connector", "connection", "data transfer rate", "port"]),
    ]
    .join(NL);
    let lower_title_iface = [size_text.to_ascii_lowercase(), iface_text.to_ascii_lowercase()].join(NL);
    item.category = category(&title).map(str::to_string);
    if let Some(c) = &item.category {
        notes.push(format!("Category: {c} (from the title)."));
    }

    let is_bay_thing = matches!(item.category.as_deref(), Some("drive-enclosure" | "drive-dock" | "nas"));
    if is_bay_thing {
        item.bays = bays(&title);
        let says35 = mentions_size(&size_text, "3.5");
        let says25 = mentions_size(&size_text, "2.5");
        let m2 = lower_title_iface.contains("m.2") && !says35 && !says25;
        if !m2 {
            item.bay_size = match (says35, says25) {
                (true, true) => {
                    notes.push("Bays: the listing mentions both 2.5\" and 3.5\" drives; treated as 3.5\" bays, so 2.5\" drives need brackets unless they're included.".into());
                    Some("3.5".into())
                }
                (true, false) => Some("3.5".into()),
                (false, true) => Some("2.5".into()),
                _ => None,
            };
        }
        item.bay_interface = if has_word(&lower_title_iface, "nvme") || m2 {
            Some("nvme".into())
        } else if has_word(&lower_title_iface, "sata") {
            Some("sata".into())
        } else {
            None
        };
        if let Some(b) = item.bays {
            notes.push(format!(
                "{b} bay{}{}{}.",
                if b == 1 { "" } else { "s" },
                item.bay_size.as_deref().map(|s| format!(", {s}\"")).unwrap_or_default(),
                item.bay_interface.as_deref().map(|s| format!(", {}", s.to_uppercase())).unwrap_or_default()
            ));
        }
    }
    if item.category.as_deref() != Some("monitor") {
        item.connection = connection(&iface_text);
        if let Some(c) = &item.connection {
            notes.push(format!("Connects by {c} (from the title and interface specs)."));
        }
    }

    // Parts that go inside the PC, and wireless peripherals.
    let lower_title = title.to_ascii_lowercase();
    match item.category.as_deref() {
        Some("ram") => {
            item.connection = None;
            let text = [lower_title.clone(), spec_rows(&["memory", "ram", "technology", "speed", "capacity", "size"]).to_ascii_lowercase()].join(NL);
            item.memory_type = if text.contains("ddr5") { Some("ddr5".into()) } else if text.contains("ddr4") { Some("ddr4".into()) } else { None };
            // "for Desktop and Laptop" says nothing about the stick's shape.
            let says_laptop = ["laptop", "notebook"].iter().any(|w| lower_title.contains(w));
            let says_desktop = lower_title.contains("desktop") || lower_title.contains("udimm");
            item.memory_form = if lower_title.contains("sodimm") || lower_title.contains("so-dimm") || (says_laptop && !says_desktop) {
                Some("so-dimm".into())
            } else if says_desktop && !says_laptop || (lower_title.contains("dimm") && !says_laptop) {
                Some("dimm".into())
            } else {
                None
            };
            if let Some((n, gb)) = memory_kit(&text) {
                item.modules = Some(n);
                item.module_gb = Some(gb);
            }
            item.speed_mts = memory_speed(&words(&text));
            notes.push(format!(
                "Memory: {}{}{}{}.",
                item.memory_type.as_deref().map(str::to_uppercase).unwrap_or_else(|| "type not stated".into()),
                item.memory_form.as_deref().map(|f| format!(" {f}")).unwrap_or_default(),
                match (item.modules, item.module_gb) {
                    (Some(n), Some(gb)) => format!(", {n} × {gb} GB"),
                    _ => ", kit size not stated".into(),
                },
                item.speed_mts.map(|s| format!(", {s} MT/s")).unwrap_or_default()
            ));
        }
        Some("m2-ssd") => {
            item.connection = None;
            let w = words(&[title.as_str(), &spec_rows(&["form factor", "interface", "hardware", "connectivity"])].join(NL));
            item.m2_length = w.iter().find_map(|x| x.parse::<u32>().ok().filter(|n| [2230, 2242, 2260, 2280, 22110].contains(n)));
            item.pcie_gen = pcie_gen(&w);
            item.bay_interface = if w.iter().any(|x| x == "nvme") || item.pcie_gen.is_some() {
                Some("nvme".into())
            } else if w.iter().any(|x| x == "sata") {
                Some("sata".into())
            } else {
                None
            };
            notes.push(format!(
                "M.2 drive: {}{}{}.",
                item.m2_length.map(|l| l.to_string()).unwrap_or_else(|| "length not stated".into()),
                item.bay_interface.as_deref().map(|i| format!(", {}", i.to_uppercase())).unwrap_or_default(),
                item.pcie_gen.map(|g| format!(", PCIe {g}")).unwrap_or_default()
            ));
        }
        Some("gpu") => {
            item.connection = None;
            item.pcie_gen = pcie_gen(&words(&[title.as_str(), &spec_rows(&["interface", "bus", "hardware"])].join(NL)));
            item.psu_watts = watts(&words(&spec_rows(&["power supply", "psu", "system power"]))).or_else(|| {
                f.bullets.iter().find_map(|b| {
                    let l = b.to_ascii_lowercase();
                    let i = l.find("recommended")?;
                    let tail: String = l[i..].chars().take(90).collect();
                    if tail.contains("psu") || tail.contains("power supply") {
                        watts(&words(&tail))
                    } else {
                        None
                    }
                })
            });
            item.length_mm = f
                .specs
                .iter()
                .filter(|(k, _)| {
                    let k = k.to_ascii_lowercase();
                    k.contains("card length") || k.trim() == "length"
                })
                .find_map(|(_, v)| millimetres(&words(v)));
            notes.push(format!(
                "Graphics card{}{}{}.",
                item.pcie_gen.map(|g| format!(", PCIe {g}")).unwrap_or_default(),
                item.psu_watts.map(|w| format!(", {w} W power supply recommended")).unwrap_or_default(),
                item.length_mm.map(|l| format!(", {l} mm long")).unwrap_or_default()
            ));
        }
        Some(c) if crate::parts::PERIPHERALS.contains(&c) => {
            let bt = lower_title.contains("bluetooth");
            let rf = ["2.4g", "2.4 g", "receiver", "dongle", "lightspeed"].iter().any(|w| lower_title.contains(w));
            let multi = ["tri-mode", "tri mode", "dual mode", "dual-mode", "multi-device"].iter().any(|w| lower_title.contains(w));
            let wired_only = has_word(&lower_title, "wired") && !lower_title.contains("wireless") && !bt;
            item.wireless = if wired_only {
                None
            } else if bt && (rf || multi) {
                Some("both".into())
            } else if bt {
                Some("bluetooth".into())
            } else if rf {
                Some("receiver".into())
            } else {
                None
            };
            if let Some(w) = &item.wireless {
                item.connection = None;
                notes.push(format!("Wireless: {w} (from the title)."));
            }
        }
        _ => {}
    }
    if item.connection.is_none() {
        notes.retain(|n| !n.starts_with("Connects by"));
    }

    // What's in the box
    // Amazon sometimes puts the whole box list in one line: "1x Enclosure -1 x USB-C Cable -1 x …".
    let mut includes: Vec<String> = f
        .in_box
        .iter()
        .flat_map(|s| s.split(" -"))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    for b in &f.bullets {
        let l = b.to_ascii_lowercase();
        for key in ["package includes", "package contents", "what's in the box", "in the box", "package include"] {
            if let Some(i) = l.find(key) {
                if let Some(colon) = b[i..].find(':') {
                    includes.extend(split_list(&b[i + colon + 1..]));
                }
                break;
            }
        }
        // "Hard drives are not included", "(brackets not included)"
        // Sentences end at ". " (not at the dot in "2.5").
        for sentence in b.split(". ").flat_map(|s| s.split(';')) {
            let s = sentence.to_ascii_lowercase();
            if let Some(i) = s.find("not included") {
                // "Note: … brackets are required(Not included)" → "… brackets".
                let mut what = s[..i].rsplit(':').next().unwrap_or("").trim().trim_end_matches(['(', ' ', ',', '-']).to_string();
                for tail in [" are required", " required", " are", " is", " sold separately"] {
                    if let Some(t) = what.strip_suffix(tail) {
                        what = t.trim_end().to_string();
                    }
                }
                let what = what.trim();
                let words: Vec<&str> = what.split_whitespace().rev().take(6).collect::<Vec<_>>().into_iter().rev().collect();
                if !words.is_empty() {
                    item.not_included.push(words.join(" "));
                }
            }
        }
    }
    includes.dedup();
    if !includes.is_empty() {
        notes.push(format!("In the box: {}.", includes.join(", ")));
    }
    item.includes = includes;
    if !item.not_included.is_empty() {
        notes.push(format!("Not included: {}.", item.not_included.join(", ")));
    }
    let box_lower = item.includes.join(NL).to_ascii_lowercase();
    let bus_powered = {
        let all = [lower_title_iface.clone(), f.bullets.join(NL).to_ascii_lowercase()].join(NL);
        all.contains("bus-powered") || all.contains("bus powered")
    };
    item.power = if box_lower.contains("power adapter") || box_lower.contains("power supply") || box_lower.contains("ac adapter") {
        Some("included".into())
    } else if item.not_included.iter().any(|n| n.contains("power")) {
        Some("not-included".into())
    } else if bus_powered {
        Some("bus".into())
    } else {
        None
    };

    // Variations that are models or versions (not colours or sizes) are revisions.
    let kind = f.variation_kind.as_deref().unwrap_or("").to_ascii_lowercase();
    let model_like = ["style", "model", "version", "configuration", "edition", "pattern"].iter().any(|k| kind.contains(k));
    if model_like && f.variations.len() >= 2 {
        item.revisions = f
            .variations
            .iter()
            .map(|v| {
                let v = v.trim().to_string();
                match max_tb(&v) {
                    Some(tb) => Revision::Detail(RevisionDetail { model: v, max_drive_tb: Some(tb), notes: None }),
                    None => Revision::Name(v),
                }
            })
            .collect();
        item.revision = clean(&f.selected_variation);
        notes.push(format!(
            "Sold in {} versions ({}){}.",
            f.variations.len(),
            f.variations.join(", "),
            item.revision.as_deref().map(|r| format!("; this page shows {r}")).unwrap_or_default()
        ));
    }

    Extracted { item, notes }
}

/// "4x22TB" / "4 x 22 TB" / "max 22TB" / "22TB per drive" → 22. A bare total
/// ("88TB") isn't a per-drive limit.
fn max_tb(s: &str) -> Option<f64> {
    let t = s.to_ascii_lowercase().replace(' ', "");
    let mut from = 0;
    while let Some(i) = t[from..].find("tb").map(|i| i + from) {
        from = i + 2;
        let before = &t[..i];
        let digits: String = before.chars().rev().take_while(|c| c.is_ascii_digit()).collect::<Vec<_>>().into_iter().rev().collect();
        let Ok(n) = digits.parse::<f64>() else { continue };
        let rest = &before[..before.len() - digits.len()];
        let after = &t[i + 2..];
        if rest.ends_with('x') || rest.ends_with("max") || after.starts_with("perdrive") || after.starts_with("perbay") || after.starts_with("/drive") {
            return Some(n);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dockmate() -> PageFacts {
        PageFacts {
            site: "amazon".into(),
            url: "https://www.amazon.com/DOCKMATE-Enclosure/dp/B0EXAMPL01/ref=sr_1_3?tag=x-20".into(),
            title: Some("DOCKMATE 4-Bay Hard Drive Enclosure, 10Gbps USB-C to SATA for 2.5/3.5 inch HDD SSD, RAID-free JBOD".into()),
            price: Some("$106.19".into()),
            shipping: Some("FREE delivery".into()),
            delivery: Some("Tuesday, October 28".into()),
            seller: Some("Woot".into()),
            ships_from: Some("Amazon".into()),
            returns: Some("FREE Returns".into()),
            specs: vec![("Item model number".into(), "\u{200e}D4-100200A".into()), ("Hardware Interface".into(), "USB 3.2 Gen 2".into())],
            bullets: vec![
                "Package Includes: 1 x enclosure, 1 x USB-C to USB-C cable, 1 x USB-C to USB-A cable, 1 x 12V/6.5A power adapter".into(),
                "Note: Hard drives are not included.".into(),
            ],
            variation_kind: Some("Style".into()),
            variations: vec!["A - Max 4x22TB".into(), "C - Max 4x32TB".into()],
            selected_variation: Some("A - Max 4x22TB".into()),
            ..Default::default()
        }
    }

    #[test]
    fn an_enclosure_listing_reads_into_an_item() {
        let e = to_item(&dockmate(), "2026-10-24");
        let it = &e.item;
        assert_eq!(it.url.as_deref(), Some("https://www.amazon.com/dp/B0EXAMPL01"));
        assert_eq!(it.asin.as_deref(), Some("B0EXAMPL01"));
        assert_eq!((it.price, it.shipping), (Some(106.19), Some(0.0)));
        assert_eq!(it.delivery_date.as_deref(), Some("2026-10-28"));
        assert_eq!(it.model.as_deref(), Some("D4-100200A"));
        assert_eq!(it.category.as_deref(), Some("drive-enclosure"));
        assert_eq!((it.bays, it.bay_size.as_deref(), it.bay_interface.as_deref()), (Some(4), Some("3.5"), Some("sata")));
        assert_eq!(it.connection.as_deref(), Some("usb-c-10gbps"));
        assert_eq!(it.power.as_deref(), Some("included"));
        assert!(it.includes.iter().any(|i| i.contains("USB-C to USB-C cable")));
        assert_eq!(it.not_included, ["hard drives"]);
        assert_eq!(it.condition.as_deref(), Some("new"));
        assert_eq!(it.returns_accepted, Some(true));
        assert_eq!(it.revisions.len(), 2);
        assert_eq!(it.revisions[0].max_drive_tb(), Some(22.0));
        assert_eq!(it.revision.as_deref(), Some("A - Max 4x22TB"));
        assert!(e.notes.iter().any(|n| n.contains("both 2.5\" and 3.5\"")));
        it.validate().unwrap();
    }

    /// Text as it appears on the real DOCKMATE listing (checked 2026-10-24).
    #[test]
    fn the_real_amazon_wording_is_read() {
        let f = PageFacts {
            site: "amazon".into(),
            url: "https://www.amazon.com/dp/B0EXAMPL01".into(),
            title: Some("DOCKMATE 4-Bay Hard Drive Enclosure for 3.5\" and 2.5'' SATA HDD/SSD Featuring 10Gbps USB-C 3.2, Max 88TB Capacity".into()),
            price: Some("$106.19".into()),
            specs: vec![("Hardware Interface".into(), "HDMI, USB 3.2 Gen 2".into())],
            bullets: vec!["Ultimate Storage Versatility: Featuring four SATA 6Gbit/s bays, the enclosure supports both 3.5'' and 2.5'' hard drives and SSDs. Effortlessly expand your storage capacity up to 4x22TB. Note: For 2.5'' hard drives, additional 2.5'' to 3.5'' mounting brackets are required(Not included).".into()],
            in_box: vec!["1x Quad Bay 3.5\" SATA HDD Enclosure -1 x USB-C to USB-C Cable -1 x USB-C to USB-A Cable -1 x Power Adapter -1 x Power Cable -1 x Quick Start Guide -Several Screws".into()],
            ..Default::default()
        };
        let it = to_item(&f, "2026-10-24").item;
        assert_eq!(it.not_included, ["additional 2.5'' to 3.5'' mounting brackets"]);
        assert!(it.includes.contains(&"1 x USB-C to USB-C Cable".to_string()), "{:?}", it.includes);
        assert_eq!(it.includes.len(), 7);
        assert_eq!(it.power.as_deref(), Some("included"));
        assert_eq!((it.bays, it.bay_size.as_deref(), it.connection.as_deref()), (Some(4), Some("3.5"), Some("usb-c-10gbps")));
    }

    #[test]
    fn the_read_item_gets_the_right_verdict_for_small_drives() {
        use crate::ledger::Ledger;
        use crate::model::{Gear, Setup};
        let e = to_item(&dockmate(), "2026-10-24");
        let drive = |n: &str| Gear { name: n.into(), kind: "drive".into(), qty: 1, form_factor: Some("2.5".into()), interface: Some("sata".into()), capacity_gb: Some(1000), ..Default::default() };
        let pc = Gear { name: "PC".into(), kind: "computer".into(), qty: 1, ports: vec!["usb-c-10gbps".into()], ..Default::default() };
        let setup = Setup { gear: vec![drive("G"), drive("H"), pc], policy: None, hardware: None, hardware_error: None };
        let out = crate::rules::check(crate::Edition::Personal, &e.item, &setup, &Ledger::default());
        assert_eq!(out.needs.iter().find(|n| n.kind == "bracket-2.5-to-3.5").map(|n| n.qty), Some(2));
        assert!(out.findings.iter().any(|f| f.text.contains("any of them works")), "{out:?}");
    }

    #[test]
    fn colours_are_not_revisions_and_json_ld_fills_gaps() {
        let f = PageFacts {
            site: "other".into(),
            url: "https://www.newegg.com/p/N82E16822236350?Item=N82E16822236350&cm_sp=x".into(),
            variation_kind: Some("Color".into()),
            variations: vec!["Black".into(), "White".into()],
            json_ld: Some(serde_json::json!({
                "@type": "Product", "name": "Portable SSD 1TB USB 3.2 Gen 2", "mpn": "SSD-1T",
                "offers": {"price": "89.99", "priceCurrency": "USD", "itemCondition": "https://schema.org/NewCondition", "seller": {"name": "Newegg"}}
            })),
            ..Default::default()
        };
        let it = to_item(&f, "2026-10-24").item;
        assert!(it.revisions.is_empty());
        assert_eq!(it.title, "Portable SSD 1TB USB 3.2 Gen 2");
        assert_eq!(it.price, Some(89.99));
        assert_eq!(it.model.as_deref(), Some("SSD-1T"));
        assert_eq!(it.seller.as_deref(), Some("Newegg"));
        assert_eq!(it.condition.as_deref(), Some("new"));
        assert_eq!(it.category.as_deref(), Some("external-ssd"));
        // "USB 3.2 Gen 2" without a connector type: unknown, not a guess at USB-A.
        assert_eq!(it.connection, None);
    }

    #[test]
    fn unknowns_stay_unknown() {
        let f = PageFacts { site: "other".into(), url: "https://shop.example.com/thing".into(), title: Some("Desk lamp".into()), ..Default::default() };
        let it = to_item(&f, "2026-10-24").item;
        assert!(it.category.is_none() && it.price.is_none() && it.condition.is_none() && it.connection.is_none());
    }

    #[test]
    fn money_and_dates() {
        assert_eq!(money("$1,106.19"), Some(1106.19));
        assert_eq!(money("US $45.00"), Some(45.0));
        assert_eq!(money("C $45.00"), None);
        assert_eq!(money("free"), None);
        assert_eq!(delivery_date("Tuesday, October 28", "2026-10-24").as_deref(), Some("2026-10-28"));
        assert_eq!(delivery_date("Oct 28 - Nov 2", "2026-10-24").as_deref(), Some("2026-11-02"));
        assert_eq!(delivery_date("Oct 28 - 31", "2026-10-24").as_deref(), Some("2026-10-31"));
        assert_eq!(delivery_date("Jan 3", "2026-12-20").as_deref(), Some("2027-01-03"));
        assert_eq!(delivery_date("tomorrow", "2026-10-24"), None);
    }

    #[test]
    fn connection_reading() {
        assert_eq!(connection("USB 3.0 to SATA"), None, "no connector type stated");
        assert_eq!(connection("USB-A 3.0 to SATA").as_deref(), Some("usb-a-5gbps"));
        assert_eq!(connection("USB 3.0 dock, comes with USB cable"), None, "'usb cable' isn't USB-C");
        assert_eq!(connection("USB-C 10Gbps, compatible with Thunderbolt 3 and Thunderbolt 4").as_deref(), Some("usb-c-10gbps"));
        assert_eq!(connection("USB-C hub with 2.5Gbps Ethernet").as_deref(), Some("usb-c"), "the Ethernet speed isn't the USB speed");
        assert_eq!(connection("USB-C 5 Gbps").as_deref(), Some("usb-c-5gbps"));
        assert_eq!(connection("USB-C 20Gbps").as_deref(), Some("usb-c-20gbps"));
        assert_eq!(connection("Thunderbolt 3 dock").as_deref(), Some("thunderbolt-4"));
        assert_eq!(connection("Type-C, Gen 2").as_deref(), Some("usb-c-10gbps"));
        assert_eq!(connection("Ethernet adapter"), None);
    }

    #[test]
    fn bay_counts_and_tb_limits() {
        assert_eq!(bays("4-Bay Enclosure"), Some(4));
        assert_eq!(bays("Dual Bay Dock"), None);
        assert_eq!(bays("2 Bay"), Some(2));
        assert_eq!(max_tb("A - Max 4x22TB"), Some(22.0));
        assert_eq!(max_tb("Max 22 TB"), Some(22.0));
        assert_eq!(max_tb("88TB total"), None);
    }

    fn read(title: &str, specs: &[(&str, &str)]) -> Item {
        let f = PageFacts {
            site: "amazon".into(),
            url: "https://www.amazon.com/dp/B000000000".into(),
            title: Some(title.into()),
            specs: specs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            ..Default::default()
        };
        to_item(&f, "2026-10-24").item
    }

    #[test]
    fn nas_drives_are_drives() {
        let it = read("Seagate IronWolf 8TB NAS Internal Hard Drive HDD - 3.5 Inch SATA 6Gb/s", &[]);
        assert_eq!(it.category.as_deref(), Some("internal-drive"));
        assert!(it.bays.is_none() && it.bay_size.is_none());
        assert_eq!(read("Synology 4-Bay DiskStation DS923+ NAS", &[]).category.as_deref(), Some("drive-enclosure"));
    }

    #[test]
    fn sizes_come_only_from_drive_size_mentions() {
        // A 2.5" enclosure whose weight is 3.5 ounces is still 2.5".
        let it = read("UGREEN 2.5 Inch Hard Drive Enclosure USB-C", &[("Item Weight", "3.5 ounces"), ("Product Dimensions", "5.3 x 3.5 x 0.6 inches")]);
        assert_eq!(it.bay_size.as_deref(), Some("2.5"));
        // An M.2 enclosure stays M.2 whatever its dimensions say.
        let it = read("M.2 NVMe SSD Enclosure USB-C 10Gbps", &[("Product Dimensions", "3.5 x 1.2 x 0.4 inches")]);
        assert_eq!((it.bay_size, it.bay_interface.as_deref()), (None, Some("nvme")));
        assert!(mentions_size("for 2.5/3.5 inch HDD", "2.5") && mentions_size("for 2.5/3.5 inch HDD", "3.5"));
        assert!(mentions_size("3.5\" SATA", "3.5") && mentions_size("2.5'' drives", "2.5") && mentions_size("3.5-inch", "3.5"));
        assert!(!mentions_size("3.5mm jack", "3.5") && !mentions_size("2.5GbE port", "2.5") && !mentions_size("12.5 inch", "2.5"));
    }

    #[test]
    fn docks_monitors_laptops_and_adapters() {
        assert_eq!(read("USB C Docking Station Dual Monitor, 2 HDMI", &[]).category, None);
        assert_eq!(read("Monitor Arm for 13-32 inch screens", &[]).category, None);
        assert_eq!(read("Dell 27 inch 4K Monitor", &[]).category.as_deref(), Some("monitor"));
        let laptop = read("Dell Laptop 16GB RAM 512GB SSD Thunderbolt 4", &[]);
        assert_eq!(laptop.category, None);
        assert_eq!(read("M.2 NVMe SSD to USB 3.2 Adapter", &[]).category.as_deref(), Some("drive-enclosure"));
        assert_eq!(read("Dual Bay SATA Hard Drive Docking Station USB-C", &[]).category.as_deref(), Some("drive-dock"));
    }

    #[test]
    fn place_names_are_not_months() {
        assert_eq!(delivery_date("Decatur 30030", "2026-10-24"), None);
        assert_eq!(delivery_date("Oct 28 - Nov 7", "2026-10-24").as_deref(), Some("2026-11-07"));
        assert_eq!(delivery_date("September 3", "2026-10-24").as_deref(), Some("2027-09-03"));
    }

    #[test]
    fn small_wording_traps() {
        let mut f = dockmate();
        f.bullets = vec!["Note: USB-C to USB-A adapter not included.".into()];
        f.in_box.clear();
        assert_ne!(to_item(&f, "2026-10-24").item.power.as_deref(), Some("not-included"));
        let mut f = dockmate();
        f.condition = Some("New, unused".into());
        assert_eq!(to_item(&f, "2026-10-24").item.condition.as_deref(), Some("new"));
        assert_eq!(max_tb("88TB total, 22TB per drive"), Some(22.0));
    }

    #[test]
    fn memory_listings_are_read() {
        let it = read("G.SKILL Flare X5 Series (AMD Expo) DDR5 RAM 32GB (2x16GB) 6000MT/s CL36 Desktop Memory", &[]);
        assert_eq!(it.category.as_deref(), Some("ram"));
        assert_eq!((it.memory_type.as_deref(), it.memory_form.as_deref()), (Some("ddr5"), Some("dimm")));
        assert_eq!((it.modules, it.module_gb, it.speed_mts), (Some(2), Some(16), Some(6000)));
        let it = read("Crucial 16GB DDR5 5600MHz Laptop Memory", &[]);
        assert_eq!((it.category.as_deref(), it.memory_form.as_deref()), (Some("ram"), Some("so-dimm")));
        assert_eq!((it.modules, it.module_gb, it.speed_mts), (None, None, Some(5600)), "one stick or a kit? not said");
        let it = read("Corsair Vengeance 64GB Kit DDR5-6400", &[]);
        assert_eq!((it.modules, it.speed_mts), (None, Some(6400)), "a kit without a breakdown stays unknown");
        assert_eq!(read("Kingston 16GB x 2 DDR4 3200 desktop RAM", &[]).modules, Some(2));
        assert_eq!(read("SanDisk 128GB microSD Memory Card", &[]).category, None, "a memory card isn't RAM");
    }

    /// Cases from the review of 2026-10-25: whole computers, look-alike words, accessories.
    #[test]
    fn computers_and_lookalikes_are_not_parts() {
        let cat = |t: &str| read(t, &[]).category;
        assert_eq!(cat("Gaming Laptop, 16\" FHD, GeForce RTX 4060, 16GB DDR5, 1TB SSD, Backlit Keyboard"), None);
        assert_eq!(cat("Lenovo IdeaPad Slim 3, 16GB DDR5 RAM, 512GB SSD"), None);
        assert_eq!(cat("Gaming PC Desktop, Radeon RX 7800 XT, 32GB DDR5"), None);
        assert_eq!(cat("GTX 1050 Ti 4GB GDDR5 Graphics Card").as_deref(), Some("gpu"));
        assert_eq!(cat("ASUS Prime B650-PLUS Motherboard, DDR5, PCIe 5.0"), None);
        assert_eq!(cat("DDR5 RAM Cooler Heatsink"), None);
        assert_eq!(cat("PCIe 4.0 X16 Riser Cable for Graphics Card").as_deref(), Some("cable"), "a cable, not a card");
        assert_eq!(cat("Graphics Card GPU Support Bracket").as_deref(), Some("bracket"));
        assert_eq!(cat("Crucial T500 1TB Gen4 NVMe M.2 SSD, Laptop & Desktop Compatible").as_deref(), Some("m2-ssd"));
        assert_eq!(cat("SAMSUNG 980 PRO 2TB PCIe Gen 4x4 M.2 2280 SSD for PC/Laptops").as_deref(), Some("m2-ssd"));
        assert_eq!(cat("Logitech M720 Triathlon Multi-Device Wireless Mouse, Bluetooth, for Mac, iPad").as_deref(), Some("mouse"));
        assert_eq!(cat("Logitech G PRO X Superlight Wireless Mouse, matte black").as_deref(), Some("mouse"));
        assert_eq!(cat("Ergonomic Keyboard with Wrist Rest").as_deref(), Some("keyboard"));
        assert_eq!(cat("2-Bay Hard Drive Docking Station with USB 3.0 Hub").as_deref(), Some("drive-dock"));
        assert_eq!(cat("SATA III 6-Port PCIe Controller Card for PC"), None);
        assert_eq!(cat("Xbox Controller Charging Station"), None);
        assert_eq!(cat("Mouse Jiggler Undetectable"), None);
    }

    #[test]
    fn kits_and_shapes() {
        let it = read("Trident Z5 DDR5 6000 CL30 2x16GB Desktop Memory", &[]);
        assert_eq!((it.modules, it.module_gb, it.speed_mts), (Some(2), Some(16), Some(6000)));
        assert_eq!(read("Team 32GB (2 x 16GB) DDR5 Desktop", &[]).modules, Some(2));
        assert_eq!(read("DDR5 32GB 5600 desktop memory", &[]).modules, None);
        // "for Desktop and Laptop" isn't laptop memory.
        assert_eq!(read("Patriot 32GB DDR5 for Desktop and Laptop", &[]).memory_form, None);
        assert_eq!(read("Crucial 16GB DDR5 SODIMM", &[]).memory_form.as_deref(), Some("so-dimm"));
        // Plain "wireless" headphones: not a USB receiver.
        assert_eq!(read("Sony WH-1000XM5 Wireless Noise Canceling Headphones", &[]).wireless, None);
    }

    #[test]
    fn m2_drives_are_read() {
        let it = read("Samsung 990 PRO 2TB PCIe Gen4 NVMe M.2 2280 Internal SSD", &[]);
        assert_eq!(it.category.as_deref(), Some("m2-ssd"));
        assert_eq!((it.m2_length, it.pcie_gen, it.bay_interface.as_deref()), (Some(2280), Some(4), Some("nvme")));
        assert_eq!(read("Crucial T705 1TB PCIe 5.0 NVMe M.2 SSD", &[]).pcie_gen, Some(5));
        let evo = read("SAMSUNG 990 EVO Plus SSD 4TB, PCIe Gen 4x4, Gen 5x2 M.2 2280", &[]);
        assert_eq!((evo.pcie_gen, evo.bay_interface.as_deref()), (Some(4), Some("nvme")));
        assert_eq!(read("WD Blue SA510 M.2 2280 SATA SSD", &[]).bay_interface.as_deref(), Some("sata"));
        assert_eq!(read("Samsung T7 Portable SSD 1TB USB 3.2", &[]).category.as_deref(), Some("external-ssd"));
    }

    #[test]
    fn graphics_cards_are_read() {
        let f = PageFacts {
            site: "amazon".into(),
            url: "https://www.amazon.com/dp/B000000000".into(),
            title: Some("ASUS Dual GeForce RTX 4060 8GB GDDR6 Graphics Card, PCIe 4.0".into()),
            specs: vec![("Card Length".into(), "227.2 mm".into())],
            bullets: vec!["Recommended PSU: 550W or greater".into()],
            ..Default::default()
        };
        let it = to_item(&f, "2026-10-24").item;
        assert_eq!(it.category.as_deref(), Some("gpu"));
        assert_eq!((it.pcie_gen, it.psu_watts, it.length_mm), (Some(4), Some(550), Some(227)));
        assert!(it.connection.is_none());
    }

    #[test]
    fn peripherals_and_how_they_connect() {
        let it = read("Logitech MX Keys S Wireless Keyboard, Bluetooth, Logi Bolt USB Receiver", &[]);
        assert_eq!((it.category.as_deref(), it.wireless.as_deref()), (Some("keyboard"), Some("both")));
        assert_eq!(read("Razer Basilisk V3 Wired Gaming Mouse, USB-A", &[]).wireless, None);
        assert_eq!(read("Logitech M720 Bluetooth Mouse", &[]).wireless.as_deref(), Some("bluetooth"));
        assert_eq!(read("Wireless Mouse 2.4G with USB Receiver", &[]).wireless.as_deref(), Some("receiver"));
        assert_eq!(read("Mouse Pad XXL", &[]).category, None);
        assert_eq!(read("Anker USB C Hub 7-in-1", &[]).category.as_deref(), Some("usb-hub"));
        assert_eq!(read("Logitech C920 HD Pro Webcam", &[]).category.as_deref(), Some("webcam"));
        assert_eq!(read("8BitDo Ultimate Wireless Controller for Switch and PC", &[]).category.as_deref(), Some("game-controller"));
        assert_eq!(read("Dell Laptop 16GB RAM 512GB SSD", &[]).category, None, "still not a part");
    }

    #[test]
    fn oversized_pages_are_refused() {
        let mut f = dockmate();
        f.bullets = vec!["x".into(); 301];
        assert!(f.validate().is_err());
        let mut f = dockmate();
        f.title = Some("x".repeat(2001));
        assert!(f.validate().is_err());
        assert!(dockmate().validate().is_ok());
    }
}
