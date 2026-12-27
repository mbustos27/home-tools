//! Which carrier a tracking number belongs to, and whether its check digit is right. Pure: no
//! network, no files.
//!
//! The formats and check-digit rules are ported from `jkeen/tracking_number_data` (MIT, see
//! `THIRD_PARTY.md`; upstream commit `03af203`, 2026-09-02): UPS, USPS, FedEx, DHL, Amazon,
//! OnTrac, LaserShip and the UPU S10 international format. One format is not upstream: UPS Mail
//! Innovations (`MI` + 6-digit customer number + shipper-assigned characters, from UPS's own
//! tracking-support page; it has no check digit).
//!
//! How the port differs from the upstream regexes, and why it is equivalent:
//! - Input is normalised first (whitespace and dashes removed, upper-cased), so the upstream
//!   `\s*` between characters is dropped and every pattern is anchored at both ends.
//! - The `regex` crate has no look-around. The USPS look-aheads only pick which lengths of the
//!   `420`+ZIP routing prefix and of the mailer/package ids may combine; that is done here with
//!   explicit alternatives and length rules (`Routing`), trying ZIP+4, then ZIP, then no prefix,
//!   as the greedy upstream groups do.
//! - LaserShip `1LS7 (18)` ends in `-1`, so that one format is matched on the input with only the
//!   whitespace removed.
//!
//! The `normalized` number in a [`Match`] is what to give the carrier: the USPS routing prefix
//! (`420` + ZIP) is dropped, and FedEx's long barcodes (34-digit Express, 32-digit ASTRA, 34-digit
//! Ground GSN) are reduced to the 12-digit tracking number they carry.

use std::collections::HashSet;
use std::sync::OnceLock;

use regex::{Captures, Regex};
use serde::Serialize;
use shop_core::model::Carrier;

use crate::links::tracking_url;
use crate::s10_countries::post_for;

/// How sure a match is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Confidence {
    /// The check digit is wrong, or the shape is too plain to say (14 bare digits, `C`+10 digits).
    /// Not a match on its own: [`detect_best`] skips it.
    Low,
    /// Right check digit on a plain run of digits (a FedEx 12 or a DHL 10 could be anything), or a
    /// distinctive shape with no check digit (`TBA…`, `LX…`).
    Medium,
    /// A distinctive shape (`1Z…`, `94…`, `RB…US`) and the check digit is right.
    High,
}

/// One carrier format a number fits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Match {
    pub carrier: Carrier,
    /// Format id as in tracking_number_data (`ups`, `usps_impb_n`, `fedex_12`, ...), or
    /// `ups_mail_innovations`.
    pub format: &'static str,
    /// Format name for people (`USPS IMpb N`, `FedEx Express (12)`, ...).
    pub format_name: &'static str,
    /// The number as the carrier tracks it (see the module notes).
    pub normalized: String,
    pub confidence: Confidence,
    /// `Some(true)` right check digit, `Some(false)` wrong (likely a typo), `None` the format has
    /// no check digit.
    pub check_digit_ok: Option<bool>,
    /// The carrier's public tracking page for this number, when there is one.
    pub url: Option<String>,
}

/// Strips whitespace and dashes and upper-cases: the form every pattern is matched against.
pub fn normalize(number: &str) -> String {
    number
        .chars()
        .filter(|c| !c.is_whitespace() && !is_dash(*c))
        .flat_map(char::to_uppercase)
        .collect()
}

/// Every format the number fits, best first: right check digit, then formats without one, then
/// wrong check digit; within those, higher confidence first, then the more distinctive format.
/// Formats that land on the same carrier and number are reported once (the best). Empty when
/// nothing fits. [`Confidence::Low`] entries are guesses, listed for hints such as "check digit
/// wrong"; [`detect_best`] never returns one.
///
/// Give it the number as typed: a number laid out like a phone or order number (see
/// [`phone_or_order_layout`]) is never a plain run of digits, only a distinctive shape.
pub fn detect(number: &str) -> Vec<Match> {
    let normalized = normalize(number);
    if normalized.len() < 8 || normalized.len() > 64 {
        return Vec::new();
    }
    let plain_ok = !phone_or_order_layout(number);
    let compact: String = number.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_uppercase).collect();
    let mut out = Vec::new();
    for (f, re) in FORMATS.iter().zip(compiled()) {
        if !f.specific && !plain_ok {
            continue;
        }
        let subject = if f.keep_dash { compact.as_str() } else { normalized.as_str() };
        for core in candidates(subject, f.routing) {
            if let Some(caps) = re.captures(core) {
                if let Some(m) = build(f, core, &caps) {
                    out.push(m);
                }
                break;
            }
        }
    }
    out.sort_by_key(|m| (check_rank(m.check_digit_ok), std::cmp::Reverse(m.confidence)));
    let mut seen = HashSet::new();
    out.retain(|m| seen.insert((m.carrier.clone(), m.normalized.clone())));
    out
}

/// The best match: a right check digit or none to check, and at least [`Confidence::Medium`]. A
/// Low guess on its own (14 bare digits, `C` + 10 digits, a wrong check digit) is no match.
pub fn detect_best(number: &str) -> Option<Match> {
    detect(number).into_iter().find(|m| m.check_digit_ok != Some(false) && m.confidence >= Confidence::Medium)
}

