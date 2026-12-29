//! What is due, the digest, and what a toast says. Pure: it reads the ledger and a date and returns text.
use chrono::NaiveDate;

use crate::ingest::parse_date;
use crate::model::{Basis, Item, Kind, Status, merchant_key, money};
use crate::store::Ledger;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Urgency {
    /// Something is wrong now: a failed payment, a price increase, a charge after a cancellation, or a passed deadline.
    Now,
    Today,
    Tomorrow,
    Week,
    Month,
    Later,
    /// The date passed and nothing is owed: a return window that closed, a trial that converted, a renewal that charged.
    /// It closes by itself (see [`closed`]); only a reopened one is shown. Never toasted.
    Passed,
    /// A return whose window is not known. Toasted once, when it first appears.
    Unknown,
    /// No deadline and nothing flagged: kept for the record.
    Record,
}

fn days_left(it: &Item, today: NaiveDate) -> Option<i64> {
    it.deadline.as_deref().and_then(|d| parse_date(d).ok()).map(|d| (d - today).num_days())
}

/// Is the row hidden today? Snoozed until a date, done, or dismissed.
pub fn hidden(it: &Item, today: NaiveDate) -> bool {
    it.status != Status::Open || it.snoozed_until.as_deref().and_then(|d| parse_date(d).ok()).is_some_and(|d| d > today)
}

/// A later charge pays a bill or a failed payment only when it came this soon after: next month's charge says nothing about
/// an older bill.
const SETTLES_WITHIN_DAYS: i64 = 31;

/// Why an open row closed by itself, or None while it still counts. Worked out from the ledger each time and never stored.
/// Money owed closes only when a later email about the same thing says it was charged, or says it failed again (that row stays).
pub fn closed(ledger: &Ledger, it: &Item, today: NaiveDate) -> Option<String> {
    if it.status != Status::Open || it.keep {
        return None;
    }
    if urgency(it, today) == Urgency::Passed {
        return Some("the date passed".into());
    }
    if !matches!(it.kind, Kind::Bill | Kind::PaymentFailed) || it.price_up() || it.after_cancel.is_some() {
        return None;
    }
    let day = |i: &Item| parse_date(&i.event_date).ok();
    let words = |s: &str| s.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ");
    let (from, what) = (day(it)?, words(&it.what));
    // Without a "what", two rows from one store could be about different things.
    if what.is_empty() {
        return None;
    }
    let mut later: Vec<(NaiveDate, &Item)> = ledger
        .items
        .iter()
        .filter(|o| o.id != it.id && o.status != Status::Dismissed && merchant_key(&o.merchant) == merchant_key(&it.merchant) && words(&o.what) == what)
        .filter_map(|o| day(o).filter(|d| *d > from && *d <= today).map(|d| (d, o)))
        .collect();
    later.sort_by_key(|(d, o)| (*d, o.id));
    if let Some((d, _)) = later.iter().find(|(d, o)| o.kind == Kind::Renewal && (*d - from).num_days() <= SETTLES_WITHIN_DAYS) {
        return Some(format!("charged on {d}"));
    }
    let again = later.iter().find(|(_, o)| it.kind == Kind::PaymentFailed && o.kind == Kind::PaymentFailed);
    again.map(|(d, _)| format!("it failed again on {d}"))
}

pub fn urgency(it: &Item, today: NaiveDate) -> Urgency {
    let left = days_left(it, today);
    if it.flagged() {
        return Urgency::Now;
    }
    // Only money still owed stays urgent after its date.
    if left.is_some_and(|d| d < 0) {
        return if matches!(it.kind, Kind::Bill | Kind::PaymentFailed) { Urgency::Now } else { Urgency::Passed };
    }
    match left {
        Some(0) => Urgency::Today,
        Some(1) => Urgency::Tomorrow,
        Some(d) if d <= 7 => Urgency::Week,
        Some(d) if d <= 31 => Urgency::Month,
        Some(_) => Urgency::Later,
        None if it.kind == Kind::Return => Urgency::Unknown,
        None => Urgency::Record,
    }
}

