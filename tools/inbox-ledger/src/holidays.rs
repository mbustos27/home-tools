//! Stores' holiday return windows, dated, each with the store page it came from. Pure, and std only: shop-hub compiles this same
//! file, so both tools always agree. Dates are `YYYY-MM-DD` text, which sorts and compares like the dates themselves.
//!
//! A row only covers purchases inside its dates, so last season's row does nothing next season: add a new row each fall.
//! An item that could be one of a store's exceptions gets the exception's date, which is always the earlier one.

/// What an exception does instead of the holiday date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Instead {
    Until(&'static str),
    /// This many days from the purchase.
    Days(u32),
    /// The store's usual window.
    Usual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exception {
    pub what: &'static str,
    /// Whole words or phrases looked for in the item's description.
    pub words: &'static [&'static str],
    pub instead: Instead,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Holiday {
    /// Matched like a policy: letters and digits only, as a substring.
    pub merchant: &'static str,
    pub from: &'static str,
    pub to: &'static str,
    pub until: &'static str,
    /// The store counts `from`..`to` by the day the item was received, not bought.
    pub by_receipt: bool,
    pub exceptions: &'static [Exception],
    pub source: &'static str,
}

const APPLE: &[&str] =
    &["apple", "iphone", "iphones", "ipad", "ipads", "macbook", "imac", "mac mini", "mac studio", "airpods", "airpod", "airtag", "airtags", "homepod"];
const APPLE_BEATS_PHONES: &[&str] = &[
    "apple",
    "iphone",
    "iphones",
    "ipad",
    "ipads",
    "macbook",
    "imac",
    "mac mini",
    "mac studio",
    "airpods",
    "airpod",
    "airtag",
    "airtags",
    "homepod",
    "beats",
    "phone",
    "phones",
    "smartphone",
    "cellphone",
    "galaxy",
    "pixel",
];
const PHONES: &[&str] = &["iphone", "iphones", "phone", "phones", "smartphone", "cellphone", "galaxy", "pixel"];
const DECOR: &[&str] = &["decor", "decoration", "decorations", "ornament", "ornaments", "christmas tree", "christmas lights", "wreath", "garland"];
const CARRIER: &[&str] = &["t mobile", "verizon", "carrier"];

pub const HOLIDAYS: &[Holiday] = &[
    Holiday {
        merchant: "amazon",
        from: "2026-11-01",
        to: "2026-12-31",
        until: "2027-01-31",
        by_receipt: false,
        exceptions: &[Exception { what: "Apple products", words: APPLE, instead: Instead::Until("2027-01-15") }],
        source: "https://www.aboutamazon.com/news/retail/amazon-holiday-return-policy",
    },
    Holiday {
        merchant: "bestbuy",
        from: "2026-10-30",
        to: "2026-12-31",
        until: "2027-01-15",
        by_receipt: false,
        exceptions: &[
            Exception { what: "phones on a contract", words: PHONES, instead: Instead::Days(14) },
            Exception { what: "holiday decor", words: DECOR, instead: Instead::Usual },
        ],
        source: "https://www.bestbuy.com/site/misc/shop-confidently-holiday/pcmcat1584713369767.c?id=pcmcat1584713369767",
    },
    Holiday {
        merchant: "walmart",
        from: "2026-10-01",
        to: "2026-12-31",
        until: "2027-01-31",
        by_receipt: false,
        exceptions: &[
            Exception { what: "phones", words: PHONES, instead: Instead::Days(14) },
            Exception { what: "marketplace sellers", words: &["marketplace", "sold by", "seller"], instead: Instead::Usual },
            Exception {
                what: "major appliances, Dyson and holiday decor",
                words: &[
                    "refrigerator",
                    "freezer",
                    "dishwasher",
                    "washer",
                    "dryer",
                    "range",
                    "dyson",
                    "decor",
                    "decoration",
                    "decorations",
                    "ornament",
                    "ornaments",
                    "christmas tree",
                    "christmas lights",
                    "wreath",
                    "garland",
                ],
                instead: Instead::Usual,
            },
        ],
        source: "https://corporate.walmart.com/askwalmart/what-is-walmarts-holiday-return-policy",
    },
    Holiday {
        merchant: "target",
        from: "2026-11-01",
        to: "2026-12-24",
        until: "2027-01-24",
        by_receipt: false,
        exceptions: &[
            Exception { what: "Apple, Beats and phones", words: APPLE_BEATS_PHONES, instead: Instead::Until("2027-01-08") },
            Exception { what: "holiday decor", words: DECOR, instead: Instead::Usual },
        ],
        source: "https://www.target.com/help/articles/holiday-help/holiday-help-faqs",
    },
    Holiday {
        merchant: "apple",
        from: "2026-11-06",
        to: "2026-12-25",
        until: "2027-01-08",
        by_receipt: true,
        exceptions: &[Exception { what: "iPhones and iPads on a carrier plan", words: CARRIER, instead: Instead::Usual }],
        source: "https://www.apple.com/shop/help/returns_refund",
    },
];

/// A holiday window that covers one purchase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Match {
    pub holiday: &'static Holiday,
    /// The exception the item could be, if any.
    pub exception: Option<&'static Exception>,
}