/// Whether `raw` (as typed) is written the way phone and order numbers are, and carriers never
/// print a tracking number: a `+` dialling prefix or a bracketed area code (`+1 212 555 0125`,
/// `(212) 555-0125`); digit groups joined by dashes or dots (`212-555-0125`, `212.555.0125`,
/// eBay's `12-34567-89012`, Amazon's `112-1234567-1234567`); or spaced 3-3-4 groups, optionally
/// after a `1` (`212 555 0125`, `1 212 555 0125`). Carriers print digits in one run or in spaced
/// groups of other sizes, and the only dash they use is LaserShip's `-1` after letters.
pub fn phone_or_order_layout(raw: &str) -> bool {
    let s = raw.trim();
    let separator = |c: char| c.is_whitespace() || is_dash(c) || matches!(c, '.' | '(' | ')' | '+');
    if !s.chars().any(|c| c.is_ascii_digit()) || !s.chars().all(|c| c.is_ascii_digit() || separator(c)) {
        return false;
    }
    if s.contains(['+', '(', ')', '.']) || s.chars().any(is_dash) {
        return true;
    }
    let groups: Vec<&str> = s.split_whitespace().collect();
    matches!(groups.iter().map(|g| g.len()).collect::<Vec<_>>().as_slice(), [3, 3, 4]) || (groups.len() == 4 && groups[0] == "1" && groups[1..].iter().map(|g| g.len()).eq([3, 3, 4]))
}

/// A valid UPU S10 number (shape, check digit, known issuing country). Used by the links, which
/// [`detect`] itself calls, so it must not go through [`detect`].
pub(crate) fn is_s10(normalized: &str) -> bool {
    let b = normalized.as_bytes();
    b.len() == 13
        && b[..2].iter().all(u8::is_ascii_uppercase)
        && b[2..11].iter().all(u8::is_ascii_digit)
        && b[11..].iter().all(u8::is_ascii_uppercase)
        && s10(&normalized[2..10]) == Some(u32::from(b[10] - b'0'))
        && post_for(&normalized[11..]).is_some()
}

fn check_rank(ok: Option<bool>) -> u8 {
    match ok {
        Some(true) => 0,
        None => 1,
        Some(false) => 2,
    }
}

fn is_dash(c: char) -> bool {
    matches!(c, '-' | '\u{2010}'..='\u{2015}' | '\u{2212}')
}

#[derive(Clone, Copy)]
enum Who {
    Ups,
    Usps,
    Fedex,
    Dhl,
    Amazon,
    Ontrac,
    /// The issuing post, from the S10 country code (US = USPS).
    S10,
}

#[derive(Clone, Copy)]
enum Check {
    None,
    /// Upstream `mod10`: letters count as `(code - 3) % 10` (UPS); position `i` counted from 0
    /// takes `evens` when `i` is even and `odds` when odd; `reverse` counts from the right.
    Mod10 { evens: u32, odds: u32, reverse: bool },
    /// The serial as a number, modulo 7.
    Mod7,
    /// Upstream `sum_product_with_weightings_and_modulo`.
    SumProduct { weights: &'static [u32], m1: u32, m2: u32 },
    /// UPU S10: weights 8,6,4,2,3,5,9,7, modulo 11 (remainder 0 gives 5, remainder 1 gives 0).
    S10,
}

/// Which `420`+ZIP routing prefixes a USPS format may carry (upstream look-aheads).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Routing {
    None,
    /// ZIP+4 only when exactly 22 digits follow; ZIP only when 22 or 26 follow.
    ImpbN,
    /// ZIP+4 only when exactly 22 digits follow; ZIP freely.
    ImpbC,
    /// Either, freely.
    Legacy,
}

/// Which part of the matched text the carrier tracks.
#[derive(Clone, Copy)]
enum Part {
    Whole,
    SerialAndCheck,
    Last(usize),
}

struct Format {
    id: &'static str,
    name: &'static str,
    who: Who,
    /// Anchored pattern on the normalised number; `serial` and `check` groups where checked.
    pattern: &'static str,
    check: Check,
    /// Upstream `serial_number_format.prepend_if`: (prefix the serial must start with, text to
    /// put in front when it does not) before the check digit is computed.
    prepend: Option<(&'static str, &'static str)>,
    routing: Routing,
    part: Part,
    /// A distinctive shape (prefix letters, fixed leading digits), not just a run of digits.
    specific: bool,
    /// Match on the input with only whitespace removed (LaserShip `…-1`).
    keep_dash: bool,
}

const FEDEX_11: &[u32] = &[3, 1, 7, 3, 1, 7, 3, 1, 7, 3, 1];
const FEDEX_13: &[u32] = &[1, 7, 3, 1, 7, 3, 1, 7, 3, 1, 7, 3, 1];
const UPS_MOD10: Check = Check::Mod10 { evens: 1, odds: 2, reverse: false };
const USPS_MOD10: Check = Check::Mod10 { evens: 3, odds: 1, reverse: false };

const fn fmt(id: &'static str, name: &'static str, who: Who, pattern: &'static str, check: Check, specific: bool) -> Format {
    Format { id, name, who, pattern, check, prepend: None, routing: Routing::None, part: Part::Whole, specific, keep_dash: false }
}

