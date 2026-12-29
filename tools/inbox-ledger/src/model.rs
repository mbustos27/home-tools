//! What one row of the ledger is. Pure data.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A purchase that can still be returned. The deadline is the last day to start the return.
    Return,
    /// A free trial that turns into a paid plan on the deadline.
    Trial,
    /// A subscription charge that happened or will happen. The deadline, when there is one, is the next charge.
    Renewal,
    /// An invoice or bill with a due date.
    Bill,
    /// A payment the merchant says failed. Treated as due now.
    PaymentFailed,
    /// A warranty or protection plan ending.
    Warranty,
    /// Store credit, a gift card, points or an FSA balance that expires.
    Credit,
    /// A cancellation the merchant confirmed. Any later charge from the same merchant is flagged.
    Cancel,
    /// A notice that a price is going up.
    PriceChange,
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Kind::Return => "return window",
            Kind::Trial => "trial ends",
            Kind::Renewal => "renewal",
            Kind::Bill => "bill due",
            Kind::PaymentFailed => "payment failed",
            Kind::Warranty => "warranty ends",
            Kind::Credit => "credit expires",
            Kind::Cancel => "cancelled",
            Kind::PriceChange => "price going up",
        }
    }

    /// Charges are what a cancellation and a price comparison look at.
    pub fn is_charge(self) -> bool {
        matches!(self, Kind::Renewal | Kind::Bill)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Open,
    Done,
    Dismissed,
}

/// Where the deadline came from. A policy deadline is a guess from the store's usual window, so the digest says so.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Basis {
    Stated,
    Policy,
    None,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: u32,
    /// `source|kind`: one email can give a return window and a warranty, but never two return windows.
    pub key: String,
    pub source: String,
    pub kind: Kind,
    pub merchant: String,
    pub what: String,
    pub amount_cents: Option<i64>,
    /// The day the email is about: the order, the charge, the notice.
    pub event_date: String,
    pub deadline: Option<String>,
    pub basis: Basis,
    pub status: Status,
    #[serde(default)]
    pub snoozed_until: Option<String>,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub link: String,
    pub added: String,
    /// The last day a toast mentioned this row, so a row is told at most once a day.
    #[serde(default)]
    pub told_on: Option<String>,
    /// The earlier charge from the same merchant when this one is higher.
    #[serde(default)]
    pub prev_amount_cents: Option<i64>,
    /// Set when this charge came after a confirmed cancellation from the same merchant.
    #[serde(default)]
    pub after_cancel: Option<String>,
    /// Reopened after it closed by itself, so it stays open until it is done or dismissed.
    #[serde(default)]
    pub keep: bool,
}

impl Item {
    pub fn price_up(&self) -> bool {
        matches!((self.prev_amount_cents, self.amount_cents), (Some(p), Some(a)) if a > p)
    }

    /// A flag is something wrong now, whatever the deadline says.
    pub fn flagged(&self) -> bool {
        self.price_up() || self.after_cancel.is_some() || self.kind == Kind::PaymentFailed || self.kind == Kind::PriceChange
    }
}

/// `$1,234.56` from cents.
pub fn money(cents: i64) -> String {
    let neg = cents < 0;
    let c = cents.unsigned_abs();
    let dollars = (c / 100).to_string();
    let mut grouped = String::new();
    for (i, ch) in dollars.chars().enumerate() {
        if i > 0 && (dollars.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    format!("{}${}.{:02}", if neg { "-" } else { "" }, grouped, c % 100)
}

/// Lowercase letters and digits only, so "Best Buy" and "BestBuy.com" meet: the `.com` is dropped too.
pub fn merchant_key(name: &str) -> String {
    let lower = name.to_lowercase();
    let trimmed = lower.trim().trim_end_matches(".com").trim_end_matches(" inc").trim_end_matches(" llc");
    trimmed.chars().filter(|c| c.is_alphanumeric()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn money_groups_and_pads() {
        assert_eq!(money(0), "$0.00");
        assert_eq!(money(1799), "$17.99");
        assert_eq!(money(12_345_678), "$123,456.78");
        assert_eq!(money(-505), "-$5.05");
    }

    #[test]
    fn merchant_names_meet() {
        assert_eq!(merchant_key("Best Buy"), merchant_key("BestBuy.com"));
        assert_eq!(merchant_key("Site Hosting LLC"), "sitehosting");
    }
}
