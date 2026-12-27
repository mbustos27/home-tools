//! An append-only record of what was recommended and what you said you bought or
//! returned, so the next check knows what is already on its way or owned.
//!
//! One JSON object per line. Lines are only ever appended; nothing is rewritten.
//! There are deliberately no fields for order numbers, cards or addresses.

use serde::{Deserialize, Serialize};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Event {
    Recommended,
    Bought,
    Returned,
    /// Put into service somewhere (e.g. brackets fitted in another enclosure), so no
    /// longer spare. Counts like a return.
    Used,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub date: String,
    pub event: Event,
    pub title: String,
    /// Accessory kind (e.g. `bracket-2.5-to-3.5`) so the checks can count it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default = "one")]
    pub qty: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

fn one() -> u32 {
    1
}

#[derive(Debug, Clone, Default)]
pub struct Ledger {
    pub entries: Vec<Entry>,
}

impl Ledger {
    /// A missing file is an empty ledger. A line that doesn't parse is an error with
    /// its line number, not something to skip silently: a skipped "bought" line would
    /// make the tool recommend buying it again.
    pub fn load(path: &Path) -> Result<Ledger, String> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Ledger::default()),
            Err(e) => return Err(format!("can't read {}: {e}", path.display())),
        };
        Ledger::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Ledger, String> {
        let mut entries = Vec::new();
        for (i, line) in text.lines().enumerate() {
            let line = line.trim().trim_start_matches('\u{feff}');
            if line.is_empty() {
                continue;
            }
            let entry: Entry =
                serde_json::from_str(line).map_err(|e| format!("line {}: {e}", i + 1))?;
            entries.push(entry);
        }
        Ok(Ledger { entries })
    }

    pub fn append(path: &Path, entry: &Entry) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
        }
        let mut line = serde_json::to_string(entry).map_err(|e| e.to_string())?;
        line.push('\n');
        // A file saved by an editor may lack its final newline; start a fresh line
        // rather than gluing this entry onto the last one.
        if !ends_with_newline(path)? {
            line.insert(0, '\n');
        }
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(|e| format!("can't open {}: {e}", path.display()))?;
        // One write call per entry, so concurrent appends don't interleave mid-line.
        f.write_all(line.as_bytes()).map_err(|e| format!("can't write {}: {e}", path.display()))
    }

    /// Bought minus returned minus used, for one accessory kind. Never below zero.
    pub fn owned_qty(&self, kind: &str) -> u32 {
        clamp(
            self.entries
                .iter()
                .filter(|e| e.kind.as_deref().is_some_and(|k| k.eq_ignore_ascii_case(kind)))
                .map(signed_qty)
                .sum(),
        )
    }

    /// Whether the ledger says this exact product (by ASIN or model) was bought and
    /// not returned.
    pub fn owns_product(&self, asin: Option<&str>, model: Option<&str>) -> bool {
        let n: i64 = self
            .entries
            .iter()
            .filter(|e| matches_id(asin, e.asin.as_deref()) || matches_id(model, e.model.as_deref()))
            .map(signed_qty)
            .sum();
        n > 0
    }
}

fn signed_qty(e: &Entry) -> i64 {
    match e.event {
        Event::Bought => i64::from(e.qty),
        Event::Returned | Event::Used => -i64::from(e.qty),
        Event::Recommended => 0,
    }
}

fn clamp(n: i64) -> u32 {
    u32::try_from(n.max(0)).unwrap_or(u32::MAX)
}

fn ends_with_newline(path: &Path) -> Result<bool, String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(true),
        Err(e) => return Err(format!("can't read {}: {e}", path.display())),
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    if len == 0 {
        return Ok(true);
    }
    let mut last = [0u8; 1];
    f.seek(SeekFrom::End(-1))
        .and_then(|_| f.read_exact(&mut last))
        .map_err(|e| format!("can't read {}: {e}", path.display()))?;
    Ok(last[0] == b'\n')
}