/// In tie-break order: more distinctive formats first.
static FORMATS: &[Format] = &[
    fmt("s10", "S10 International", Who::S10, r"^[A-Z]{2}(?P<serial>[0-9]{8})(?P<check>[0-9])[A-Z]{2}$", Check::S10, true),
    fmt("ups", "UPS", Who::Ups, r"^1Z(?P<serial>[A-Z0-9]{6}[A-Z0-9]{2}[A-Z0-9]{7})(?P<check>[0-9])$", UPS_MOD10, true),
    fmt("ups_waybill", "UPS Waybill", Who::Ups, r"^[AHJKTV](?P<serial>[0-9]{9})(?P<check>[0-9])$", UPS_MOD10, true),
    fmt("ups_mail_innovations", "UPS Mail Innovations", Who::Ups, r"^MI[0-9]{6}[0-9A-Z]{1,22}$", Check::None, true),
    fmt("amazon_logistics", "Amazon Logistics", Who::Amazon, r"^TB[ACM][0-9]{12}$", Check::None, true),
    Format {
        prepend: Some(("4", "4")),
        ..fmt("ontrac_c", "OnTrac", Who::Ontrac, r"^C(?P<serial>[0-9]{13})(?P<check>[0-9])$", UPS_MOD10, true)
    },
    Format {
        prepend: Some(("5", "5")),
        ..fmt("ontrac_d", "OnTrac D", Who::Ontrac, r"^D(?P<serial>[0-9]{13})(?P<check>[0-9])$", UPS_MOD10, true)
    },
    fmt("lasership_lx", "LaserShip LX", Who::Ontrac, r"^L[AIEHNX][1-3][0-9]{7}$", Check::None, true),
    fmt("lasership_1ls7", "LaserShip 1LS7 (15)", Who::Ontrac, r"^1LS7[12][0-9]{4}[0-9]{6}$", Check::None, true),
    Format {
        keep_dash: true,
        ..fmt("lasership_1ls7_18", "LaserShip 1LS7 (18)", Who::Ontrac, r"^1LS7[12][0-9]{2}01[1-4][0-9]{6}-1$", Check::None, true)
    },
    fmt("lasership_1lscx", "LaserShip 1LSCX (15)", Who::Ontrac, r"^1LSCX[0-9A-Z]{10}$", Check::None, true),
    fmt("dhl_express_piece_id", "DHL Express (Piece ID)", Who::Dhl, r"^J[A-Z]{2,3}[0-9]{9,10}$", Check::None, true),
    // Upstream also requires a digit somewhere in the serial; checked in `build`.
    fmt("dhl_ecommerce", "DHL E-Commerce", Who::Dhl, r"^(?:GM|LX|RX|UV|CN|SG|TH|IN|HK|MY)(?P<serial>[0-9A-Z]{10,39})$", Check::None, true),
    Format {
        routing: Routing::ImpbN,
        check: Check::Mod10 { evens: 3, odds: 1, reverse: true },
        ..fmt(
            "usps_impb_n",
            "USPS IMpb N",
            Who::Usps,
            r"^(?P<serial>94[0-9]{3}(?:9[0-9]{8}(?:[0-9]{15}|[0-9]{11}|[0-9]{7})|[0-8][0-9]{5}(?:[0-9]{14}|[0-9]{10})))(?P<check>[0-9])$",
            Check::None,
            true,
        )
    },
    Format {
        routing: Routing::ImpbC,
        ..fmt(
            "usps_impb_c",
            "USPS IMpb C",
            Who::Usps,
            r"^(?P<serial>(?:92[0-9]{3}9[0-9]{8}(?:[0-9]{11}|[0-9]{7})|93[0-9]{3}[0-8][0-9]{5}(?:[0-9]{14}|[0-9]{10})|95[0-9]{3}(?:9[0-9]{8}(?:[0-9]{11}|[0-9]{7})|[0-8][0-9]{5}(?:[0-9]{14}|[0-9]{10}))))(?P<check>[0-9])$",
            USPS_MOD10,
            true,
        )
    },
    Format {
        routing: Routing::Legacy,
        prepend: Some(("91", "91")),
        ..fmt("usps_legacy", "USPS Legacy", Who::Usps, r"^(?P<serial>(?:91)?[0-9]{2}[0-9]{9}[0-9]{8})(?P<check>[0-9])$", USPS_MOD10, true)
    },
    fmt("usps_20", "USPS 20", Who::Usps, r"^(?P<serial>[0-9]{2}[0-9]{9}[0-9]{8})(?P<check>[0-9])$", USPS_MOD10, false),
    fmt(
        "fedex_ground_96",
        "FedEx Ground 96 (22)",
        Who::Fedex,
        r"^96[0-9]{2}[0-9]{3}(?P<serial>[0-9]{7}[0-9]{7})(?P<check>[0-9])$",
        Check::Mod10 { evens: 1, odds: 3, reverse: false },
        true,
    ),
    Format {
        part: Part::Last(12),
        ..fmt(
            "fedex_ground_gsn",
            "FedEx Ground GSN",
            Who::Fedex,
            r"^96[0-9]{2}[0-9]{5}[0-9]{10}[0-9](?P<serial>[0-9]{13})(?P<check>[0-9])$",
            Check::SumProduct { weights: FEDEX_13, m1: 11, m2: 10 },
            true,
        )
    },
    Format {
        part: Part::Last(12),
        ..fmt(
            "fedex_34",
            "FedEx Express (34)",
            Who::Fedex,
            r"^[0-8][0-9]{14}[0-9]{5}(?P<serial>[0-9]{13})(?P<check>[0-9])$",
            Check::SumProduct { weights: FEDEX_13, m1: 11, m2: 10 },
            false,
        )
    },
    Format {
        part: Part::SerialAndCheck,
        ..fmt(
            "fedex_astra_32",
            "FedEx ASTRA (32)",
            Who::Fedex,
            r"^3[0-9]{15}(?P<serial>[0-9]{11})(?P<check>[0-9])[0-9]{4}$",
            Check::SumProduct { weights: FEDEX_11, m1: 11, m2: 10 },
            false,
        )
    },
    fmt(
        "fedex_12",
        "FedEx Express (12)",
        Who::Fedex,
        r"^(?P<serial>[0-9]{11})(?P<check>[0-9])$",
        Check::SumProduct { weights: FEDEX_11, m1: 11, m2: 10 },
        false,
    ),
    fmt(
        "fedex_ground",
        "FedEx Ground",
        Who::Fedex,
        r"^(?P<serial>[0-9]{14})(?P<check>[0-9])$",
        Check::Mod10 { evens: 1, odds: 3, reverse: false },
        false,
    ),
    fmt("fedex_ground_sscc_18", "FedEx Ground (SSCC-18)", Who::Fedex, r"^[0-9]{2}(?P<serial>[0-9]{15})(?P<check>[0-9])$", USPS_MOD10, false),
    fmt("dhl_express", "DHL Express", Who::Dhl, r"^(?P<serial>[0-9]{9,10})(?P<check>[0-9])$", Check::Mod7, false),
    fmt("dhl_ecommerce_14", "DHL E-Commerce (14)", Who::Dhl, r"^[0-9]{14}$", Check::None, false),
    fmt("amazon_international", "Amazon International", Who::Amazon, r"^[AFC][0-9]{10}$", Check::None, false),
];