/// When, in words: "today", "tomorrow", "in 5 days (Fri 11-13)", "3 days ago".
pub fn when(it: &Item, today: NaiveDate) -> String {
    let Some(d) = it.deadline.as_deref().and_then(|d| parse_date(d).ok()) else {
        return "no date".to_string();
    };
    let n = (d - today).num_days();
    let date = d.format("%a %m-%d");
    let core = match n {
        0 => "today".to_string(),
        1 => "tomorrow".to_string(),
        n if n < 0 => format!("{} day{} ago ({date})", -n, if n == -1 { "" } else { "s" }),
        n => format!("in {n} days ({date})"),
    };
    if it.basis == Basis::Policy { format!("{core}, guessed from the store's return policy") } else { core }
}

/// One line about a row, leading with the merchant and the fact.
pub fn line(it: &Item, today: NaiveDate) -> String {
    let what = if it.what.is_empty() { String::new() } else { format!(" ({})", it.what) };
    let amount = it.amount_cents.map(|c| format!(" {}", money(c))).unwrap_or_default();
    let mut s = match it.kind {
        Kind::PaymentFailed => format!("{}{what}: payment of{amount} failed", it.merchant),
        Kind::PriceChange => format!("{}{what}: price going up{}", it.merchant, if amount.is_empty() { String::new() } else { format!(" to{amount}") }),
        Kind::Cancel => format!("{}{what}: cancellation confirmed {}", it.merchant, it.event_date),
        _ => format!("{}{what}{amount}: {} {}", it.merchant, it.kind.word(), when(it, today)),
    };
    if let (true, Some(p), Some(a)) = (it.price_up(), it.prev_amount_cents, it.amount_cents) {
        s.push_str(&format!(" — up from {} to {}", money(p), money(a)));
    }
    if let Some(c) = &it.after_cancel {
        s.push_str(&format!(" — charged after the cancellation on {c}"));
    }
    if matches!(it.kind, Kind::PaymentFailed | Kind::PriceChange) && it.deadline.is_some() {
        s.push_str(&format!(", {}", when(it, today)));
    }
    s
}

/// Due within a week either way, or something that went wrong in the last week. Older ones stay in the digest, so they
/// do not crowd out what is next.
pub fn this_week(it: &Item, today: NaiveDate) -> bool {
    let near = |d: i64| (-7..=7).contains(&d);
    match urgency(it, today) {
        Urgency::Now => days_left(it, today).is_some_and(near) || (it.flagged() && parse_date(&it.event_date).is_ok_and(|d| near((d - today).num_days()))),
        u => u <= Urgency::Week,
    }
}

/// The row in a few words, without its date or amount: "Best Buy: return order BBY01".
pub fn short(it: &Item) -> String {
    let word = match it.kind {
        _ if it.after_cancel.is_some() => "charged after the cancellation",
        _ if it.price_up() => "price went up",
        Kind::Return => return format!("{}: return {}", it.merchant, if it.what.is_empty() { "window closes" } else { &it.what }),
        Kind::Renewal => "renews",
        k => k.word(),
    };
    if it.what.is_empty() { format!("{}: {word}", it.merchant) } else { format!("{} ({}): {word}", it.merchant, it.what) }
}

/// The open rows that are not hidden and have not closed by themselves, most urgent first, then by deadline.
pub fn visible(ledger: &Ledger, today: NaiveDate) -> Vec<&Item> {
    let mut v: Vec<&Item> = ledger.items.iter().filter(|it| !hidden(it, today) && closed(ledger, it, today).is_none()).collect();
    v.sort_by(|a, b| {
        (urgency(a, today), a.deadline.as_deref().unwrap_or("9999"), a.id).cmp(&(urgency(b, today), b.deadline.as_deref().unwrap_or("9999"), b.id))
    });
    v
}

