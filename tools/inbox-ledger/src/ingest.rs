//! Rows extracted from email come in here. Each row is checked on its own: a bad row is refused with its reason and the rest still go in.
//! A row is matched to an existing one by `source|kind`, so running the same scan twice changes nothing.
//! Done and dismissed rows are never reopened or changed by a later scan.
use chrono::NaiveDate;
use serde::Deserialize;

use crate::model::{Basis, Item, Kind, Status, merchant_key};
use crate::policy::{self, Policy};
use crate::store::Ledger;

const MAX_TEXT: usize = 200;
const LINK_PREFIX: &str = "https://mail.google.com/";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Incoming {
    pub source: String,
    pub kind: Kind,
    pub merchant: String,
    #[serde(default)]
    pub what: String,
    #[serde(default)]
    pub amount: Option<serde_json::Value>,
    pub event_date: String,
    #[serde(default)]
    pub deadline: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub link: Option<String>,
}

#[derive(Debug, Default, PartialEq)]
pub struct Report {
    pub added: Vec<u32>,
    pub updated: Vec<u32>,
    pub unchanged: usize,
    /// Row number (from 1) and why.
    pub refused: Vec<(usize, String)>,
    pub warnings: Vec<String>,
}

pub fn parse_date(s: &str) -> Result<NaiveDate, String> {
    NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").map_err(|_| format!("\"{s}\" is not a date like 2026-11-08"))
}