fn compiled() -> &'static [Regex] {
    static RE: OnceLock<Vec<Regex>> = OnceLock::new();
    RE.get_or_init(|| FORMATS.iter().map(|f| Regex::new(f.pattern).expect("built-in tracking pattern")).collect())
}

/// The numbers to try a format on: with the routing prefix stripped (ZIP+4 first, then ZIP), then
/// as given. The first one the pattern accepts is the match, as with the greedy upstream groups.
fn candidates(s: &str, routing: Routing) -> Vec<&str> {
    let mut v = Vec::with_capacity(3);
    if routing != Routing::None && s.starts_with("420") && s.bytes().all(|b| b.is_ascii_digit()) {
        let n = s.len();
        let (zip9, zip5) = match routing {
            Routing::ImpbN => (n == 12 + 22, n == 8 + 22 || n == 8 + 26),
            Routing::ImpbC => (n == 12 + 22, n > 8),
            Routing::Legacy => (n > 12, n > 8),
            Routing::None => (false, false),
        };
        if zip9 {
            v.push(&s[12..]);
        }
        if zip5 {
            v.push(&s[8..]);
        }
    }
    v.push(s);
    v
}

fn build(f: &Format, core: &str, caps: &Captures) -> Option<Match> {
    let carrier = match f.who {
        Who::Ups => Carrier::Ups,
        Who::Usps => Carrier::Usps,
        Who::Fedex => Carrier::Fedex,
        Who::Dhl => Carrier::Dhl,
        Who::Amazon => Carrier::AmazonLogistics,
        Who::Ontrac => Carrier::Ontrac,
        Who::S10 => {
            let country = core.get(core.len() - 2..)?;
            match post_for(country)? {
                _ if country == "US" => Carrier::Usps,
                post => Carrier::Other(post.to_string()),
            }
        }
    };
    if f.id == "dhl_ecommerce" && !caps.name("serial")?.as_str().bytes().any(|b| b.is_ascii_digit()) {
        return None;
    }
    let serial = caps.name("serial").map(|m| m.as_str());
    let check = caps.name("check").map(|m| m.as_str());
    let check_digit_ok = match (f.check, serial, check) {
        (Check::None, _, _) => None,
        (rule, Some(serial), Some(check)) => {
            let serial = match f.prepend {
                Some((must_start, add)) if !serial.starts_with(must_start) => format!("{add}{serial}"),
                _ => serial.to_string(),
            };
            Some(verify(rule, &serial, check))
        }
        _ => return None,
    };
    let normalized = match (f.part, serial, check) {
        (Part::SerialAndCheck, Some(s), Some(c)) => format!("{s}{c}"),
        (Part::Last(n), _, _) if core.len() >= n => core[core.len() - n..].to_string(),
        _ => core.to_string(),
    };
    let confidence = match (check_digit_ok, f.specific) {
        (Some(true), true) => Confidence::High,
        (Some(true), false) | (None, true) => Confidence::Medium,
        _ => Confidence::Low,
    };
    let url = tracking_url(&carrier, &normalized);
    Some(Match { carrier, format: f.id, format_name: f.name, normalized, confidence, check_digit_ok, url })
}

