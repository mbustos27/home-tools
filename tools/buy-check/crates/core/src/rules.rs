//! The checks. Each one reads the item, your gear and the ledger, and adds findings.
//! They never guess: a fact the listing doesn't state becomes a question.

use crate::edition::Edition;
use crate::ledger::{matches_id, Ledger};
use crate::model::{Item, Setup};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    /// Won't work as planned.
    Blocker,
    /// Worth knowing before paying.
    Caution,
    /// The listing or your setup doesn't say; check before buying.
    Question,
    /// Fine, recorded for the report.
    Ok,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Finding {
    pub level: Level,
    pub text: String,
}

/// An accessory the item needs before it is usable.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Need {
    pub kind: String,
    pub label: String,
    pub qty: u32,
    pub reason: String,
    /// Rough price each, for the landed total. `None` when it varies too much to say.
    pub approx_each: Option<f64>,
    pub search: String,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Outcome {
    pub needs: Vec<Need>,
    pub findings: Vec<Finding>,
}

impl Outcome {
    pub fn has_blocker(&self) -> bool {
        self.findings.iter().any(|f| f.level == Level::Blocker)
    }

    /// Anything at Question level or worse.
    pub fn has_open_points(&self) -> bool {
        self.findings.iter().any(|f| f.level <= Level::Question)
    }

    /// Item total plus the accessories that have a rough price. `None` without an item price.
    pub fn landed(&self, item: &Item) -> Option<f64> {
        let base = item.total()?;
        Some(base + self.needs.iter().filter_map(|n| n.approx_each.map(|p| p * f64::from(n.qty))).sum::<f64>())
    }

    /// Whether the landed total is only a floor: shipping unknown, an auction, or an
    /// accessory without a rough price.
    pub fn landed_is_partial(&self, item: &Item) -> bool {
        item.shipping.is_none() || item.auction == Some(true) || self.needs.iter().any(|n| n.approx_each.is_none())
    }

    pub(crate) fn push(&mut self, level: Level, text: impl Into<String>) {
        self.findings.push(Finding { level, text: text.into() });
    }
}

/// One end of a cable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    UsbC,
    UsbA,
    MicroB,
    Thunderbolt,
}

struct Accessory {
    kind: &'static str,
    label: &'static str,
    query: &'static str,
    approx_each: Option<f64>,
    /// USB cables are matched by their two ends, not by words.
    cable: Option<(End, End)>,
    /// For everything else: an `includes` entry must contain one of these.
    words: &'static [&'static str],
}

const ACCESSORIES: &[Accessory] = &[
    Accessory {
        kind: "bracket-2.5-to-3.5",
        label: "2.5\" to 3.5\" drive bracket",
        query: "2.5 to 3.5 inch SSD HDD mounting bracket adapter",
        approx_each: Some(4.5),
        cable: None,
        words: &[], // matched by `bracket_mention`
    },
    Accessory {
        kind: "cable-usb-c-to-a",
        label: "USB-C to USB-A cable (10Gbps)",
        query: "USB C to USB A 3.2 Gen 2 10Gbps data cable",
        approx_each: Some(10.0),
        cable: Some((End::UsbC, End::UsbA)),
        words: &[],
    },
    Accessory {
        kind: "cable-usb-c",
        label: "USB-C to USB-C cable (10Gbps)",
        query: "USB C to USB C 3.2 Gen 2 10Gbps data cable",
        approx_each: Some(10.0),
        cable: Some((End::UsbC, End::UsbC)),
        words: &[],
    },
    Accessory {
        kind: "power-adapter",
        label: "power adapter (match the device's voltage, amps and plug)",
        query: "power adapter",
        approx_each: None,
        cable: None,
        words: &["power adapter", "power supply", "ac adapter", "power brick", "psu", "power cable", "power cord"],
    },
    Accessory {
        kind: "cable-hdmi",
        label: "HDMI cable",
        query: "HDMI 2.1 cable",
        approx_each: Some(8.0),
        cable: None,
        words: &["hdmi cable"],
    },
    Accessory {
        kind: "cable-displayport",
        label: "DisplayPort cable",
        query: "DisplayPort 1.4 cable",
        approx_each: Some(10.0),
        cable: None,
        words: &["displayport cable", "dp cable"],
    },
];

/// Categories the checks know, for pickers.
pub const CATEGORIES: &[&str] = &[
    "drive-enclosure", "drive-dock", "nas", "external-ssd", "external-hdd", "internal-drive",
    "monitor", "printer", "scanner", "bracket", "cable", "accessory", "other",
    "ram", "m2-ssd", "gpu", "keyboard", "mouse", "webcam", "headset", "usb-hub", "game-controller",
];

/// Port ids the checks understand, for pickers.
pub const PORT_IDS: &[&str] = &[
    "usb-c-20gbps", "usb-c-10gbps", "usb-c-5gbps", "usb-a-10gbps", "usb-a-5gbps", "usb-a-480mbps",
    "thunderbolt-4", "hdmi", "displayport", "ethernet",
];

/// Accessory kinds with their labels, for pickers.
pub fn accessory_kinds() -> Vec<(&'static str, &'static str)> {
    ACCESSORIES.iter().map(|a| (a.kind, a.label)).collect()
}

/// Accessory kinds the checks count, for warning about typos in `bought --kind`.
pub fn known_kind(kind: &str) -> bool {
    ACCESSORIES.iter().any(|a| a.kind.eq_ignore_ascii_case(kind))
}

/// What should be in the box for a known category, as accessory kinds. `None` for a
/// category the checks don't know.
fn in_the_box(category: &str) -> Option<&'static [&'static str]> {
    Some(match category {
        "drive-enclosure" | "drive-dock" | "nas" => &["cable-usb-c", "power-adapter"],
        "monitor" => &["power-adapter", "cable-hdmi"],
        "printer" | "scanner" => &["power-adapter"],
        "external-ssd" | "external-hdd" => &["cable-usb-c"],
        "internal-drive" | "bracket" | "cable" | "accessory" | "other" | "ram" | "m2-ssd" | "gpu" => &[],
        c if crate::parts::PERIPHERALS.contains(&c) => &[],
        _ => return None,
    })
}

/// Categories where a missing `connection` is worth a question.
fn connects_to_computer(category: &str) -> bool {
    matches!(
        category,
        "drive-enclosure" | "drive-dock" | "nas" | "monitor" | "printer" | "scanner" | "external-ssd" | "external-hdd"
    ) || crate::parts::PERIPHERALS.contains(&category)
}

fn accessory(kind: &str) -> &'static Accessory {
    ACCESSORIES
        .iter()
        .find(|a| a.kind == kind)
        .expect("accessory kinds used by the rules are all in ACCESSORIES")
}

/// Whether an included-items list covers an accessory.
#[derive(Debug, PartialEq, Eq)]
enum Mention {
    Yes,
    /// Something that might be it, but can't be told apart (e.g. "USB cable").
    Unclear,
    No,
}