fn clean(s: &str) -> String {
    // Control characters and the invisible direction marks that can make text read backwards in a toast.
    let hidden = |c: char| c.is_control() || matches!(c, '\u{200E}' | '\u{200F}' | '\u{061C}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
    let flat: String = s.chars().map(|c| if hidden(c) { ' ' } else { c }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
    flat.chars().take(MAX_TEXT).collect()
}

/// Dollars as a number (`17.99`) or text (`"$1,299.00"`) to cents. Negative amounts are refused: a refund is a note, not a charge.
pub fn cents(v: &serde_json::Value) -> Result<i64, String> {
    let n: f64 = match v {
        serde_json::Value::Number(n) => n.as_f64().ok_or("the amount is not a number")?,
        serde_json::Value::String(s) => {
            let t: String = s.trim().chars().filter(|c| *c != '$' && *c != ',' && !c.is_whitespace()).collect();
            t.parse::<f64>().map_err(|_| format!("\"{s}\" is not an amount"))?
        }
        serde_json::Value::Null => return Err("the amount is empty".into()),
        _ => return Err("the amount is not a number".into()),
    };
    if !n.is_finite() || n < 0.0 || n > 10_000_000.0 {
        return Err(format!("{n} is not an amount this ledger accepts"));
    }
    Ok((n * 100.0).round() as i64)
}

struct Checked {
    key: String,
    source: String,
    kind: Kind,
    merchant: String,
    what: String,
    amount_cents: Option<i64>,
    event_date: NaiveDate,
    deadline: Option<NaiveDate>,
    note: String,
    link: String,
}

fn check(row: &Incoming, warnings: &mut Vec<String>, n: usize) -> Result<Checked, String> {
    let source = clean(&row.source);
    if source.is_empty() {
        return Err("it has no source".into());
    }
    let merchant = clean(&row.merchant);
    if merchant.is_empty() {
        return Err("it has no merchant".into());
    }
    let event_date = parse_date(&row.event_date)?;
    let deadline = match row.deadline.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
        Some(d) => Some(parse_date(d)?),
        None => None,
    };
    let amount_cents = match &row.amount {
        None | Some(serde_json::Value::Null) => None,
        Some(v) => Some(cents(v)?),
    };
    let link = match row.link.as_deref().map(str::trim) {
        // Only the characters a Gmail link uses: nothing that can close a Markdown link or open a new one.
        Some(l) if l.starts_with(LINK_PREFIX) && l.chars().all(|c| c.is_ascii_alphanumeric() || "/#?=&_.:%-@|+~".contains(c)) => l.to_string(),
        Some(l) if !l.is_empty() => {
            warnings.push(format!("row {n}: the link was dropped because it is not a Gmail link"));
            String::new()
        }
        _ => String::new(),
    };
    Ok(Checked {
        key: format!("{source}|{}", serde_json::to_value(row.kind).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default()),
        source,
        kind: row.kind,
        merchant,
        what: clean(&row.what),
        amount_cents,
        event_date,
        deadline,
        note: row.note.as_deref().map(clean).unwrap_or_default(),
        link,
    })
}

/// Put the rows into the ledger. Each row carries its number in the input, for messages. `today` stamps new rows.
pub fn ingest(ledger: &mut Ledger, rows: &[(usize, Incoming)], user_policies: &[Policy], today: NaiveDate) -> Report {
    let builtin = policy::defaults();
    let mut report = Report::default();
    for (n, row) in rows {
        let n = *n;
        let c = match check(row, &mut report.warnings, n) {
            Ok(c) => c,
            Err(e) => {
                report.refused.push((n, e));
                continue;
            }
        };
        // The deadline: stated wins; a return without one gets the store's usual window as a guess.
        let (deadline, basis, mut note) = match (c.deadline, c.kind) {
            (Some(d), _) => (Some(d), Basis::Stated, c.note.clone()),
            (None, Kind::Return) => match policy::guess(&c.merchant, &c.what, c.event_date, user_policies, &builtin) {
                Some((d, why)) => (Some(d), Basis::Policy, with_reason(&c.note, &why)),
                None => (None, Basis::None, c.note.clone()),
            },
            (None, _) => (None, Basis::None, c.note.clone()),
        };
        note = clean(&note);
        let deadline_s = deadline.map(|d| d.to_string());
        if let Some(existing) = ledger.items.iter_mut().find(|it| it.key == c.key) {
            if existing.status != Status::Open {
                report.unchanged += 1;
                continue;
            }
            let before = existing.clone();
            existing.merchant = c.merchant;
            if !c.what.is_empty() {
                existing.what = c.what;
            }
            if c.amount_cents.is_some() {
                existing.amount_cents = c.amount_cents;
            }
            existing.event_date = c.event_date.to_string();
            // A guess never replaces a stated deadline.
            if !(existing.basis == Basis::Stated && basis != Basis::Stated) {
                existing.deadline = deadline_s;
                existing.basis = basis;
            }
            if !note.is_empty() {
                existing.note = note;
            }
            if !c.link.is_empty() {
                existing.link = c.link;
            }
            if *existing != before {
                report.updated.push(existing.id);
            } else {
                report.unchanged += 1;
            }
            continue;
        }
        // A new key that looks like an open row (same kind, merchant and item) is probably the same thing found through another email.
        if !c.what.is_empty()
            && let Some(twin) = ledger.items.iter().find(|it| {
                it.status == Status::Open
                    && it.kind == c.kind
                    && merchant_key(&it.merchant) == merchant_key(&c.merchant)
                    && merchant_key(&it.what) == merchant_key(&c.what)
            })
        {
            report.warnings.push(format!(
                "row {n} looks like row [{}] (same kind, merchant and item) under another source key; dismiss one if they are the same",
                twin.id
            ));
        }
        let id = ledger.next_id.max(1);
        ledger.next_id = id + 1;
        ledger.items.push(Item {
            id,
            key: c.key,
            source: c.source,
            kind: c.kind,
            merchant: c.merchant,
            what: c.what,
            amount_cents: c.amount_cents,
            event_date: c.event_date.to_string(),
            deadline: deadline_s,
            basis,
            status: Status::Open,
            snoozed_until: None,
            note,
            link: c.link,
            added: today.to_string(),
            told_on: None,
            prev_amount_cents: None,
            after_cancel: None,
            keep: false,
        });
        report.added.push(id);
    }
    for id in reguess(ledger, user_policies, &builtin) {
        if !report.added.contains(&id) && !report.updated.contains(&id) {
            report.updated.push(id);
        }
    }
    relate(ledger);
    report
}

fn with_reason(note: &str, why: &str) -> String {
    clean(&if note.is_empty() { why.to_string() } else { format!("{note}; {why}") })
}

/// Work out every open guessed return again, so a row added before a store's dates were known (or before the user's own
/// window was set) gets today's rules without its email being read again. Returns the rows that changed.
fn reguess(ledger: &mut Ledger, user: &[Policy], builtin: &[Policy]) -> Vec<u32> {
    let mut changed = Vec::new();
    for it in ledger.items.iter_mut().filter(|it| it.status == Status::Open && it.kind == Kind::Return && it.basis == Basis::Policy) {
        let Ok(bought) = parse_date(&it.event_date) else { continue };
        let Some((d, why)) = policy::guess(&it.merchant, &it.what, bought, user, builtin) else { continue };
        let d = d.to_string();
        if it.deadline.as_deref() != Some(d.as_str()) {
            it.deadline = Some(d);
            it.note = with_reason(policy::without_reason(&it.note), &why);
            changed.push(it.id);
        }
    }
    changed
}

fn charge_key(it: &Item) -> String {
    format!("{}|{}", merchant_key(&it.merchant), merchant_key(&it.what))
}

/// Price increases and charges after a cancellation. Recomputed from the whole ledger every time, so the order rows arrive in does not matter.
pub fn relate(ledger: &mut Ledger) {
    let snapshot = ledger.items.clone();
    for it in ledger.items.iter_mut() {
        if !it.kind.is_charge() {
            continue;
        }
        // The latest earlier charge of the same kind for the same merchant and product. Without a product name two different plans
        // from one merchant could be compared, so an unnamed charge is never compared; a $0 trial receipt is not a price.
        let prev = snapshot
            .iter()
            .filter(|o| !it.what.is_empty() && o.id != it.id && o.kind == it.kind && charge_key(o) == charge_key(it) && o.amount_cents.unwrap_or(0) > 0)
            .filter(|o| (o.event_date.as_str(), o.id) < (it.event_date.as_str(), it.id))
            .max_by(|a, b| (a.event_date.as_str(), a.id).cmp(&(b.event_date.as_str(), b.id)));
        it.prev_amount_cents = match (prev.and_then(|p| p.amount_cents), it.amount_cents) {
            (Some(p), Some(a)) if a > p => Some(p),
            _ => None,
        };
        // A charge strictly after a confirmed cancellation from the same merchant, for the same product when the cancellation names one.
        // A dismissed cancellation counts for nothing. Amount zero is not a charge.
        let m = merchant_key(&it.merchant);
        let w = merchant_key(&it.what);
        it.after_cancel = if it.amount_cents.unwrap_or(0) > 0 {
            snapshot
                .iter()
                .filter(|o| o.kind == Kind::Cancel && o.status != Status::Dismissed && merchant_key(&o.merchant) == m && o.event_date < it.event_date)
                .filter(|o| o.what.is_empty() || merchant_key(&o.what) == w)
                .map(|o| o.event_date.clone())
                .max()
        } else {
            None
        };
    }
}