fn verify(rule: Check, serial: &str, check: &str) -> bool {
    let Some(want) = check.chars().next().and_then(|c| c.to_digit(10)) else {
        return false;
    };
    match rule {
        Check::None => true,
        Check::Mod10 { evens, odds, reverse } => mod10(serial, evens, odds, reverse) == want,
        Check::Mod7 => mod7(serial) == Some(want),
        Check::SumProduct { weights, m1, m2 } => sum_product(serial, weights, m1, m2) == Some(want),
        Check::S10 => s10(serial) == Some(want),
    }
}

/// Upstream `mod10`. Letters (UPS shipper ids) count as `(code - 3) % 10`.
pub(crate) fn mod10(serial: &str, evens: u32, odds: u32, reverse: bool) -> u32 {
    let values: Vec<u32> = serial.chars().map(|c| c.to_digit(10).unwrap_or_else(|| (c as u32).wrapping_sub(3) % 10)).collect();
    let weighted = |(i, v): (usize, &u32)| v * if i % 2 == 1 { odds } else { evens };
    let total: u32 = if reverse { values.iter().rev().enumerate().map(weighted).sum() } else { values.iter().enumerate().map(weighted).sum() };
    (10 - total % 10) % 10
}

pub(crate) fn mod7(serial: &str) -> Option<u32> {
    serial.chars().try_fold(0u32, |r, c| c.to_digit(10).map(|d| (r * 10 + d) % 7))
}

pub(crate) fn sum_product(serial: &str, weights: &[u32], m1: u32, m2: u32) -> Option<u32> {
    if serial.len() != weights.len() {
        return None;
    }
    let mut total = 0u32;
    for (c, w) in serial.chars().zip(weights) {
        total += c.to_digit(10)? * w;
    }
    Some(total % m1 % m2)
}

