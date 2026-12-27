//! Carriers' public tracking pages. Always https; the number is percent-encoded. These are links
//! for the user to open in their own browser: shop-hub never fetches them.
//!
//! Templates are the carriers' current tracking pages (tracking_number_data's are older
//! `http://` forms for DHL and OnTrac). Amazon's is the one WooCommerce core uses for Amazon
//! Logistics; LaserShip numbers go to OnTrac, which absorbed LaserShip.

use shop_core::model::Carrier;

use crate::detect::is_s10;

const UPS: &str = "https://www.ups.com/track?loc=en_US&tracknum=";
const USPS: &str = "https://tools.usps.com/go/TrackConfirmAction?tLabels=";
const FEDEX: &str = "https://www.fedex.com/fedextrack/?trknbr=";
const DHL: &str = "https://www.dhl.com/us-en/home/tracking.html?submit=1&tracking-id=";
const AMAZON: &str = "https://www.amazon.com/progress-tracker/package/ref=ppx_yo_dt_b_track_package_o0?_=";
const ONTRAC: &str = "https://www.ontrac.com/tracking/?number=";

/// The carrier's public tracking page for `number` (best given as [`crate::Match::normalized`];
/// whitespace is dropped and letters upper-cased here too). For [`Carrier::Other`], only an S10
/// international number has a page: USPS's, because USPS delivers and tracks inbound
/// international mail for a US shopper. `None` when there is no page or no number.
pub fn tracking_url(carrier: &Carrier, number: &str) -> Option<String> {
    let number: String = number.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_uppercase).collect();
    if number.is_empty() {
        return None;
    }
    let base = match carrier {
        Carrier::Ups => UPS,
        Carrier::Usps => USPS,
        Carrier::Fedex => FEDEX,
        Carrier::Dhl => DHL,
        Carrier::AmazonLogistics => AMAZON,
        Carrier::Ontrac => ONTRAC,
        Carrier::Other(_) => {
            if is_s10(&number) {
                USPS
            } else {
                return None;
            }
        }
    };
    Some(format!("{base}{}", encode(&number)))
}

/// Percent-encodes everything but RFC 3986 unreserved characters (used for URLs and form bodies).
pub(crate) fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_carrier_link_is_https_and_names_the_number() {
        for (carrier, n) in [
            (Carrier::Ups, "1Z5R89390357567127"),
            (Carrier::Usps, "9400111206206406260787"),
            (Carrier::Fedex, "986578788855"),
            (Carrier::Dhl, "3318810025"),
            (Carrier::AmazonLogistics, "TBA000000000000"),
            (Carrier::Ontrac, "C11031500001879"),
        ] {
            let url = tracking_url(&carrier, n).unwrap();
            assert!(url.starts_with("https://"), "{url}");
            assert!(url.ends_with(n), "{url}");
        }
        assert_eq!(tracking_url(&Carrier::Usps, "9400 1112 0620 6406 2607 87").unwrap(), "https://tools.usps.com/go/TrackConfirmAction?tLabels=9400111206206406260787");
        assert_eq!(tracking_url(&Carrier::Fedex, "986578788855").unwrap(), "https://www.fedex.com/fedextrack/?trknbr=986578788855");
    }

    #[test]
    fn numbers_are_percent_encoded() {
        let url = tracking_url(&Carrier::Ups, "1z&evil=1#x/?").unwrap();
        assert_eq!(url, "https://www.ups.com/track?loc=en_US&tracknum=1Z%26EVIL%3D1%23X%2F%3F");
        assert_eq!(encode("a b+é"), "a%20b%2B%C3%A9");
    }

    #[test]
    fn other_carriers_get_a_link_only_for_s10_numbers() {
        let china = Carrier::Other("China Post".into());
        assert_eq!(tracking_url(&china, "LX123456785CN").unwrap(), "https://tools.usps.com/go/TrackConfirmAction?tLabels=LX123456785CN");
        assert_eq!(tracking_url(&china, "LX123456789CN"), None);
        assert_eq!(tracking_url(&Carrier::Other("Someone".into()), "ABC123"), None);
        assert_eq!(tracking_url(&Carrier::Ups, "   "), None);
    }
}