impl Match {
    /// The last day by the holiday rules; `None` when the item keeps a window counted from its purchase.
    pub fn until(&self) -> Option<&'static str> {
        match self.exception.map(|e| e.instead) {
            None => Some(self.holiday.until),
            Some(Instead::Until(d)) => Some(d),
            Some(Instead::Days(_) | Instead::Usual) => None,
        }
    }
}

/// Lowercase words with single spaces and a space at each end, so a phrase is found only as whole words.
fn words(s: &str) -> String {
    let flat: String = s.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    format!(" {} ", flat.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// The holiday window covering a purchase, if the store has one for that day.
/// `received` matters only to a store that counts by receipt; the purchase day stands in for it when it is not known.
pub fn find(merchant: &str, what: &str, bought: &str, received: Option<&str>) -> Option<Match> {
    let key: String = merchant.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect();
    let holiday = HOLIDAYS.iter().find(|h| {
        let on = if h.by_receipt { received.unwrap_or(bought) } else { bought };
        key.contains(h.merchant) && (h.from..=h.to).contains(&on)
    })?;
    let text = words(what);
    let exception = holiday.exceptions.iter().find(|e| e.words.iter().any(|w| text.contains(&format!(" {w} "))));
    Some(Match { holiday, exception })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn until(m: &str, what: &str, bought: &str) -> Option<&'static str> {
        find(m, what, bought, None).and_then(|m| m.until())
    }

    #[test]
    fn every_row_has_real_dates_in_order_and_a_store_page() {
        for h in HOLIDAYS {
            let date =
                |d: &str| d.len() == 10 && d.split('-').map(|p| p.parse::<u32>().unwrap()).zip([2026..=2100, 1..=12, 1..=31]).all(|(n, r)| r.contains(&n));
            assert!(date(h.from) && date(h.to) && date(h.until), "{}", h.merchant);
            assert!(h.from < h.to && h.to < h.until, "{}", h.merchant);
            assert!(h.source.starts_with("https://"));
            for e in h.exceptions {
                if let Instead::Until(d) = e.instead {
                    assert!(date(d) && d < h.until, "{}: an exception is earlier", h.merchant);
                }
            }
        }
    }

    #[test]
    fn the_edges_of_the_window_count_and_the_days_outside_do_not() {
        assert_eq!(until("Best Buy", "monitor", "2026-10-29"), None);
        assert_eq!(until("Best Buy", "monitor", "2026-10-30"), Some("2027-01-15"));
        assert_eq!(until("BestBuy.com", "monitor", "2026-12-31"), Some("2027-01-15"));
        assert_eq!(until("Best Buy", "monitor", "2027-01-01"), None);
        assert_eq!(until("Toy Corner", "plush", "2026-11-30"), None);
    }

    #[test]
    fn exceptions_match_whole_words_only() {
        assert_eq!(until("Amazon", "Apple AirPods Pro", "2026-11-20"), Some("2027-01-15"));
        assert_eq!(until("Amazon", "headphones", "2026-11-20"), Some("2027-01-31"));
        assert_eq!(until("Target", "Beats headphones", "2026-11-20"), Some("2027-01-08"));
        assert_eq!(until("Walmart", "headphones, sold by a seller", "2026-11-20"), None);
        assert_eq!(until("Best Buy", "Galaxy phone", "2026-11-20"), None);
    }

    #[test]
    fn apple_counts_from_receipt() {
        assert_eq!(until("Apple", "case", "2026-11-03"), None);
        assert_eq!(find("Apple", "case", "2026-11-03", Some("2026-11-06")).and_then(|m| m.until()), Some("2027-01-08"));
    }
}