fn normalize(s: &str) -> String {
    let spaced: String = s
        .to_ascii_lowercase()
        .chars()
        .map(|c| if matches!(c, ',' | '(' | ')' | '/' | ';') { ' ' } else { c })
        .collect();
    let mut t = format!(" {spaced} ");
    // Micro first, so "micro usb" isn't half-read as USB. The spaced forms need the
    // trailing space: "usb cable" must not become "usbcable" (which reads as USB-C).
    for (from, to) in [
        ("micro-b", "microb"), ("micro b ", "microb "), ("micro usb", "microb"), ("micro-usb", "microb"),
        ("type-c", "usbc"), ("type c ", "usbc "), ("usb-c", "usbc"), ("usb c ", "usbc "),
        ("type-a", "usba"), ("type a ", "usba "), ("usb-a", "usba"), ("usb a ", "usba "),
    ] {
        t = t.replace(from, to);
    }
    t
}

fn end_in(side: &str, last: bool) -> Option<End> {
    let ends = [("usbc", End::UsbC), ("usba", End::UsbA), ("microb", End::MicroB), ("thunderbolt", End::Thunderbolt)];
    let mut found: Vec<(usize, End)> = ends
        .iter()
        .flat_map(|(w, e)| side.match_indices(w).map(move |(i, _)| (i, *e)))
        .collect();
    found.sort_by_key(|(i, _)| *i);
    if last { found.last().map(|(_, e)| *e) } else { found.first().map(|(_, e)| *e) }
}

/// Reads "USB-C to USB-A cable" as (UsbC, UsbA). `None` when it isn't stated that way.
fn cable_ends(entry: &str) -> Option<(End, End)> {
    let t = normalize(entry);
    let (left, right) = t.split_once(" to ")?;
    Some((end_in(left, true)?, end_in(right, false)?))
}

fn same_cable(a: (End, End), b: (End, End)) -> bool {
    a == b || (a.0 == b.1 && a.1 == b.0)
}

fn mention(list: &[String], a: &Accessory) -> Mention {
    if let Some(want) = a.cable {
        let mut unclear = false;
        for entry in list {
            match cable_ends(entry) {
                Some(ends) if same_cable(ends, want) => return Mention::Yes,
                Some(_) => {}
                None if entry.to_ascii_lowercase().contains("cable") => unclear = true,
                None => {}
            }
        }
        return if unclear { Mention::Unclear } else { Mention::No };
    }
    let hit = list.iter().any(|entry| {
        let e = entry.to_ascii_lowercase();
        a.words.iter().any(|w| e.contains(w))
    });
    if hit { Mention::Yes } else { Mention::No }
}

/// A 2.5" bracket mention and its quantity if stated: `Some(Some(4))` for "4x 2.5in
/// brackets", `Some(None)` for "2.5in brackets", `None` when nothing mentions them.
fn bracket_mention(list: &[String]) -> Option<Option<u32>> {
    let mut found = None;
    for entry in list {
        let e = entry.to_ascii_lowercase();
        let is_bracket = e.contains("2.5") && (e.contains("bracket") || e.contains("tray") || e.contains("adapter"));
        if !is_bracket {
            continue;
        }
        let qty = leading_qty(&e);
        found = Some(match (found, qty) {
            (Some(Some(a)), Some(b)) => Some(u32::saturating_add(a, b)),
            (_, q) => q,
        });
    }
    found
}

/// "4x ...", "4 x ...", "x4 ...", "4 ..." at the start of an entry.
fn leading_qty(e: &str) -> Option<u32> {
    let e = e.trim_start();
    let e = e.strip_prefix('x').unwrap_or(e);
    let digits: String = e.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    let after = e[digits.len()..].trim_start();
    // "2.5in brackets" starts with a number too: that's a size, not a count.
    if after.starts_with('.') || after.starts_with("in") || after.starts_with('"') || after.starts_with("tb") || after.starts_with("gb") {
        return None;
    }
    digits.parse().ok().filter(|n| *n > 0)
}

/// Lowercase, trimmed, spaces and underscores as hyphens.
fn norm_value(s: &str) -> String {
    s.trim().to_ascii_lowercase().replace([' ', '_'], "-")
}

/// Runs every check for this edition.
pub fn check(edition: Edition, item: &Item, setup: &Setup, ledger: &Ledger) -> Outcome {
    let mut out = Outcome { needs: Vec::new(), findings: Vec::new() };
    already_owned(item, setup, ledger, &mut out);
    drive_bays(item, setup, ledger, &mut out);
    connection(item, setup, ledger, &mut out);
    box_contents(item, setup, ledger, &mut out);
    delivery(item, &mut out);
    seller(item, &mut out);
    revisions(item, setup, &mut out);
    crate::parts::check(item, setup, &mut out);
    if edition == Edition::Business {
        let so_far = out.clone();
        business_policy(item, setup, &so_far, &mut out);
    }
    out.findings.sort_by_key(|f| f.level);
    out
}

fn add_need(out: &mut Outcome, kind: &str, qty: u32, reason: String) {
    if qty == 0 {
        return;
    }
    if let Some(existing) = out.needs.iter_mut().find(|n| n.kind == kind) {
        existing.qty = existing.qty.max(qty);
        return;
    }
    let a = accessory(kind);
    out.needs.push(Need {
        kind: a.kind.into(),
        label: a.label.into(),
        qty,
        reason,
        approx_each: a.approx_each,
        search: crate::links::amazon_search(a.query),
    });
}

/// Accessories of this kind you already have: listed in the setup plus the ledger's
/// bought minus returned minus used.
fn have(kind: &str, setup: &Setup, ledger: &Ledger) -> u32 {
    let listed = setup
        .gear
        .iter()
        .filter(|g| g.kind.eq_ignore_ascii_case(kind))
        .fold(0u32, |n, g| n.saturating_add(g.qty));
    listed.saturating_add(ledger.owned_qty(kind))
}

/// Needs `wanted`, minus what you have. Says what was covered.
fn need_after_owned(out: &mut Outcome, kind: &str, wanted: u32, reason: String, setup: &Setup, ledger: &Ledger) {
    let owned = have(kind, setup, ledger);
    let label = accessory(kind).label;
    if kind == "power-adapter" {
        // An adapter you own only counts if it matches; that can't be told from a kind.
        if owned > 0 {
            out.push(
                Level::Question,
                format!("You have {owned} power adapter(s) listed; one only works if its voltage, amps and plug match this device."),
            );
        }
        add_need(out, kind, wanted, reason);
        return;
    }
    let short = wanted.saturating_sub(owned);
    if owned > 0 {
        out.push(Level::Ok, format!("{} of {wanted} × {label} already owned or on the way.", wanted.min(owned)));
    }
    add_need(out, kind, short, reason);
}

fn already_owned(item: &Item, setup: &Setup, ledger: &Ledger, out: &mut Outcome) {
    let url_asin = item.url.as_deref().and_then(|u| crate::links::clean(u).ok()).and_then(|c| c.asin);
    let asin = item.asin.clone().or(url_asin);
    let in_setup = setup.gear.iter().find(|g| matches_id(item.model.as_deref(), g.model.as_deref()));
    if let Some(g) = in_setup {
        out.push(Level::Caution, format!("Your setup already lists this model ({}).", g.name));
    } else if ledger.owns_product(asin.as_deref(), item.model.as_deref()) {
        out.push(Level::Caution, "Your ledger says you already bought this product.");
    }
}