/// The digest as Markdown.
pub fn digest(ledger: &Ledger, today: NaiveDate) -> String {
    let rows = visible(ledger, today);
    let mut o = format!("# Inbox deadlines, {}\n\n", today.format("%A %Y-%m-%d"));
    let sections: [(&str, &[Urgency]); 6] = [
        ("Needs action now", &[Urgency::Now, Urgency::Today, Urgency::Tomorrow]),
        ("This week", &[Urgency::Week]),
        ("This month", &[Urgency::Month]),
        ("Return window not known", &[Urgency::Unknown]),
        ("Later", &[Urgency::Later]),
        ("Date passed, reopened", &[Urgency::Passed]),
    ];
    let mut any = false;
    for (title, which) in sections {
        let part: Vec<&&Item> = rows.iter().filter(|it| which.contains(&urgency(it, today))).collect();
        if part.is_empty() {
            continue;
        }
        any = true;
        o.push_str(&format!("## {title}\n\n"));
        for it in part {
            // Text from email is escaped so it cannot become a link or formatting; the link itself was checked at ingest.
            o.push_str(&format!("- \\[{}\\] {}", it.id, md(&line(it, today))));
            if !it.note.is_empty() {
                o.push_str(&format!(". {}", md(&it.note)));
            }
            if !it.link.is_empty() {
                o.push_str(&format!(" ([email](<{}>))", it.link));
            }
            o.push('\n');
        }
        o.push('\n');
    }
    if !any {
        o.push_str("Nothing is due.\n\n");
    }
    let closed = ledger.items.iter().filter(|i| closed(ledger, i, today).is_some()).count();
    let open = ledger.items.iter().filter(|i| i.status == Status::Open).count() - closed;
    let record = rows.iter().filter(|it| urgency(it, today) == Urgency::Record).count();
    o.push_str(&format!("{open} open, {record} kept for the record, {closed} closed by themselves (`deadlines list --all`). `deadlines done <id>` when handled, `deadlines snooze <id> <date>` to hide until then.\n"));
    o
}

/// Markdown-escape text that came from email.
pub fn md(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '\\' | '`' | '*' | '_' | '[' | ']' | '(' | ')' | '<' | '>' | '#' | '|' | '!' | '~') {
            o.push('\\');
        }
        o.push(c);
    }
    o
}

/// The rows a toast tells about today: urgent ones not already told today, and returns with an unknown window once, when first seen.
pub fn to_tell(ledger: &Ledger, today: NaiveDate) -> Vec<&Item> {
    let t = today.to_string();
    visible(ledger, today)
        .into_iter()
        .filter(|it| match urgency(it, today) {
            u if u <= Urgency::Tomorrow => it.told_on.as_deref() != Some(t.as_str()),
            Urgency::Unknown => it.told_on.is_none(),
            _ => false,
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct Toast {
    pub title: String,
    pub lines: Vec<String>,
    /// Overdue or flagged: stays on screen until dismissed.
    pub reminder: bool,
    pub ids: Vec<u32>,
}

const MAX_LINE: usize = 160;

fn clip(s: &str) -> String {
    if s.chars().count() <= MAX_LINE {
        return s.to_string();
    }
    let cut: String = s.chars().take(MAX_LINE - 1).collect();
    format!("{}…", cut.trim_end())
}

pub fn compose(rows: &[&Item], today: NaiveDate) -> Option<Toast> {
    let first = rows.first()?;
    let reminder = rows.iter().any(|it| urgency(it, today) == Urgency::Now);
    let title = match rows.len() {
        1 => first.merchant.clone(),
        n => format!("{n} things due: {} first", first.merchant),
    };
    let mut lines = vec![clip(&line(first, today))];
    lines.push(if rows.len() > 1 {
        clip(&format!("+{} more. deadlines digest shows all", rows.len() - 1))
    } else {
        format!("deadlines done {} when handled", first.id)
    });
    Some(Toast { title: clip(&title), lines, reminder, ids: rows.iter().map(|it| it.id).collect() })
}

fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&apos;"),
            c if (c as u32) < 0x20 && c != '\t' => o.push(' '),
            c => o.push(c),
        }
    }
    o
}

pub fn xml(t: &Toast) -> String {
    let mut o = String::from(if t.reminder { "<toast scenario=\"reminder\">" } else { "<toast>" });
    o.push_str("<visual><binding template=\"ToastGeneric\">");
    o.push_str(&format!("<text>{}</text>", escape(&t.title)));
    for l in t.lines.iter().take(2) {
        o.push_str(&format!("<text>{}</text>", escape(l)));
    }
    o.push_str("</binding></visual>");
    if t.reminder {
        o.push_str("<actions><action content=\"Dismiss\" arguments=\"dismiss\" activationType=\"system\"/></actions>");
    }
    o.push_str("</toast>");
    o
}