/// Model numbers and ASINs compared loosely: case, spaces and punctuation are
/// ignored, and leading brand *words* may be dropped ("DataBay D4--100200A" is
/// "D4-100200A"). Only whole words made of letters count as a brand, so a
/// revision or pack prefix ("V2-100200A", "2PK-UE300C") is a different product.
pub(crate) fn matches_id(a: Option<&str>, b: Option<&str>) -> bool {
    let norm = |s: &str| s.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase()).collect::<String>();
    // The id itself, then the id with each leading all-letter word removed.
    let forms = |s: &str| {
        let words: Vec<&str> = s.split_whitespace().collect();
        let mut out = vec![norm(s)];
        for skip in 1..words.len() {
            if !words[skip - 1].chars().all(|c| c.is_ascii_alphabetic()) {
                break;
            }
            out.push(norm(&words[skip..].join(" ")));
        }
        out.retain(|f| f.len() >= 4 || f.len() == norm(s).len());
        out
    };
    match (a, b) {
        (Some(a), Some(b)) => {
            let (fa, fb) = (forms(a), forms(b));
            fa.iter().any(|x| !x.is_empty() && fb.contains(x))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(event: Event, kind: Option<&str>, qty: u32) -> Entry {
        Entry {
            date: "2026-10-24".into(),
            event,
            title: "brackets".into(),
            kind: kind.map(str::to_string),
            qty,
            price: None,
            asin: None,
            model: None,
            note: None,
        }
    }

    #[test]
    fn counts_bought_minus_returned() {
        let l = Ledger {
            entries: vec![
                entry(Event::Bought, Some("bracket-2.5-to-3.5"), 4),
                entry(Event::Recommended, Some("bracket-2.5-to-3.5"), 4),
                entry(Event::Returned, Some("BRACKET-2.5-TO-3.5"), 1),
                entry(Event::Bought, Some("cable-usb-c"), 1),
            ],
        };
        assert_eq!(l.owned_qty("bracket-2.5-to-3.5"), 3);
        assert_eq!(l.owned_qty("cable-usb-c"), 1);
        assert_eq!(l.owned_qty("power-adapter"), 0);
    }

    #[test]
    fn used_counts_like_a_return_and_huge_totals_dont_wrap() {
        let l = Ledger {
            entries: vec![
                entry(Event::Bought, Some("b"), 4),
                entry(Event::Used, Some("b"), 4),
                entry(Event::Bought, Some("big"), u32::MAX),
                entry(Event::Bought, Some("big"), 1),
            ],
        };
        assert_eq!(l.owned_qty("b"), 0);
        assert_eq!(l.owned_qty("big"), u32::MAX);
    }

    #[test]
    fn typos_in_a_ledger_line_are_refused() {
        let err = Ledger::parse("{\"date\":\"2026-10-24\",\"event\":\"bought\",\"title\":\"a\",\"qyt\":4}").unwrap_err();
        assert!(err.contains("qyt"), "{err}");
    }

    #[test]
    fn append_after_a_missing_final_newline_starts_a_new_line() {
        let dir = std::env::temp_dir().join(format!("buy-check-nl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ledger.jsonl");
        std::fs::write(&path, "{\"date\":\"2026-10-24\",\"event\":\"bought\",\"title\":\"a\",\"kind\":\"k\"}").unwrap();
        Ledger::append(&path, &entry(Event::Bought, Some("k"), 2)).unwrap();
        let l = Ledger::load(&path).unwrap();
        assert_eq!(l.owned_qty("k"), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn returns_never_go_negative() {
        let l = Ledger { entries: vec![entry(Event::Returned, Some("x"), 5)] };
        assert_eq!(l.owned_qty("x"), 0);
    }

    #[test]
    fn a_broken_line_is_an_error_not_a_skip() {
        let err = Ledger::parse("{\"date\":\"2026-10-24\",\"event\":\"bought\",\"title\":\"a\"}\n{oops\n")
            .unwrap_err();
        assert!(err.starts_with("line 2"), "{err}");
    }

    #[test]
    fn append_then_load_round_trips() {
        let dir = std::env::temp_dir().join(format!("buy-check-ledger-{}", std::process::id()));
        let path = dir.join("ledger.jsonl");
        let _ = std::fs::remove_file(&path);
        let e = entry(Event::Bought, Some("bracket-2.5-to-3.5"), 4);
        Ledger::append(&path, &e).unwrap();
        Ledger::append(&path, &e).unwrap();
        let l = Ledger::load(&path).unwrap();
        assert_eq!(l.entries.len(), 2);
        assert_eq!(l.owned_qty("bracket-2.5-to-3.5"), 8);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn owns_product_by_asin_or_model() {
        let mut e = entry(Event::Bought, None, 1);
        e.asin = Some("B0EXAMPL01".into());
        let l = Ledger { entries: vec![e] };
        assert!(l.owns_product(Some("b0exampl01"), None));
        assert!(!l.owns_product(Some("B000000000"), None));
        assert!(!l.owns_product(None, None));
    }

    #[test]
    fn ids_match_loosely_but_not_by_accident() {
        assert!(matches_id(Some("DataBay D4--100200A"), Some("d4-100200a")));
        assert!(matches_id(Some("B0EXAMPL01"), Some("b0exampl01")));
        assert!(!matches_id(Some("D4-100200C"), Some("D4-100200A")));
        assert!(!matches_id(Some("XA1"), Some("1")), "short codes need an exact match");
        assert!(!matches_id(Some("--"), Some("--")));
        assert!(!matches_id(Some("V2-100200A"), Some("100200A")), "a revision prefix is another product");
        assert!(!matches_id(Some("2PK-UE300C"), Some("UE300C")));
        assert!(!matches_id(Some("4-Bay Enclosure"), Some("Enclosure")));
        assert!(matches_id(Some("DOCKMATE DataBay D4-100200A"), Some("DataBay D4--100200A")));
    }
}