fn drive_bays(item: &Item, setup: &Setup, ledger: &Ledger, out: &mut Outcome) {
    let (bays, size) = match (item.bays, item.bay_size.as_deref()) {
        (Some(b), Some(s)) => (b, s),
        (Some(_), None) => {
            out.push(Level::Question, "The listing has drive bays but doesn't say their size (2.5\" or 3.5\").");
            return;
        }
        (None, Some(_)) => {
            out.push(Level::Question, "The listing gives a bay size but not how many bays.");
            return;
        }
        (None, None) => return,
    };
    let size = size.trim().trim_end_matches('"').to_ascii_lowercase();
    let takes_35 = size.contains("3.5");
    let takes_25 = size.contains("2.5");
    if !takes_35 && !takes_25 {
        out.push(Level::Question, format!("Bay size {size:?} isn't 2.5\" or 3.5\"; check which drives it takes."));
        return;
    }
    let bay_if = item.bay_interface.as_deref().map(norm_value);
    if bay_if.is_none() {
        out.push(Level::Question, "The listing doesn't say the bays' interface (SATA, NVMe, SAS).");
    }

    let drives: Vec<_> = setup
        .gear
        .iter()
        .filter(|g| g.kind.eq_ignore_ascii_case("drive") && !g.internal)
        .collect();
    if drives.is_empty() {
        out.push(Level::Question, "Your setup lists no external drives to put in it; add them to check fit.");
        return;
    }

    let mut small = 0u32; // 2.5" drives that need a bracket
    let mut big = 0u32; // 3.5" drives that fit
    let mut fits = 0u32;
    let mut misfits = 0u32;
    for d in &drives {
        let ff = d.form_factor.as_deref().map(norm_value).unwrap_or_default();
        match (bay_if.as_deref(), d.interface.as_deref().map(norm_value)) {
            (Some(bi), Some(di)) if bi != di => {
                out.push(
                    Level::Caution,
                    format!("{} is {} but the bays are {}; it can't go in.", d.name, di.to_uppercase(), bi.to_uppercase()),
                );
                misfits = misfits.saturating_add(d.qty);
                continue;
            }
            (Some(_), None) => out.push(Level::Question, format!("Your setup doesn't give {}'s interface (SATA or NVMe).", d.name)),
            _ => {}
        }
        match ff.as_str() {
            "2.5" if takes_25 => fits = fits.saturating_add(d.qty),
            "2.5" => {
                small = small.saturating_add(d.qty);
                fits = fits.saturating_add(d.qty);
            }
            "3.5" if takes_35 => {
                big = big.saturating_add(d.qty);
                fits = fits.saturating_add(d.qty);
            }
            "3.5" => {
                out.push(Level::Caution, format!("{} is a 3.5\" drive; these bays only take 2.5\".", d.name));
                misfits = misfits.saturating_add(d.qty);
            }
            "m.2" => {
                out.push(Level::Caution, format!("{} is an M.2 drive; it needs an M.2 enclosure, not a drive bay.", d.name));
                misfits = misfits.saturating_add(d.qty);
            }
            "" => out.push(Level::Question, format!("Your setup doesn't give {}'s size (2.5\" or 3.5\").", d.name)),
            other => out.push(Level::Question, format!("{}'s size {other:?} isn't one the checks know.", d.name)),
        }
    }

    if fits == 0 && misfits > 0 {
        out.push(Level::Blocker, "None of your external drives can go in these bays.");
        return;
    }
    if fits > bays {
        out.push(Level::Caution, format!("{fits} drives would fit but there are only {bays} bays."));
    }
    if small == 0 {
        return;
    }
    if big > 0 && fits > bays {
        // Which drives go in decides how many brackets; don't pretend to know.
        out.push(
            Level::Question,
            format!(
                "Decide which drives go in: each 2.5\" drive needs a bracket, so between {} and {} brackets.",
                bays.saturating_sub(big),
                small.min(bays)
            ),
        );
        return;
    }
    let wanted = small.min(bays);
    let reason = format!("{wanted} of your drives are 2.5\" and the bays are 3.5\"; each needs a bracket to sit and screw in properly.");
    match bracket_mention(&item.includes) {
        Some(Some(n)) if n >= wanted => out.push(Level::Ok, format!("The listing says {n} 2.5\" brackets are included.")),
        Some(Some(n)) => {
            out.push(Level::Ok, format!("The listing says {n} 2.5\" brackets are included."));
            need_after_owned(out, "bracket-2.5-to-3.5", wanted - n, reason, setup, ledger);
        }
        Some(None) => out.push(
            Level::Question,
            format!("The listing says 2.5\" brackets are included but not how many; you need {wanted}."),
        ),
        None => need_after_owned(out, "bracket-2.5-to-3.5", wanted, reason, setup, ledger),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    UsbC,
    UsbA,
    Thunderbolt,
    Hdmi,
    DisplayPort,
    Ethernet,
}

/// Port id → family and speed in Mbps (when given).
fn parse_port(id: &str) -> Option<(Family, Option<u32>)> {
    const FAMILIES: &[(&str, Family)] = &[
        ("usb-c", Family::UsbC),
        ("usb-a", Family::UsbA),
        ("thunderbolt", Family::Thunderbolt),
        ("hdmi", Family::Hdmi),
        ("displayport", Family::DisplayPort),
        ("ethernet", Family::Ethernet),
    ];
    let id = id.trim().to_ascii_lowercase();
    let (family, rest) = FAMILIES
        .iter()
        .find_map(|(prefix, f)| id.strip_prefix(prefix).map(|r| (*f, r)))?;
    let rest = rest.trim_start_matches('-');
    let speed = if let Some(g) = rest.strip_suffix("gbps") {
        g.parse::<u32>().ok().and_then(|n| n.checked_mul(1000))
    } else if let Some(m) = rest.strip_suffix("mbps") {
        m.parse::<u32>().ok()
    } else {
        None
    };
    Some((family, speed))
}

fn connection(item: &Item, setup: &Setup, ledger: &Ledger, out: &mut Outcome) {
    let Some(conn) = item.connection.as_deref() else {
        let category = item.category.as_deref().map(norm_value).unwrap_or_default();
        // Wireless gear connects by Bluetooth or its own receiver (checked in parts.rs).
        if connects_to_computer(&category) && item.wireless.is_none() {
            out.push(Level::Question, "The listing's connection (e.g. USB-C 10Gbps) isn't recorded.");
        }
        return;
    };
    let Some((family, speed)) = parse_port(conn) else {
        out.push(Level::Question, format!("Connection {conn:?} isn't a port id the checks know (e.g. usb-c-10gbps)."));
        return;
    };
    let ports: Vec<(Family, Option<u32>)> = setup
        .gear
        .iter()
        .filter(|g| g.kind.eq_ignore_ascii_case("computer"))
        .flat_map(|g| g.ports.iter())
        .filter_map(|p| parse_port(p))
        .collect();
    if ports.is_empty() {
        out.push(Level::Question, "Your setup doesn't list your computer's ports, so the connection can't be checked.");
        return;
    }

    // Best known speed for a family; `Some(None)` when the family is there but no speed is given.
    let best = |f: Family| -> Option<Option<u32>> {
        let speeds: Vec<Option<u32>> = ports.iter().filter(|(pf, _)| *pf == f).map(|(_, s)| *s).collect();
        if speeds.is_empty() {
            None
        } else {
            Some(speeds.into_iter().flatten().max())
        }
    };
    // Speed note: a Caution when slower, a Question when the port speed is unknown.
    let speed_note = |have: Option<u32>| -> (Level, String) {
        match (speed, have) {
            (Some(want), Some(h)) if h < want => {
                (Level::Caution, format!(" It will run at your port's {} instead of {}.", fmt_speed(h), fmt_speed(want)))
            }
            (Some(want), None) => (
                Level::Question,
                format!(" Your setup doesn't give that port's speed; at full speed it needs {}.", fmt_speed(want)),
            ),
            _ => (Level::Ok, String::new()),
        }
    };

    match family {
        Family::UsbC => {
            // Thunderbolt ports accept USB-C devices.
            if let Some(have) = best(Family::UsbC).or(best(Family::Thunderbolt)) {
                let (lvl, note) = speed_note(have);
                out.push(lvl, format!("Plugs into your USB-C port.{note}"));
            } else if let Some(have) = best(Family::UsbA) {
                let a = accessory("cable-usb-c-to-a");
                let (lvl, note) = speed_note(have);
                match mention(&item.includes, a) {
                    Mention::Yes => out.push(
                        lvl,
                        format!("Your computer has no USB-C port; the included USB-C to USB-A cable covers it.{note}"),
                    ),
                    Mention::Unclear => out.push(
                        Level::Question,
                        format!("Your computer only has USB-A; check the included cable is USB-C to USB-A.{note}"),
                    ),
                    Mention::No => {
                        if lvl != Level::Ok {
                            out.push(lvl, format!("Over USB-A:{note}"));
                        }
                        need_after_owned(out, a.kind, 1, "It connects by USB-C and your computer only has USB-A.".into(), setup, ledger);
                    }
                }
            } else {
                out.push(Level::Blocker, "It connects by USB and your setup lists no USB ports.");
            }
        }
        Family::Thunderbolt => {
            if best(Family::Thunderbolt).is_some() {
                out.push(Level::Ok, "Plugs into your Thunderbolt port.");
            } else if best(Family::UsbC).is_some() {
                out.push(Level::Caution, "It's a Thunderbolt device and you have USB-C only; check the listing says it falls back to USB.");
            } else {
                out.push(Level::Blocker, "It needs Thunderbolt and your computer has no Thunderbolt or USB-C port.");
            }
        }
        f => {
            if let Some(have) = best(f) {
                let (lvl, note) = speed_note(have);
                out.push(lvl, format!("Your computer has a matching {conn} port.{note}"));
            } else {
                out.push(Level::Blocker, format!("It connects by {conn} and your setup lists no such port."));
            }
        }
    }
}

fn fmt_speed(mbps: u32) -> String {
    if mbps >= 1000 && mbps.is_multiple_of(1000) {
        format!("{} Gbps", mbps / 1000)
    } else {
        format!("{mbps} Mbps")
    }
}

fn box_contents(item: &Item, setup: &Setup, ledger: &Ledger, out: &mut Outcome) {
    let power = item.power.as_deref().map(norm_value);
    match power.as_deref() {
        None | Some("included") | Some("not-included") | Some("bus") => {}
        Some(other) => out.push(
            Level::Question,
            format!("Power {other:?} isn't one the checks know (included, not-included, bus); check the listing."),
        ),
    }
    if power.as_deref() == Some("not-included") {
        need_after_owned(out, "power-adapter", 1, "The listing says no power adapter is in the box.".into(), setup, ledger);
    }

    let category = item.category.as_deref().map(norm_value);
    let kinds: Vec<&str> = match category.as_deref() {
        None => {
            out.push(Level::Question, "No category given, so what should be in the box wasn't checked.");
            return;
        }
        Some(c) => match in_the_box(c) {
            Some(k) => k.to_vec(),
            None => {
                out.push(Level::Question, format!("Category {c:?} isn't one the checks know, so what should be in the box wasn't checked."));
                return;
            }
        },
    };
    for kind in kinds {
        let a = accessory(kind);
        if kind == "power-adapter" {
            match power.as_deref() {
                Some("included") | Some("bus") | Some("not-included") => continue,
                _ => {}
            }
        }
        // A USB-C-to-A need already covers the data cable for a USB-A-only computer.
        if kind == "cable-usb-c" && out.needs.iter().any(|n| n.kind == "cable-usb-c-to-a") {
            continue;
        }
        if mention(&item.not_included, a) == Mention::Yes {
            need_after_owned(out, kind, 1, format!("The listing says no {} is in the box.", a.label), setup, ledger);
            continue;
        }
        match mention(&item.includes, a) {
            Mention::Yes => {}
            Mention::Unclear => out.push(
                Level::Question,
                format!("The listing mentions a cable but not which ends; check it's a {}.", a.label),
            ),
            Mention::No => out.push(Level::Question, format!("The listing doesn't say whether a {} is in the box.", a.label)),
        }
    }
}

fn delivery(item: &Item, out: &mut Outcome) {
    match (item.delivery_date.as_deref(), item.needed_by.as_deref()) {
        // Both are validated YYYY-MM-DD, so text order is date order.
        (Some(arrives), Some(needed)) if arrives > needed => {
            out.push(Level::Caution, format!("Arrives {arrives}, after you need it ({needed})."))
        }
        (Some(arrives), Some(needed)) => out.push(Level::Ok, format!("Arrives {arrives}, in time for {needed}.")),
        (None, Some(needed)) => out.push(Level::Question, format!("No delivery date given; you need it by {needed}.")),
        _ => {}
    }
}

fn seller(item: &Item, out: &mut Outcome) {
    match item.condition.as_deref().map(norm_value).as_deref() {
        None => out.push(Level::Question, "The listing's condition isn't recorded."),
        Some("new") => {}
        Some("for-parts") => out.push(Level::Blocker, "Sold for parts or not working."),
        Some(other) => out.push(Level::Caution, format!("Condition is {other}, not new: check the return window and warranty.")),
    }
    if item.returns_accepted == Some(false) {
        out.push(Level::Caution, "The seller doesn't take returns.");
    }
    match (item.price, item.shipping) {
        (None, _) => out.push(Level::Question, "The price isn't recorded (or isn't in US dollars)."),
        (Some(_), None) => out.push(Level::Question, "Shipping cost isn't recorded, so the total may be higher."),
        _ => {}
    }
    if item.auction == Some(true) {
        out.push(Level::Caution, "It's an auction: the price is the current bid and can still go up.");
    }
    let ships_amazon = item.ships_from.as_deref().is_some_and(|s| s.to_ascii_lowercase().contains("amazon"));
    match item.seller.as_deref() {
        None => out.push(Level::Question, "Who sells it isn't recorded."),
        Some(s) if s.to_ascii_lowercase().contains("amazon") => {}
        Some(s) if ships_amazon => out.push(Level::Ok, format!("Sold by {s}, ships from Amazon (Amazon handles returns).")),
        Some(s) => out.push(Level::Caution, format!("Sold and shipped by {s}, not Amazon: check their rating and return policy.")),
    }
}

fn names_of(item: &Item) -> String {
    item.revisions.iter().map(crate::model::Revision::model).collect::<Vec<_>>().join(", ")
}

/// Works out whether the revision differences matter for your gear, instead of
/// asking you to.
fn revisions(item: &Item, setup: &Setup, out: &mut Outcome) {
    use crate::model::Revision;
    if item.revisions.is_empty() {
        return;
    }
    let names: Vec<&str> = item.revisions.iter().map(Revision::model).collect();
    // Which one this listing is: stated, or the listing's model number matching one.
    let find = |m: &str| item.revisions.iter().find(|r| r.model().trim().eq_ignore_ascii_case(m.trim()));
    let stated = item.revision.as_deref().filter(|r| !r.trim().is_empty());
    if let Some(s) = stated {
        if find(s).is_none() {
            out.push(Level::Question, format!("The listing is marked as revision {s:?}, which isn't one of the listed revisions ({}).", names_of(item)));
        }
    }
    let this = stated.and_then(find).or_else(|| item.model.as_deref().and_then(find));
    if let Some(r) = this {
        out.push(Level::Ok, format!("This listing is the {} revision.", r.model()));
    }

    // Your largest external drive, if every one has a size.
    let drives: Vec<_> = setup.gear.iter().filter(|g| g.kind.eq_ignore_ascii_case("drive") && !g.internal).collect();
    let sizes: Vec<u32> = drives.iter().filter_map(|g| g.capacity_gb).collect();
    let largest_tb = (!drives.is_empty() && sizes.len() == drives.len())
        .then(|| sizes.iter().copied().max().map(|gb| f64::from(gb) / 1000.0))
        .flatten();

    // A stated limit on this listing's revision is checked directly.
    if let (Some(r), Some(limit)) = (this, this.and_then(Revision::max_drive_tb)) {
        match largest_tb {
            Some(largest) if largest > limit => {
                out.push(Level::Blocker, format!("The {} revision takes drives up to {limit} TB; your largest is {largest} TB.", r.model()));
                return;
            }
            Some(_) => {}
            None => {
                out.push(
                    Level::Question,
                    format!("The {} revision takes drives up to {limit} TB; add capacity_gb to your drives in setup.toml to check yours fit.", r.model()),
                );
                return;
            }
        }
    }

    let all_limits = item.revisions.iter().all(|r| r.max_drive_tb().is_some());
    let notes: Vec<String> = item
        .revisions
        .iter()
        .filter_map(|r| r.notes().map(|n| format!("{}: {n}", r.model())))
        .collect();
    let limits_text = || {
        item.revisions
            .iter()
            .map(|r| format!("{} up to {} TB per drive", r.model(), r.max_drive_tb().unwrap_or(0.0)))
            .collect::<Vec<_>>()
            .join(", ")
    };

    if all_limits && notes.is_empty() {
        let smallest = item.revisions.iter().filter_map(Revision::max_drive_tb).fold(f64::INFINITY, f64::min);
        match largest_tb {
            Some(largest) if largest <= smallest => out.push(
                Level::Ok,
                format!("The revisions only differ in drive size limit ({}); your largest drive is {largest} TB, so any of them works.", limits_text()),
            ),
            Some(largest) if this.is_none() => out.push(
                Level::Question,
                format!("The revisions differ in drive size limit ({}) and your largest drive is {largest} TB: make sure the listing is one that takes it.", limits_text()),
            ),
            Some(_) => {} // this listing's limit was checked above and is fine
            None => out.push(
                Level::Question,
                format!("The revisions differ in drive size limit ({}); add capacity_gb to your drives in setup.toml to check it.", limits_text()),
            ),
        }
        return;
    }
    if !notes.is_empty() {
        out.push(Level::Question, format!("The revisions differ: {}. Check that's fine for you.", notes.join("; ")));
        return;
    }
    if this.is_none() {
        out.push(
            Level::Question,
            format!(
                "Sold as more than one revision ({}), and what differs isn't recorded. price-scout can fill that in.",
                names.join(", ")
            ),
        );
    }
}

fn business_policy(item: &Item, setup: &Setup, so_far: &Outcome, out: &mut Outcome) {
    let Some(policy) = setup.policy.as_ref() else {
        out.push(Level::Question, "The business setup has no [policy] section, so approval, invoice and account rules weren't checked.");
        return;
    };
    if let Some(limit) = policy.approval_over {
        match so_far.landed(item) {
            Some(total) if total > limit => out.push(
                Level::Caution,
                format!("Total about ${total:.2} is over the ${limit:.2} approval limit: get approval before buying."),
            ),
            Some(total) if so_far.landed_is_partial(item) => out.push(
                Level::Question,
                format!("About ${total:.2} so far, but shipping, bids or accessory prices aren't settled; it may go over the ${limit:.2} approval limit."),
            ),
            Some(_) => {}
            None => out.push(Level::Question, format!("No price recorded, so the ${limit:.2} approval limit can't be checked.")),
        }
    }
    if policy.require_invoice {
        match item.invoice {
            Some(true) => out.push(Level::Ok, "The seller provides a business invoice."),
            Some(false) => out.push(Level::Blocker, "This seller doesn't provide a business invoice, which the policy requires."),
            None => out.push(Level::Question, "Check that the seller provides a business invoice (policy requires one)."),
        }
    }
    match item.expense_account.as_deref() {
        None => out.push(Level::Question, "No expense account chosen for the books."),
        Some(acct)
            if !policy.expense_accounts.is_empty()
                && !policy.expense_accounts.iter().any(|a| a.trim().eq_ignore_ascii_case(acct.trim())) =>
        {
            out.push(Level::Caution, format!("Expense account {acct:?} isn't in the policy's account list."))
        }
        Some(acct) => out.push(Level::Ok, format!("Books it to {acct}.")),
    }
    if !policy.preferred_sellers.is_empty() {
        let preferred = item.seller.as_deref().is_some_and(|s| {
            let s = s.to_ascii_lowercase();
            policy.preferred_sellers.iter().any(|p| s.contains(&p.to_ascii_lowercase()))
        });
        if !preferred {
            out.push(Level::Caution, "The seller isn't one of the business's preferred sellers.");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ledger::{Entry, Event};
    use crate::model::{Gear, Policy};

    fn drive(name: &str, ff: &str) -> Gear {
        Gear { name: name.into(), kind: "drive".into(), qty: 1, form_factor: Some(ff.into()), interface: Some("sata".into()), ..Default::default() }
    }

    fn pc(ports: &[&str]) -> Gear {
        Gear { name: "PC".into(), kind: "computer".into(), qty: 1, ports: ports.iter().map(|s| s.to_string()).collect(), ..Default::default() }
    }

    fn setup(gear: Vec<Gear>) -> Setup {
        Setup { gear, policy: None, hardware: None, hardware_error: None }
    }

    fn enclosure() -> Item {
        Item {
            title: "4-bay enclosure".into(),
            category: Some("drive-enclosure".into()),
            bays: Some(4),
            bay_size: Some("3.5".into()),
            bay_interface: Some("sata".into()),
            connection: Some("usb-c-10gbps".into()),
            power: Some("included".into()),
            includes: vec!["USB-C to USB-C cable".into()],
            price: Some(100.0),
            shipping: Some(0.0),
            seller: Some("Amazon.com".into()),
            condition: Some("new".into()),
            ..Default::default()
        }
    }

    fn ledger_with(kind: &str, qty: u32) -> Ledger {
        Ledger {
            entries: vec![Entry {
                date: "2026-10-24".into(),
                event: Event::Bought,
                title: "brackets".into(),
                kind: Some(kind.into()),
                qty,
                price: None,
                asin: None,
                model: None,
                note: None,
            }],
        }
    }

    fn has(out: &Outcome, lvl: Level, s: &str) -> bool {
        out.findings.iter().any(|f| f.level == lvl && f.text.contains(s))
    }

    fn need(out: &Outcome, kind: &str) -> Option<u32> {
        out.needs.iter().find(|n| n.kind == kind).map(|n| n.qty)
    }

    #[test]
    fn a_complete_listing_with_matching_gear_has_no_open_points() {
        let s = setup(vec![drive("G", "3.5"), pc(&["usb-c-10gbps"])]);
        let out = check(Edition::Personal, &enclosure(), &s, &Ledger::default());
        assert!(out.needs.is_empty() && !out.has_open_points(), "{out:?}");
    }

    #[test]
    fn small_drives_in_big_bays_need_brackets() {
        let s = setup(vec![drive("G", "2.5"), drive("H", "2.5"), drive("L", "2.5"), pc(&["usb-c-10gbps"])]);
        let out = check(Edition::Personal, &enclosure(), &s, &Ledger::default());
        assert_eq!(need(&out, "bracket-2.5-to-3.5"), Some(3));
        assert!(!out.has_blocker());
        assert_eq!(out.landed(&enclosure()), Some(100.0 + 3.0 * 4.5));
    }

    #[test]
    fn brackets_already_bought_are_not_recommended_again() {
        let s = setup(vec![drive("G", "2.5"), drive("H", "2.5"), pc(&["usb-c-10gbps"])]);
        let out = check(Edition::Personal, &enclosure(), &s, &ledger_with("bracket-2.5-to-3.5", 4));
        assert_eq!(need(&out, "bracket-2.5-to-3.5"), None);
        assert!(has(&out, Level::Ok, "2 of 2"));
    }

    #[test]
    fn partly_owned_brackets_buy_only_the_shortfall() {
        let s = setup(vec![drive("A", "2.5"), drive("B", "2.5"), drive("C", "2.5"), drive("D", "2.5"), pc(&["usb-c-10gbps"])]);
        let out = check(Edition::Personal, &enclosure(), &s, &ledger_with("bracket-2.5-to-3.5", 1));
        assert_eq!(need(&out, "bracket-2.5-to-3.5"), Some(3));
    }

    #[test]
    fn brackets_are_capped_at_the_bay_count() {
        let gear = (0..6).map(|i| drive(&format!("d{i}"), "2.5")).chain([pc(&["usb-c-10gbps"])]).collect();
        let out = check(Edition::Personal, &enclosure(), &setup(gear), &Ledger::default());
        assert_eq!(need(&out, "bracket-2.5-to-3.5"), Some(4));
        assert!(has(&out, Level::Caution, "only 4 bays"));
    }

    #[test]
    fn mixed_sizes_over_capacity_ask_which_drives_go_in() {
        let mut gear: Vec<Gear> = (0..4).map(|i| drive(&format!("big{i}"), "3.5")).collect();
        gear.extend((0..4).map(|i| drive(&format!("small{i}"), "2.5")));
        gear.push(pc(&["usb-c-10gbps"]));
        let out = check(Edition::Personal, &enclosure(), &setup(gear), &Ledger::default());
        assert_eq!(need(&out, "bracket-2.5-to-3.5"), None);
        assert!(has(&out, Level::Question, "between 0 and 4 brackets"), "{out:?}");
    }

    #[test]
    fn included_brackets_with_a_count_cover_that_many() {
        let s = setup(vec![drive("A", "2.5"), drive("B", "2.5"), drive("C", "2.5"), drive("D", "2.5"), pc(&["usb-c-10gbps"])]);
        let mut item = enclosure();
        item.includes.push("4x 2.5\" brackets".into());
        let out = check(Edition::Personal, &item, &s, &Ledger::default());
        assert_eq!(need(&out, "bracket-2.5-to-3.5"), None);
        assert!(has(&out, Level::Ok, "4 2.5\" brackets are included"));

        item.includes = vec!["USB-C to USB-C cable".into(), "1x 2.5in bracket".into()];
        let out = check(Edition::Personal, &item, &s, &Ledger::default());
        assert_eq!(need(&out, "bracket-2.5-to-3.5"), Some(3));

        item.includes = vec!["USB-C to USB-C cable".into(), "2.5in brackets".into()];
        let out = check(Edition::Personal, &item, &s, &Ledger::default());
        assert!(has(&out, Level::Question, "not how many"));
    }

    #[test]
    fn unrelated_brackets_dont_count() {
        let s = setup(vec![drive("A", "2.5"), pc(&["usb-c-10gbps"])]);
        let mut item = enclosure();
        item.includes.push("rack-mount brackets".into());
        let out = check(Edition::Personal, &item, &s, &Ledger::default());
        assert_eq!(need(&out, "bracket-2.5-to-3.5"), Some(1));
    }

    #[test]
    fn dual_size_bays_need_no_brackets_but_still_count_the_drive() {
        let mut item = enclosure();
        item.bay_size = Some("2.5/3.5".into());
        item.bays = Some(1);
        let s = setup(vec![drive("G", "2.5"), drive("H", "2.5"), pc(&["usb-c-10gbps"])]);
        let out = check(Edition::Personal, &item, &s, &Ledger::default());
        assert!(out.needs.is_empty());
        assert!(has(&out, Level::Caution, "2 drives would fit but there are only 1 bays"));
    }

    #[test]
    fn one_unusable_drive_is_a_caution_all_unusable_is_a_blocker() {
        let mut nvme = drive("Portable", "2.5");
        nvme.interface = Some("nvme".into());
        let s = setup(vec![nvme.clone(), drive("Big", "3.5"), pc(&["usb-c-10gbps"])]);
        let out = check(Edition::Personal, &enclosure(), &s, &Ledger::default());
        assert!(!out.has_blocker(), "{out:?}");
        assert!(has(&out, Level::Caution, "can't go in"));

        let mut item = enclosure();
        item.bay_size = Some("2.5".into());
        let s = setup(vec![nvme, drive("Big", "3.5"), pc(&["usb-c-10gbps"])]);
        let out = check(Edition::Personal, &item, &s, &Ledger::default());
        assert!(has(&out, Level::Blocker, "None of your external drives"));
    }

    #[test]
    fn unknown_bay_size_is_a_question() {
        let mut item = enclosure();
        item.bay_size = Some("LFF".into());
        let s = setup(vec![drive("D", "3.5"), pc(&["usb-c-10gbps"])]);
        let out = check(Edition::Personal, &item, &s, &Ledger::default());
        assert!(!out.has_blocker());
        assert!(has(&out, Level::Question, "isn't 2.5\" or 3.5\""));
    }

    #[test]
    fn internal_drives_are_not_counted() {
        let mut boot = drive("Boot", "2.5");
        boot.internal = true;
        let s = setup(vec![boot, drive("G", "2.5"), pc(&["usb-c-10gbps"])]);
        let out = check(Edition::Personal, &enclosure(), &s, &Ledger::default());
        assert_eq!(need(&out, "bracket-2.5-to-3.5"), Some(1));
    }

    #[test]
    fn usb_c_device_on_usb_a_only_pc_needs_a_cable_and_says_its_slower() {
        let s = setup(vec![drive("G", "3.5"), pc(&["usb-a-5gbps"])]);
        let out = check(Edition::Personal, &enclosure(), &s, &Ledger::default());
        assert_eq!(need(&out, "cable-usb-c-to-a"), Some(1));
        assert!(has(&out, Level::Caution, "5 Gbps instead of 10 Gbps"), "{out:?}");
    }

    #[test]
    fn cables_are_matched_by_both_ends() {
        let a = accessory("cable-usb-c");
        let list = |s: &str| vec![s.to_string()];
        assert_eq!(mention(&list("USB-C to USB-C cable"), a), Mention::Yes);
        assert_eq!(mention(&list("Type-C to Type-C cable (1m)"), a), Mention::Yes);
        assert_eq!(mention(&list("USB-A to USB-C cable"), a), Mention::No);
        assert_eq!(mention(&list("USB 3.0 data cable"), a), Mention::Unclear);
        let ca = accessory("cable-usb-c-to-a");
        assert_eq!(mention(&list("USB-A to USB-C cable"), ca), Mention::Yes);
        assert_eq!(mention(&list("USB-C to AUX cable"), ca), Mention::Unclear);
        assert_eq!(mention(&list("USB-A to USB cable"), a), Mention::Unclear);
        assert_eq!(mention(&list("USB-A to Micro USB cable"), a), Mention::No);
        assert_eq!(mention(&list("USB C to USB C cable, 0.5m"), a), Mention::Yes);
    }

    #[test]
    fn a_wrong_cable_in_the_box_is_not_a_ready() {
        let mut item = enclosure();
        item.includes = vec!["USB-A to USB-C cable".into()];
        let s = setup(vec![drive("G", "3.5"), pc(&["usb-c-10gbps"])]);
        let out = check(Edition::Personal, &item, &s, &Ledger::default());
        assert!(has(&out, Level::Question, "USB-C to USB-C"), "{out:?}");
    }

    #[test]
    fn unknown_ports_and_speeds_are_questions_not_passes() {
        let out = check(Edition::Personal, &enclosure(), &setup(vec![drive("G", "3.5"), pc(&[])]), &Ledger::default());
        assert!(has(&out, Level::Question, "ports"));
        let out = check(Edition::Personal, &enclosure(), &setup(vec![drive("G", "3.5"), pc(&["usb-c"])]), &Ledger::default());
        assert!(has(&out, Level::Question, "doesn't give that port's speed"), "{out:?}");
    }

    #[test]
    fn missing_facts_are_questions() {
        let bare = Item { title: "thing".into(), seller: Some("Amazon.com".into()), condition: Some("new".into()), ..Default::default() };
        let out = check(Edition::Personal, &bare, &setup(vec![pc(&["usb-c-10gbps"])]), &Ledger::default());
        assert!(has(&out, Level::Question, "No category"));

        let mut item = enclosure();
        item.category = Some(" Drive-Enclosure ".into());
        item.connection = None;
        item.bay_interface = None;
        item.includes.clear();
        let out = check(Edition::Personal, &item, &setup(vec![drive("G", "3.5"), pc(&["usb-c-10gbps"])]), &Ledger::default());
        assert!(has(&out, Level::Question, "connection"));
        assert!(has(&out, Level::Question, "interface"));
        assert!(has(&out, Level::Question, "USB-C to USB-C"));

        let mut item = enclosure();
        item.category = Some("gizmo".into());
        let out = check(Edition::Personal, &item, &setup(vec![drive("G", "3.5"), pc(&["usb-c-10gbps"])]), &Ledger::default());
        assert!(has(&out, Level::Question, "isn't one the checks know"));
    }

    #[test]
    fn power_values_are_normalized_and_unknown_ones_asked() {
        let mut item = enclosure();
        item.category = Some("external-ssd".into());
        item.power = Some("Not Included".into());
        item.bays = None;
        item.bay_size = None;
        let s = setup(vec![pc(&["usb-c-10gbps"])]);
        let out = check(Edition::Personal, &item, &s, &Ledger::default());
        assert_eq!(need(&out, "power-adapter"), Some(1));
        assert!(out.landed_is_partial(&item));

        item.power = Some("sometimes".into());
        let out = check(Edition::Personal, &item, &s, &Ledger::default());
        assert!(has(&out, Level::Question, "Power \"sometimes\""));
    }

    #[test]
    fn an_owned_power_adapter_is_never_assumed_to_fit() {
        let mut item = enclosure();
        item.power = Some("not-included".into());
        let charger = Gear { name: "Laptop 65W charger".into(), kind: "power-adapter".into(), qty: 1, ..Default::default() };
        let s = setup(vec![drive("G", "3.5"), pc(&["usb-c-10gbps"]), charger]);
        let out = check(Edition::Personal, &item, &s, &Ledger::default());
        assert_eq!(need(&out, "power-adapter"), Some(1));
        assert!(has(&out, Level::Question, "voltage, amps and plug match"));
    }

    #[test]
    fn late_delivery_and_third_party_seller_are_cautions() {
        let mut item = enclosure();
        item.delivery_date = Some("2026-11-02".into());
        item.needed_by = Some("2026-10-30".into());
        item.seller = Some("SomeShop".into());
        let out = check(Edition::Personal, &item, &setup(vec![drive("G", "3.5"), pc(&["usb-c-10gbps"])]), &Ledger::default());
        assert!(has(&out, Level::Caution, "after you need it"));
        assert!(has(&out, Level::Caution, "SomeShop"));
    }

    #[test]
    fn for_parts_blocks_and_no_returns_cautions() {
        let mut item = enclosure();
        item.condition = Some("for-parts".into());
        item.returns_accepted = Some(false);
        let out = check(Edition::Personal, &item, &setup(vec![drive("G", "3.5"), pc(&["usb-c-10gbps"])]), &Ledger::default());
        assert!(has(&out, Level::Blocker, "for parts"));
        assert!(has(&out, Level::Caution, "doesn't take returns"));
    }

    #[test]
    fn personal_edition_skips_business_policy() {
        let s = Setup { gear: vec![drive("G", "3.5"), pc(&["usb-c-10gbps"])], policy: Some(Policy { require_invoice: true, ..Default::default() }), hardware: None, hardware_error: None };
        let out = check(Edition::Personal, &enclosure(), &s, &Ledger::default());
        assert!(!out.findings.iter().any(|f| f.text.contains("invoice")));
    }

    #[test]
    fn business_policy_checks_approval_invoice_and_account() {
        let policy = Policy {
            approval_over: Some(50.0),
            require_invoice: true,
            preferred_sellers: vec!["Staples".into()],
            expense_accounts: vec!["Office Supplies".into(), "Computer Equipment".into()],
        };
        let s = Setup { gear: vec![drive("G", "3.5"), pc(&["usb-c-10gbps"])], policy: Some(policy), hardware: None, hardware_error: None };
        let mut item = enclosure();
        item.invoice = Some(false);
        item.expense_account = Some("Meals".into());
        let out = check(Edition::Business, &item, &s, &Ledger::default());
        assert!(has(&out, Level::Caution, "approval"));
        assert!(has(&out, Level::Blocker, "invoice"));
        assert!(has(&out, Level::Caution, "isn't in the policy's account list"));
        assert!(has(&out, Level::Caution, "preferred sellers"));

        item.invoice = Some(true);
        item.expense_account = Some("computer equipment".into());
        let out = check(Edition::Business, &item, &s, &Ledger::default());
        assert!(!out.has_blocker());
    }

    #[test]
    fn approval_limit_with_unpriced_accessories_is_a_question() {
        let policy = Policy { approval_over: Some(250.0), ..Default::default() };
        let s = Setup { gear: vec![drive("G", "3.5"), pc(&["usb-c-10gbps"])], policy: Some(policy), hardware: None, hardware_error: None };
        let mut item = enclosure();
        item.price = Some(245.0);
        item.power = Some("not-included".into());
        let out = check(Edition::Business, &item, &s, &Ledger::default());
        assert!(has(&out, Level::Question, "may go over the $250.00 approval limit"), "{out:?}");
    }

    #[test]
    fn business_without_policy_says_so() {
        let out = check(Edition::Business, &enclosure(), &setup(vec![drive("G", "3.5"), pc(&["usb-c-10gbps"])]), &Ledger::default());
        assert!(has(&out, Level::Question, "no [policy]"));
    }

    #[test]
    fn already_owned_product_is_flagged_by_model_or_url_asin() {
        let mut item = enclosure();
        item.model = Some("D4-100200A".into());
        let enc = Gear { name: "My enclosure".into(), kind: "drive-enclosure".into(), qty: 1, model: Some("d4-100200a".into()), ..Default::default() };
        let out = check(Edition::Personal, &item, &setup(vec![drive("G", "3.5"), enc, pc(&["usb-c-10gbps"])]), &Ledger::default());
        assert!(has(&out, Level::Caution, "already lists this model"));

        let mut item = enclosure();
        item.url = Some("https://www.amazon.com/x/dp/B0EXAMPL01?tag=a".into());
        let mut l = ledger_with("drive-enclosure", 1);
        l.entries[0].kind = None;
        l.entries[0].asin = Some("B0EXAMPL01".into());
        let out = check(Edition::Personal, &item, &setup(vec![drive("G", "3.5"), pc(&["usb-c-10gbps"])]), &l);
        assert!(has(&out, Level::Caution, "already bought"));
    }

    #[test]
    fn huge_numbers_dont_panic() {
        assert_eq!(parse_port("usb-c-5000000gbps"), Some((Family::UsbC, None)));
        let mut a = drive("A", "2.5");
        a.qty = u32::MAX;
        let s = setup(vec![a, drive("B", "2.5"), pc(&["usb-c-10gbps"])]);
        let out = check(Edition::Personal, &enclosure(), &s, &Ledger::default());
        assert_eq!(need(&out, "bracket-2.5-to-3.5"), Some(4));
    }

    #[test]
    fn port_ids_parse() {
        assert_eq!(parse_port("usb-c-10gbps"), Some((Family::UsbC, Some(10_000))));
        assert_eq!(parse_port("USB-A-480mbps"), Some((Family::UsbA, Some(480))));
        assert_eq!(parse_port("hdmi"), Some((Family::Hdmi, None)));
        assert_eq!(parse_port("serial"), None);
    }

    #[test]
    fn leading_quantities() {
        assert_eq!(leading_qty("4x 2.5\" brackets"), Some(4));
        assert_eq!(leading_qty("x2 brackets"), Some(2));
        assert_eq!(leading_qty("2.5in brackets"), None);
        assert_eq!(leading_qty("brackets"), None);
    }

    fn rev(model: &str, tb: Option<f64>, notes: Option<&str>) -> crate::model::Revision {
        crate::model::Revision::Detail(crate::model::RevisionDetail { model: model.into(), max_drive_tb: tb, notes: notes.map(str::to_string) })
    }

    fn sized(name: &str, gb: u32) -> Gear {
        let mut d = drive(name, "3.5");
        d.capacity_gb = Some(gb);
        d
    }

    #[test]
    fn revision_limits_are_checked_against_your_drives() {
        let mut item = enclosure();
        item.revisions = vec![rev("A", Some(22.0), None), rev("C", Some(32.0), None)];
        let small = setup(vec![sized("G", 1000), sized("H", 500), pc(&["usb-c-10gbps"])]);
        let out = check(Edition::Personal, &item, &small, &Ledger::default());
        assert!(has(&out, Level::Ok, "any of them works"), "{out:?}");
        assert!(!out.has_open_points(), "{out:?}");

        // A 24 TB drive: only C takes it.
        let big = setup(vec![sized("Huge", 24_000), pc(&["usb-c-10gbps"])]);
        let out = check(Edition::Personal, &item, &big, &Ledger::default());
        assert!(has(&out, Level::Question, "make sure the listing is one that takes it"));
        item.model = Some("A".into());
        let out = check(Edition::Personal, &item, &big, &Ledger::default());
        assert!(has(&out, Level::Blocker, "up to 22 TB"));
        item.model = Some("c".into());
        let out = check(Edition::Personal, &item, &big, &Ledger::default());
        assert!(has(&out, Level::Ok, "This listing is the C revision") && !out.has_open_points(), "{out:?}");
    }

    #[test]
    fn revisions_without_sizes_or_details_still_ask() {
        let mut item = enclosure();
        item.revisions = vec![rev("A", Some(22.0), None), rev("C", Some(32.0), None)];
        let no_sizes = setup(vec![drive("G", "3.5"), pc(&["usb-c-10gbps"])]);
        let out = check(Edition::Personal, &item, &no_sizes, &Ledger::default());
        assert!(has(&out, Level::Question, "add capacity_gb"));

        item.revisions = vec![crate::model::Revision::Name("A".into()), crate::model::Revision::Name("C".into())];
        let out = check(Edition::Personal, &item, &no_sizes, &Ledger::default());
        assert!(has(&out, Level::Question, "what differs isn't recorded"));

        item.revisions = vec![rev("A", None, Some("black case")), rev("C", None, Some("silver case"))];
        let out = check(Edition::Personal, &item, &no_sizes, &Ledger::default());
        assert!(has(&out, Level::Question, "A: black case; C: silver case"));

        // This listing's revision has a limit but the drives have no sizes: ask, don't pass.
        item.revisions = vec![rev("A", Some(22.0), None), crate::model::Revision::Name("C".into())];
        item.model = Some("A".into());
        let out = check(Edition::Personal, &item, &no_sizes, &Ledger::default());
        assert!(has(&out, Level::Question, "takes drives up to 22 TB; add capacity_gb"), "{out:?}");

        // A stated revision that matches none is flagged, and the model still identifies it.
        item.revision = Some("B".into());
        let out = check(Edition::Personal, &item, &no_sizes, &Ledger::default());
        assert!(has(&out, Level::Question, "isn't one of the listed revisions (A, C)"));
        assert!(has(&out, Level::Ok, "This listing is the A revision"));
    }

    #[test]
    fn revisions_parse_as_names_or_details() {
        let it = Item::from_json(r#"{"title":"x","revisions":["A",{"model":"C","max_drive_tb":32}],"revision":"C"}"#).unwrap();
        assert_eq!(it.revisions[0].model(), "A");
        assert_eq!(it.revisions[1].max_drive_tb(), Some(32.0));
        assert!(Item::from_json(r#"{"title":"x","revisions":[{"model":"C","max_tb":32}]}"#).is_err());
    }

    #[test]
    fn every_rule_accessory_exists() {
        for cat in ["drive-enclosure", "monitor", "printer", "nas", "external-ssd"] {
            for k in in_the_box(cat).unwrap() {
                let _ = accessory(k);
            }
        }
        for k in ["bracket-2.5-to-3.5", "cable-usb-c-to-a", "power-adapter"] {
            assert!(known_kind(k));
        }
    }
}
