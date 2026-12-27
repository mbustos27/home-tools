//! Prices as integer cents: hundredths of the currency's major unit, for every currency (so 1,200
//! yen is 120000), matching `shop_core::model::Cents`. Never f64 beyond reading a JSON number.

use serde_json::Value;
use shop_core::model::Cents;

/// The largest price accepted (a hundred million in the major unit); anything above is junk.
const MAX_CENTS: Cents = 10_000_000_000;

/// A decimal price as a page writes it: "59.99", "59", "$1,299.00", "59,99", "1.299,00 €".
/// `None` for no digits, a negative or zero price, or nonsense.
pub fn parse_decimal(text: &str) -> Option<Cents> {
    let t = text.trim();
    if t.starts_with('-') {
        return None;
    }
    let kept: String = t.chars().filter(|c| c.is_ascii_digit() || *c == '.' || *c == ',').collect();
    if !kept.bytes().any(|b| b.is_ascii_digit()) {
        return None;
    }
    // The digits must be one run: "59.99 or 69.99" is two prices, not one.
    let first = t.find(|c: char| c.is_ascii_digit())?;
    let last = t.rfind(|c: char| c.is_ascii_digit())?;
    if t[first..=last].chars().any(|c| !(c.is_ascii_digit() || c == '.' || c == ',' || c == ' ' || c == '\u{a0}' || c == '\'')) {
        return None;
    }
    let (dot, comma) = (kept.rfind('.'), kept.rfind(','));
    let decimal_sep = match (dot, comma) {
        (Some(d), Some(c)) => Some(if d > c { '.' } else { ',' }),
        (Some(_), None) => (kept.matches('.').count() == 1).then_some('.'),
        (None, Some(c)) => {
            let after = kept.len() - c - 1;
            (kept.matches(',').count() == 1 && (1..=2).contains(&after)).then_some(',')
        }
        (None, None) => None,
    };
    let (int, frac) = match decimal_sep {
        Some(sep) => {
            let at = kept.rfind(sep)?;
            (kept[..at].replace(['.', ','], ""), kept[at + 1..].to_string())
        }
        None => (kept.replace(['.', ','], ""), String::new()),
    };
    if int.len() > 12 || frac.contains(['.', ',']) {
        return None;
    }
    let whole: i64 = if int.is_empty() { 0 } else { int.parse().ok()? };
    let digits: Vec<u32> = frac.chars().filter_map(|c| c.to_digit(10)).collect();
    let mut cents = whole * 100 + i64::from(*digits.first().unwrap_or(&0)) * 10 + i64::from(*digits.get(1).unwrap_or(&0));
    if digits.get(2).is_some_and(|d| *d >= 5) {
        cents += 1;
    }
    (cents > 0 && cents <= MAX_CENTS).then_some(cents)
}

/// A price from JSON-LD or similar: a number (59.99) or a string ("59.99").
pub fn from_json(v: &Value) -> Option<Cents> {
    match v {
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                return (i > 0 && i <= MAX_CENTS / 100).then_some(i * 100);
            }
            let f = n.as_f64()?;
            let c = (f * 100.0).round();
            (f.is_finite() && c > 0.0 && c <= MAX_CENTS as f64).then_some(c as Cents)
        }
        Value::String(s) => parse_decimal(s),
        _ => None,
    }
}

/// An amount in the currency's minor units (WooCommerce, UCP) as cents. `minor_unit` is the
/// number of decimals the currency uses (2 for USD, 0 for JPY, 3 for KWD).
pub fn minor_to_cents(amount: i64, minor_unit: u32) -> Option<Cents> {
    if amount < 0 || minor_unit > 6 {
        return None;
    }
    let c = if minor_unit <= 2 {
        amount.checked_mul(10_i64.pow(2 - minor_unit))?
    } else {
        let div = 10_i64.pow(minor_unit - 2);
        // Rounds half up; an amount so large the rounding overflows is no price at all.
        amount.checked_add(div / 2)? / div
    };
    (c <= MAX_CENTS).then_some(c)
}

/// An integer in minor units from a JSON number or a string of digits.
pub fn json_int(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => {
            let s = s.trim();
            (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) && s.len() <= 15).then(|| s.parse().ok()).flatten()
        }
        _ => None,
    }
}

/// "59.99" from 5999.
pub fn show(c: Cents) -> String {
    let sign = if c < 0 { "-" } else { "" };
    let a = c.unsigned_abs();
    format!("{sign}{}.{:02}", a / 100, a % 100)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn decimals_in_the_forms_pages_write_them() {
        assert_eq!(parse_decimal("59.99"), Some(5999));
        assert_eq!(parse_decimal("59"), Some(5900));
        assert_eq!(parse_decimal(" $1,299.00 "), Some(129_900));
        assert_eq!(parse_decimal("59,99"), Some(5999));
        assert_eq!(parse_decimal("1.299,50 €"), Some(129_950));
        assert_eq!(parse_decimal("1,299"), Some(129_900), "a comma before three digits is a thousands separator");
        assert_eq!(parse_decimal("12.5"), Some(1250));
        assert_eq!(parse_decimal("59.995"), Some(6000), "a third decimal rounds");
        assert_eq!(parse_decimal("0.00"), None, "zero is 'no price', not free");
        assert_eq!(parse_decimal("-5"), None);
        assert_eq!(parse_decimal("call us"), None);
        assert_eq!(parse_decimal("59.99 or 69.99"), None, "two numbers are not one price");
        assert_eq!(parse_decimal("9999999999999.00"), None);
    }

    #[test]
    fn json_numbers_and_strings() {
        assert_eq!(from_json(&json!(59.99)), Some(5999));
        assert_eq!(from_json(&json!(60)), Some(6000));
        assert_eq!(from_json(&json!("60.10")), Some(6010));
        assert_eq!(from_json(&json!(0)), None);
        assert_eq!(from_json(&json!(null)), None);
        assert_eq!(json_int(&json!("5999")), Some(5999));
        assert_eq!(json_int(&json!("59.99")), None);
    }

    // Review 1, #17: a hostile amount is "no price", never an overflow panic.
    #[test]
    fn huge_minor_amounts_are_refused_not_overflowed() {
        for unit in 0..=6 {
            assert_eq!(minor_to_cents(i64::MAX, unit), None, "{unit}");
            assert_eq!(minor_to_cents(i64::MAX - 1, unit), None, "{unit}");
        }
        assert_eq!(minor_to_cents(i64::MAX, 7), None);
        assert_eq!(json_int(&json!(i64::MAX)).and_then(|a| minor_to_cents(a, 3)), None);
    }

    #[test]
    fn minor_units_become_cents() {
        assert_eq!(minor_to_cents(5999, 2), Some(5999));
        assert_eq!(minor_to_cents(1200, 0), Some(120_000));
        assert_eq!(minor_to_cents(12_345, 3), Some(1235));
        assert_eq!(minor_to_cents(-1, 2), None);
        assert_eq!(minor_to_cents(12_355, 3), Some(1236), "half rounds up");
        assert_eq!(show(5999), "59.99");
        assert_eq!(show(5), "0.05");
    }
}
