//! Usual return windows, used only when the email does not state one. Pure.
//!
//! Each number is the SHORTER window the store uses when the item's category is not known (electronics are usually shorter),
//! so a guessed deadline is never later than the real one. `holidays` has the dated holiday windows; `guess` puts the two together.
//! The digest marks every policy deadline as a guess. `policies.json` in the data folder overrides or adds entries.
use serde::{Deserialize, Serialize};

use chrono::{Duration, NaiveDate};

use crate::holidays::{self, Instead};
use crate::model::merchant_key;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Policy {
    /// Matched against the merchant name with letters and digits only, as a substring: "bestbuy" matches "Best Buy Notifications".
    pub merchant: String,
    pub days: u32,
    #[serde(default)]
    pub note: String,
}

pub fn defaults() -> Vec<Policy> {
    let p = |m: &str, d: u32, n: &str| Policy { merchant: m.to_string(), days: d, note: n.to_string() };
    vec![
        p("amazon", 30, "most items; some sellers differ"),
        p("bestbuy", 15, "standard members; paid members get 60"),
        p("target", 30, "electronics; most other items 90"),
        p("walmart", 30, "electronics; most other items 90"),
        p("apple", 14, ""),
        p("costco", 90, "electronics; most other items have no limit"),
        p("newegg", 30, "varies by item"),
        p("microcenter", 15, "computers and some parts; most other items 30"),
        p("temu", 90, ""),
        p("tiktokshop", 30, "varies by seller"),
        p("bhphoto", 30, ""),
        p("homedepot", 30, "electronics; most other items 90"),
        p("lowes", 30, "major appliances and electronics; most other items 90"),
    ]
}

/// The policy for a merchant: user entries first, then the defaults. `None` when nothing matches.
pub fn find<'a>(merchant: &str, user: &'a [Policy], builtin: &'a [Policy]) -> Option<&'a Policy> {
    let key = merchant_key(merchant);
    if key.is_empty() {
        return None;
    }
    user.iter().chain(builtin.iter()).find(|p| {
        let k = merchant_key(&p.merchant);
        !k.is_empty() && key.contains(&k)
    })
}

/// A return deadline nobody stated: the later of the store's usual window and its holiday date, and why.
/// An item that could be a holiday exception gets the exception's date. The user's own window is never shortened.
pub fn guess(merchant: &str, what: &str, bought: NaiveDate, user: &[Policy], builtin: &[Policy]) -> Option<(NaiveDate, String)> {
    let mine = find(merchant, user, &[]);
    let usual = mine.or_else(|| find(merchant, &[], builtin)).map(|p| {
        let why = if p.note.is_empty() { format!("usual {}-day window", p.days) } else { format!("usual {}-day window ({})", p.days, p.note) };
        (bought + Duration::days(i64::from(p.days)), why)
    });
    let Some(m) = holidays::find(merchant, what, &bought.to_string(), None) else {
        return usual;
    };
    let until = match (m.until(), m.exception.map(|e| e.instead)) {
        (Some(d), _) => NaiveDate::parse_from_str(d, "%Y-%m-%d").ok(),
        (None, Some(Instead::Days(n))) => Some(bought + Duration::days(i64::from(n))),
        _ => None,
    };
    let Some(until) = until else {
        return usual;
    };
    let why = match m.exception {
        Some(e) if matches!(e.instead, Instead::Days(_)) => format!("usual window for {}, no holiday extension", e.what),
        Some(e) => format!("usual holiday return date for {}", e.what),
        None => {
            let but: Vec<&str> = m.holiday.exceptions.iter().map(|e| e.what).collect();
            format!("usual holiday return date (not for {})", but.join("; "))
        }
    };
    match usual {
        // A built-in usual window does not apply to an exception item: its own date is the earlier, safer one.
        Some(u) if u.0 >= until && (m.exception.is_none() || mine.is_some()) => Some(u),
        _ => Some((until, why)),
    }
}

/// Every way [`guess`] starts its reason, so an older reason at the end of a note can be replaced.
pub fn without_reason(note: &str) -> &str {
    let at = note
        .match_indices("usual ")
        .filter(|(i, _)| *i == 0 || note[..*i].ends_with("; "))
        .find(|(i, _)| {
            let rest = &note[i + "usual ".len()..];
            rest.starts_with("holiday return date")
                || rest.starts_with("window for ")
                || rest.split_once("-day window").is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        })
        .map(|(i, _)| i);
    match at {
        Some(i) => note[..i].trim_end_matches("; "),
        None => note,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_entries_win_and_unknown_stores_get_nothing() {
        let builtin = defaults();
        assert_eq!(find("Best Buy Notifications", &[], &builtin).unwrap().days, 15);
        let mine = vec![Policy { merchant: "Best Buy".into(), days: 60, note: "Plus member".into() }];
        assert_eq!(find("Best Buy", &mine, &builtin).unwrap().days, 60);
        assert!(find("Toy Corner", &[], &builtin).is_none());
        assert!(find("", &[], &builtin).is_none());
    }
}
