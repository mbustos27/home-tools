//! Orders and Inbox Ledger's email rows, matched: the same return can be in both, since orders come from the same emails.
//! The email row is the one shown, and marking either done marks the other.

use inbox_ledger::model::{merchant_key, Item, Kind, Status};
use inbox_ledger::store::{self, Ledger};
use shop_core::model::{Deadline, DeadlineKind, Order};
use shop_core::Db;

fn e2s(e: shop_core::Error) -> String {
    e.message().to_string()
}

/// Inbox Ledger's rows; none when it has no file yet. A file that cannot be read is an error.
pub fn ledger() -> Result<Ledger, String> {
    store::load(&store::home()?)
}

/// The email row about the same return: the same order number where the row has one, else the same store; and the same day.
fn twin<'a>(d: &Deadline, order: Option<&Order>, ledger: &'a Ledger) -> Option<&'a Item> {
    let order = order.filter(|_| d.kind == DeadlineKind::Return)?;
    ledger.items.iter().find(|it| {
        it.kind == Kind::Return
            && it.deadline.as_deref() == Some(d.due_on.as_str())
            && match it.source.strip_prefix("order:").and_then(|s| s.split_once(':')) {
                Some((_, no)) => order.order_no.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(no)),
                None => merchant_key(&it.merchant) == merchant_key(&order.merchant),
            }
    })
}

fn order_of(db: &Db, d: &Deadline) -> Result<Option<Order>, String> {
    match &d.order_key {
        Some(k) => db.order_by_key(k).map_err(e2s),
        None => Ok(None),
    }
}

/// The deadlines that no email row shows already. Without a readable ledger that is all of them.
pub fn not_in_mail(db: &Db, list: Vec<Deadline>) -> Result<Vec<Deadline>, String> {
    let Ok(ledger) = ledger() else { return Ok(list) };
    let mut out = Vec::new();
    for d in list {
        if twin(&d, order_of(db, &d)?.as_ref(), &ledger).is_none() {
            out.push(d);
        }
    }
    Ok(out)
}

/// Gives each order's deadline the state of its email row, so one put away is not reminded about.
pub fn follow_mail(db: &Db) -> Result<(), String> {
    let ledger = ledger()?;
    for d in db.list_deadlines(true).map_err(e2s)? {
        if let Some(it) = twin(&d, order_of(db, &d)?.as_ref(), &ledger) {
            let done = it.status != Status::Open;
            if done != d.done {
                db.set_deadline_done(d.id, done).map_err(e2s)?;
            }
        }
    }
    Ok(())
}

/// Marks a deadline done, and its email row too.
pub fn mark_done(db: &Db, id: i64) -> Result<(), String> {
    let d = db.deadline(id).map_err(e2s)?;
    if let Ok(ledger) = ledger() {
        if let Some(it) = twin(&d, order_of(db, &d)?.as_ref(), &ledger) {
            let today = inbox_ledger::ingest::parse_date(&d.due_on)?;
            store::set_status(&store::home()?, &[it.id], Status::Done, today)?;
        }
    }
    db.set_deadline_done(id, true).map_err(e2s)
}
