//! Money in integer cents: percentage discounts with cent rounding, and display.

use crate::model::Cents;

/// The discount `pct`% takes off `price`, rounded half-up to the cent. `pct` above 100 counts
/// as 100; a negative price gives 0.
pub fn pct_off(price: Cents, pct: u8) -> Cents {
    if price <= 0 {
        return 0;
    }
    let pct = i128::from(pct.min(100));
    let off = (i128::from(price) * pct + 50) / 100;
    Cents::try_from(off).unwrap_or(price)
}

/// `price` after a `pct`% discount, rounded to the cent (the discount is rounded, not the result).
pub fn after_pct_off(price: Cents, pct: u8) -> Cents {
    price - pct_off(price, pct)
}

/// `$1,234.56` for USD, `1,234.56 EUR` for other currencies, `1,234.56 (currency not stated)` for
/// [`CURRENCY_NOT_STATED`](crate::model::CURRENCY_NOT_STATED), with a leading `-` when negative.
pub fn format_cents(cents: Cents, currency: &str) -> String {
    let neg = cents < 0;
    let abs = cents.unsigned_abs();
    let whole = abs / 100;
    let frac = abs % 100;
    let digits = whole.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    let sign = if neg { "-" } else { "" };
    if currency.eq_ignore_ascii_case("USD") {
        format!("{sign}${grouped}.{frac:02}")
    } else if currency.eq_ignore_ascii_case(crate::model::CURRENCY_NOT_STATED) {
        format!("{sign}{grouped}.{frac:02} (currency not stated)")
    } else {
        format!("{sign}{grouped}.{frac:02} {}", currency.to_ascii_uppercase())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_rounding_matches_the_lamp9_case() {
        // $50.89 less 15% = $43.26 ($7.6335 off rounds to $7.63).
        assert_eq!(pct_off(5089, 15), 763);
        assert_eq!(after_pct_off(5089, 15), 4326);
        // Half a cent rounds up.
        assert_eq!(pct_off(150, 1), 2); // 1.5 cents
        assert_eq!(pct_off(149, 1), 1);
        assert_eq!(after_pct_off(5900, 0), 5900);
        assert_eq!(after_pct_off(5900, 100), 0);
        assert_eq!(after_pct_off(5900, 255), 0);
        assert_eq!(pct_off(-5, 10), 0);
        assert_eq!(pct_off(Cents::MAX, 100), Cents::MAX);
    }

    #[test]
    fn formatting() {
        assert_eq!(format_cents(4326, "USD"), "$43.26");
        assert_eq!(format_cents(5, "usd"), "$0.05");
        assert_eq!(format_cents(0, "USD"), "$0.00");
        assert_eq!(format_cents(123_456_789, "USD"), "$1,234,567.89");
        assert_eq!(format_cents(100_000, "USD"), "$1,000.00");
        assert_eq!(format_cents(-150, "USD"), "-$1.50");
        assert_eq!(format_cents(4999, "eur"), "49.99 EUR");
        assert_eq!(format_cents(4999, "XXX"), "49.99 (currency not stated)");
        assert_eq!(format_cents(Cents::MIN, "USD"), "-$92,233,720,368,547,758.08");
    }
}