pub(crate) fn s10(serial: &str) -> Option<u32> {
    const W: [u32; 8] = [8, 6, 4, 2, 3, 5, 9, 7];
    if serial.len() != W.len() {
        return None;
    }
    let mut total = 0u32;
    for (c, w) in serial.chars().zip(W) {
        total += c.to_digit(10)? * w;
    }
    Some(match total % 11 {
        0 => 5,
        1 => 0,
        r => 11 - r,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (format id, carrier, valid test numbers, invalid test numbers): the upstream
    /// `test_numbers` of each format, verbatim (spacing included).
    fn upstream() -> Vec<(&'static str, Carrier, Vec<&'static str>, Vec<&'static str>)> {
        vec![
            (
                "ups",
                Carrier::Ups,
                vec!["1Z5R89390357567127", "1Z879E930346834440", "1Z410E7W0392751591", "1Z8V92A70367203024", " 1 Z 8 V 9 2 A 7 0 3 6 7 2 0 3 0 2 4 ", "1ZXX3150YW44070023"],
                vec!["2Z5R89390357567127", "1A5R89390357567127", "1Z1111111111111111"],
            ),
            (
                "ups_waybill",
                Carrier::Ups,
                vec!["K1506235620", "K 150 623 562 0", "K2479825491", "J4603636537", "V0490119172", "V0431105627"],
                vec!["K1506235622", "K2479825492", "J4603636538", "V0411335627", "V0423305841"],
            ),
            ("usps_20", Carrier::Usps, vec!["0307 1790 0005 2348 3741", " 0 3 0 7   1 7 9 0   0 0 0 5   2 3 4 8   3 7 4 1 ", "7112 3456 7891 2345 6787"], vec!["0307 1790 0005 2348 3742"]),
            (
                "usps_impb_n",
                Carrier::Usps,
                vec![
                    "420787459400111206206406260787",
                    "9400111206206406260787",
                    "9400 1112 0108 0805 4830 16",
                    "9405803699300124287899",
                    "9434611206206406227577",
                    "9434611206206407667136",
                    "9400111206206407628746",
                    "9400111206206407628845",
                ],
                vec!["9434611206206407667131", "9434611306206407667222", "2334611306206407667222"],
            ),
            ("usps_legacy", Carrier::Usps, vec!["420 22153 9101026837331000039521", "9101 1234 5678 9000 0000 13", "7196 9010 7560 0307 7385"], vec!["9101 1234 5678 9000 0000 14", "7196 9010 7560 0307 7386"]),
            (
                "usps_impb_c",
                Carrier::Usps,
                vec![
                    "4201002334249200190132607600833457",
                    "4201028200009261290113185417468510",
                    " 4 2 0 1 0 2 8 2 0 0 0 0 9 2 6 1 2 9 0 1 1 3 1 8 5 4 1 7 4 6 8 5 1 0 ",
                    "9505 5110 6960 5048 6006 24",
                    "92748931507708513018050063",
                    "92001903060085300042901077",
                    "9361 2898 7870 0317 6337 95",
                    "9261292700768711948021",
                    "420 11213 92 6129098349792366623 8",
                    "92 6129098349792366623 8",
                    "420902459261290336128704042634",
                    "420941179261290336128704062441",
                    "420926029261290336128704067248",
                    "420902729261290336128704124163",
                    "420950549261290336128704133837",
                    "420193809261290336128704280838",
                    "420900469261290336128704216936",
                ],
                vec!["61299998820821171811", "9200000000000000000000", "420000000000000000000000000000", "420000009200000000000000000000", "4201028200009261290113185417468511"],
            ),
            ("fedex_12", Carrier::Fedex, vec!["986578788855", "477179081230", "799531274483", "790535312317", " 7 9 0 5 3 5 3 1 2 3 1 7 ", "974367662710"], vec!["996578788855"]),
            (
                "fedex_34",
                Carrier::Fedex,
                vec![
                    "1001921334250001000300779017972697",
                    "1001921380360001000300639585804382",
                    "1001901781990001000300617767839437",
                    " 1 0 0 1 9 0 1 7 8 1 9 9 0 0 0 1 0 0 0 3 0 0 6 1 7 7 6 7 8 3 9 4 3 7 ",
                    "1002297871540001000300790695517286",
                    "1027590111820004833500785458233610",
                    "1195266473930007521100871079919940",
                    "1 1 9 52 6 64739 3000 75211 00 8710 799 199 40",
                    "1195271874060007521100871140316925",
                    "1195583874210007521100871140316936",
                ],
                vec!["1001901781990001000300617767839438"],
            ),
            (
                "fedex_astra_32",
                Carrier::Fedex,
                vec!["32971514560102447849175802862014", "32971510360102447848540980802018", "32971508360102447847941133172013", "33810799560000004380417923803212", "3 29715 145 6010244 784917580286 2014"],
                vec!["32971514560102447849175802852014", "3297151456010244784917580286201"],
            ),
            ("fedex_ground", Carrier::Fedex, vec!["0414 4176 0228 964", "5682 8361 0012 000", " 5 6 8 2   8 3 6 1   0 0 1 2   0 0 0 ", "5682 8361 0012 734"], vec!["5682 8361 0012 732"]),
            ("fedex_ground_sscc_18", Carrier::Fedex, vec!["00 0123 4500 0000 0027", " 0 0   0 1 2 3   4 5 0 0   0 0 0 0   0 0 2 7 "], vec!["000000000000000001"]),
            ("fedex_ground_96", Carrier::Fedex, vec!["9611020987654312345672", " 9 6 1 1 0 2 0 9 8 7 6 5 4 3 1 2 3 4 5 6 7 2 "], vec!["9600000000000000000001"]),
            (
                "fedex_ground_gsn",
                Carrier::Fedex,
                vec![
                    "9622001900000000000000776632517510",
                    "9622001560000000000000794808390594",
                    "9622001560001234567100794808390594",
                    " 9 6 2 2 0 0 1 5 6 0 0 0 1 2 3 4 5 6 7 1 0 0 7 9 4 8 0 8 3 9 0 5 9 4 ",
                    "9632001560123456789900794808390594",
                ],
                vec!["9622001560001234567100794808390595", "9622001560001234567100794808390597"],
            ),
            ("dhl_express", Carrier::Dhl, vec!["3318810025", "73891051146", "8487135506", "1099255990", "3821724944", "3318810036", "3318810014"], vec!["3318810010", "3318810034", "3318810011"]),
            ("dhl_express_piece_id", Carrier::Dhl, vec!["JJD0099999999", "JVGL0999999990"], vec!["XJD0099999998"]),
            (
                "dhl_ecommerce",
                Carrier::Dhl,
                vec!["GM2951173225174494", "GM 2 9 5 117 32 25 1 7 44 9 4", "GM295117494011169042", "GM9E44608A27984866BA2D"],
                vec!["GS295117494011169041", "GR295117494011169045", "AAAAAAAAAAAAAAAAAA", "ABCDEFGHILJKLMNOPQ", "ABCDEFGHILJKLMNOPQRSTU1234567890"],
            ),
            (
                "dhl_ecommerce_14",
                Carrier::Dhl,
                vec!["60120172242323", "5108 7693037816", "60120174971147"],
                vec!["A60120172242323", "60120172242323B", "160120172242323", "6012017224232301", "601201722X2323", "GS295117494011169041", "GR295117494011169045"],
            ),
            ("amazon_logistics", Carrier::AmazonLogistics, vec!["TBA000000000000", "TBA010000000000", "TBC 000000000000", "TBM502887274000"], vec!["TBA50288727400A", "000000000000000", "000000000000", "TBB000000000000"]),
            ("amazon_international", Carrier::AmazonLogistics, vec!["C1004444443", "C1004444444"], vec!["D1234567890"]),
            ("ontrac_c", Carrier::Ontrac, vec!["C11031500001879", "C 110 31 500 00187 9", "C10999911320231", "C11121552953069", "C11121553156000", "C11121552829468"], vec!["C10000000000000", "C11031500001889"]),
            ("ontrac_d", Carrier::Ontrac, vec!["D10011354453707", "D10011345983010", "D 100 113 459 830 10", "D10011342332145"], vec!["D10011345983012", "D10011342332144"]),
            (
                "lasership_lx",
                Carrier::Ontrac,
                vec![
                    "LX17635036", "LX 176 35035", "LX17635034", "LI 129 79072", "LI12976442", "LA28376237", "LA28372694", "LH13830790", "LH13816137", "LH13820469", "LH13831034", "LH13821737", "LH13820881", "LH13812209",
                    "LH13800911", "LH13795254", "LE10917377", "LE10913900", "LE10913753", "LN30083672",
                ],
                vec!["LX9763503N", "LH9176350N6", "XA17635036", "L A 9 7 6 3 5 0 3 6 "],
            ),
            ("lasership_1ls7", Carrier::Ontrac, vec!["1LS717793482164", "1LS724505321754", "1LS720000000000", " 1 L S 7 2 0 0 0 0 0 0 0 0 0 0 "], vec!["1LX734505321754"]),
            ("lasership_1ls7_18", Carrier::Ontrac, vec!["1LS7119013618127-1", " 1 L S 7 1 1 9 0 1 3 6 1 8 1 2 7 - 1 "], vec!["1LS7119013618127-2"]),
            ("lasership_1lscx", Carrier::Ontrac, vec!["1LS CX VE00 58631Y", "1LSCXVE005BUEFX"], vec!["1LSCZVE0058631Y"]),
            ("s10", Carrier::Other("Royal Mail Group plc".into()), vec!["RB123456785GB"], vec!["RB123456786US", "RB123456785XX"]),
            ("s10", Carrier::Usps, vec!["RB123456785US"], vec![]),
            ("s10", Carrier::Other("Correios de Cabo Verde".into()), vec!["RB123456785CV"], vec![]),
        ]
    }

    #[test]
    fn every_pattern_compiles_and_ids_are_unique() {
        assert_eq!(compiled().len(), FORMATS.len());
        let ids: HashSet<_> = FORMATS.iter().map(|f| f.id).collect();
        assert_eq!(ids.len(), FORMATS.len());
    }

    #[test]
    fn upstream_valid_numbers_are_found_with_a_good_check_digit() {
        for (format, carrier, valid, _) in upstream() {
            for n in valid {
                let all = detect(n);
                let m = all.iter().find(|m| m.format == format).unwrap_or_else(|| panic!("{format}: {n:?} not detected; got {all:?}"));
                assert_ne!(m.check_digit_ok, Some(false), "{format}: {n:?}");
                assert_eq!(m.carrier, carrier, "{format}: {n:?}");
            }
        }
    }

    #[test]
    fn upstream_invalid_numbers_never_pass_as_that_format() {
        for (format, _, _, invalid) in upstream() {
            for n in invalid {
                let bad = detect(n).into_iter().find(|m| m.format == format && m.check_digit_ok != Some(false));
                assert!(bad.is_none(), "{format}: {n:?} accepted as {bad:?}");
            }
        }
    }

    #[test]
    fn upstream_valid_numbers_rank_their_own_carrier_first() {
        for (format, carrier, valid, _) in upstream() {
            for n in valid {
                let first = detect(n).into_iter().find(|m| m.check_digit_ok != Some(false)).unwrap_or_else(|| panic!("{format}: {n:?}"));
                assert_eq!(first.carrier, carrier, "{format}: {n:?} first was {first:?}");
                // The best match is that one, unless it is only a Low guess (no match on its own).
                match detect_best(n) {
                    Some(best) => assert_eq!(best, first, "{format}: {n:?}"),
                    None => assert_eq!(first.confidence, Confidence::Low, "{format}: {n:?}"),
                }
            }
        }
    }

    #[test]
    fn check_digit_algorithms() {
        assert_eq!(mod10("5R8939035756712", 1, 2, false), 7); // UPS, letters included
        assert_eq!(mod10("0307179000052348374", 3, 1, false), 1); // USPS 20
        assert_eq!(mod10("940011120620640626078", 3, 1, true), 7); // IMpb N, counted from the right
        assert_eq!(mod10("41103150000187", 1, 2, false), 9); // OnTrac with its 4 prepended
        assert_eq!(mod7("331881002"), Some(5));
        assert_eq!(mod7("7389105114"), Some(6));
        assert_eq!(mod7("12a"), None);
        assert_eq!(sum_product("98657878885", FEDEX_11, 11, 10), Some(5));
        assert_eq!(sum_product("0077901797269", FEDEX_13, 11, 10), Some(7));
        assert_eq!(sum_product("123", FEDEX_11, 11, 10), None);
        assert_eq!(s10("12345678"), Some(5));
        assert_eq!(s10("1234567"), None);
    }

    #[test]
    fn normalisation() {
        assert_eq!(normalize(" 1z 5r8-939\u{2013}0357567127\t"), "1Z5R89390357567127");
        let m = detect_best("1z5r89390357567127").unwrap();
        assert_eq!(m.normalized, "1Z5R89390357567127");
        assert_eq!(m.confidence, Confidence::High);
        assert_eq!(m.check_digit_ok, Some(true));
    }

    #[test]
    fn usps_routing_prefix_is_dropped() {
        let m = detect_best("420 11213 92 6129098349792366623 8").unwrap();
        assert_eq!(m.format, "usps_impb_c");
        assert_eq!(m.normalized, "9261290983497923666238");
        let m = detect_best("4201028200009261290113185417468510").unwrap();
        assert_eq!(m.normalized, "9261290113185417468510");
        assert_eq!(detect_best("420787459400111206206406260787").unwrap().normalized, "9400111206206406260787");
    }

    #[test]
    fn usps_with_routing_outranks_a_fedex_34_that_also_checks_out() {
        // This 34-digit USPS barcode also passes FedEx's 34-digit check digit; the distinctive
        // 420+ZIP+92 shape wins.
        let all = detect("4201028200009261290113185417468510");
        assert_eq!(all[0].carrier, Carrier::Usps);
        assert_eq!(all[0].confidence, Confidence::High);
        let fedex = all.iter().find(|m| m.carrier == Carrier::Fedex).unwrap();
        assert_eq!(fedex.check_digit_ok, Some(true));
        assert_eq!(fedex.confidence, Confidence::Medium);
    }

    #[test]
    fn fedex_long_barcodes_reduce_to_a_valid_12_digit_number() {
        for (n, want) in [("1001921334250001000300779017972697", "779017972697"), ("32971514560102447849175802862014", "784917580286"), ("9622001900000000000000776632517510", "776632517510")] {
            let m = detect_best(n).unwrap();
            assert_eq!(m.normalized, want, "{n}");
            let twelve = detect(want).into_iter().find(|m| m.format == "fedex_12").unwrap();
            assert_eq!(twelve.check_digit_ok, Some(true), "{want}");
        }
    }

    #[test]
    fn s10_international() {
        let m = detect_best("EA123456785US").unwrap();
        assert_eq!((m.carrier.clone(), m.format, m.confidence), (Carrier::Usps, "s10", Confidence::High));
        // The task's example shape with a wrong check digit: found, but flagged.
        let all = detect("EA123456789US");
        assert_eq!(all[0].format, "s10");
        assert_eq!(all[0].check_digit_ok, Some(false));
        assert_eq!(all[0].confidence, Confidence::Low);
        assert!(detect_best("EA123456789US").is_none());
        let cn = detect("LX123456785CN");
        assert_eq!(cn[0].carrier, Carrier::Other("China Post".into()));
        // Also fits DHL eCommerce's LX prefix, without a check digit: ranked below.
        assert!(cn.iter().any(|m| m.format == "dhl_ecommerce"));
        assert!(detect("RB123456785XX").iter().all(|m| m.format != "s10"));
    }

    #[test]
    fn s10_country_table_is_sorted_and_complete() {
        assert!(crate::s10_countries::S10_POSTS.windows(2).all(|w| w[0].0 < w[1].0));
        assert_eq!(crate::s10_countries::S10_POSTS.len(), 191);
        assert_eq!(post_for("US"), Some("United States Postal Service"));
        assert_eq!(post_for("ZZ"), None);
    }

    #[test]
    fn ups_mail_innovations() {
        let m = detect_best("MI012352ZS16187761").unwrap();
        assert_eq!((m.carrier, m.format, m.check_digit_ok, m.confidence), (Carrier::Ups, "ups_mail_innovations", None, Confidence::Medium));
    }

    #[test]
    fn plain_digit_runs_are_never_high_and_low_alone_is_no_match() {
        let m = detect_best("986578788855").unwrap();
        assert_eq!((m.format, m.confidence), ("fedex_12", Confidence::Medium));
        // Any 14 digits fit DHL eCommerce (14), and C + 10 digits Amazon International: listed as
        // Low guesses, but not a match on their own.
        for (n, format) in [("60120172242323", "dhl_ecommerce_14"), ("C1004444443", "amazon_international")] {
            let all = detect(n);
            assert_eq!((all[0].format, all[0].confidence), (format, Confidence::Low), "{n}");
            assert_eq!(detect_best(n), None, "{n}");
        }
    }

    #[test]
    fn phone_and_order_number_layouts_are_not_tracking_numbers() {
        for n in [
            "212-555-0125",
            "(212) 555-0125",
            "+1 212 555 0125",
            "+1 (212) 555-0125",
            "1 (212) 555-0125",
            "212.555.0125",
            "212 555 0125",
            "1-212-555-0125",
            "1 212 555 0125",
            "212\u{2013}555\u{2013}0125",
            "+44 20 7946 0958",
            "12-34567-89012",
            "112-1234567-1234567",
        ] {
            assert_eq!(detect(n), vec![], "{n}");
        }
        // Bare digits are a DHL Express waybill's own layout, so they still count.
        assert_eq!(detect_best("2125550125").map(|m| m.format), Some("dhl_express"));
        // A distinctive shape survives dashes: they rule out plain digit runs only.
        let m = detect_best("9400-1112-0620-6406-2607-87").unwrap();
        assert_eq!((m.carrier, m.confidence), (Carrier::Usps, Confidence::High));
    }

    #[test]
    fn same_carrier_and_number_is_reported_once() {
        // Fits both USPS 20 (wrong check) and USPS Legacy (right check, with 91 in front).
        let all = detect("7196 9010 7560 0307 7385");
        assert_eq!(all.iter().filter(|m| m.carrier == Carrier::Usps).count(), 1);
        assert_eq!(all[0].format, "usps_legacy");
    }

    #[test]
    fn junk_finds_nothing() {
        for junk in ["", "hello", "1234", "1Z", "not a tracking number at all", &"9".repeat(80), "1Z5R8939/0357567127", "<script>"] {
            assert!(detect_best(junk).is_none(), "{junk}");
        }
        assert!(detect(&"9".repeat(80)).is_empty());
    }

    #[test]
    fn matches_carry_their_link() {
        let m = detect_best("1Z5R89390357567127").unwrap();
        assert_eq!(m.url.as_deref(), Some("https://www.ups.com/track?loc=en_US&tracknum=1Z5R89390357567127"));
        let m = detect_best("1LS7119013618127-1").unwrap();
        assert_eq!(m.normalized, "1LS7119013618127-1");
        assert_eq!(m.url.as_deref(), Some("https://www.ontrac.com/tracking/?number=1LS7119013618127-1"));
    }
}
