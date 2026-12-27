//! Deadlines: one computed return and one warranty deadline per order (see
//! [`crate::deadlines`] for how they are worked out), plus any the user adds.

use rusqlite::{params, OptionalExtension, Row};

use super::{col_enum, enum_str, expect_changed, Db, Upsert};
use crate::date;
use crate::error::{invalid, Error, Result};
use crate::model::{Deadline, DeadlineKind};
use crate::valid;

const DEADLINE_COLS: &str = "id, order_key, kind, due_on, estimated, what, done";

fn deadline_from_row(r: &Row<'_>) -> rusqlite::Result<Deadline> {
    Ok(Deadline {
        id: r.get(0)?,
        order_key: r.get(1)?,
        kind: col_enum(r, 2)?,
        due_on: r.get(3)?,
        estimated: r.get(4)?,
        what: r.get(5)?,
        done: r.get(6)?,
    })
}

/// True for the kinds computed from an order (one of each per order).
fn is_computed(d: &Deadline) -> bool {
    d.order_key.is_some() && matches!(d.kind, DeadlineKind::Return | DeadlineKind::Warranty)
}

impl Db {
    /// Saves an order's computed return or warranty deadline, keyed by (order, kind). The
    /// stored `done` flag is kept: recomputing a date never reopens a deadline the user closed.
    pub fn upsert_order_deadline(&self, d: &Deadline) -> Result<Upsert> {
        valid::deadline(d)?;
        let Some(key) = d.order_key.as_deref().filter(|_| is_computed(d)) else {
            return invalid("kind: only an order's return or warranty deadline is saved this way; use add_deadline");
        };
        let kind = enum_str(&d.kind)?;
        let existing = self
            .conn
            .query_row(
                &format!("SELECT {DEADLINE_COLS} FROM deadlines WHERE order_key = ?1 AND kind = ?2"),
                params![key, kind],
                deadline_from_row,
            )
            .optional()?;
        let Some(old) = existing else {
            self.conn.execute(
                "INSERT INTO deadlines (order_key, kind, due_on, estimated, what, done) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![key, kind, d.due_on, d.estimated, d.what, d.done],
            )?;
            return Ok(Upsert::Inserted(self.conn.last_insert_rowid()));
        };
        if (old.due_on.as_str(), old.estimated, old.what.as_str()) == (d.due_on.as_str(), d.estimated, d.what.as_str()) {
            return Ok(Upsert::Unchanged(old.id));
        }
        self.conn.execute(
            "UPDATE deadlines SET due_on = ?2, estimated = ?3, what = ?4 WHERE id = ?1",
            params![old.id, d.due_on, d.estimated, d.what],
        )?;
        Ok(Upsert::Updated(old.id))
    }

    /// Deletes an order's computed deadline of one kind (when the order no longer gives one).
    /// Returns whether one was there.
    pub fn remove_order_deadline(&self, order_key: &str, kind: DeadlineKind) -> Result<bool> {
        let n = self
            .conn
            .execute("DELETE FROM deadlines WHERE order_key = ?1 AND kind = ?2", params![order_key, enum_str(&kind)?])?;
        Ok(n > 0)
    }

    /// Adds a deadline the user set (a price-adjustment window, anything custom). Returns its id.
    pub fn add_deadline(&self, d: &Deadline) -> Result<i64> {
        valid::deadline(d)?;
        if is_computed(d) {
            return invalid("kind: an order's return and warranty deadlines are computed; use upsert_order_deadline");
        }
        self.conn.execute(
            "INSERT INTO deadlines (order_key, kind, due_on, estimated, what, done) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![d.order_key, enum_str(&d.kind)?, d.due_on, d.estimated, d.what, d.done],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// One deadline.
    pub fn deadline(&self, id: i64) -> Result<Deadline> {
        self.conn
            .query_row(&format!("SELECT {DEADLINE_COLS} FROM deadlines WHERE id = ?1"), [id], deadline_from_row)
            .optional()?
            .ok_or_else(|| Error::NotFound(format!("deadline {id}")))
    }

    /// Every deadline (open ones only unless `include_done`), soonest first.
    pub fn list_deadlines(&self, include_done: bool) -> Result<Vec<Deadline>> {
        let sql = format!(
            "SELECT {DEADLINE_COLS} FROM deadlines {} ORDER BY due_on, id",
            if include_done { "" } else { "WHERE done = 0" }
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([], deadline_from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Open deadlines due from `from` through `through` (both `YYYY-MM-DD`, inclusive), soonest
    /// first.
    pub fn open_deadlines_between(&self, from: &str, through: &str) -> Result<Vec<Deadline>> {
        date::validate("from", from)?;
        date::validate("through", through)?;
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {DEADLINE_COLS} FROM deadlines
             WHERE done = 0 AND due_on >= ?1 AND due_on <= ?2 ORDER BY due_on, id"
        ))?;
        let rows = stmt.query_map([from, through], deadline_from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// An order's deadlines (done ones included), soonest first.
    pub fn deadlines_for_order(&self, order_key: &str) -> Result<Vec<Deadline>> {
        let mut stmt = self
            .conn
            .prepare(&format!("SELECT {DEADLINE_COLS} FROM deadlines WHERE order_key = ?1 ORDER BY due_on, id"))?;
        let rows = stmt.query_map([order_key], deadline_from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Marks a deadline done (or open again).
    pub fn set_deadline_done(&self, id: i64, done: bool) -> Result<()> {
        let n = self.conn.execute("UPDATE deadlines SET done = ?2 WHERE id = ?1", params![id, done])?;
        expect_changed(n, || format!("deadline {id}"))
    }

    /// Deletes a deadline.
    pub fn remove_deadline(&self, id: i64) -> Result<()> {
        let n = self.conn.execute("DELETE FROM deadlines WHERE id = ?1", [id])?;
        expect_changed(n, || format!("deadline {id}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dl(key: Option<&str>, kind: DeadlineKind, due: &str) -> Deadline {
        Deadline {
            id: 0,
            order_key: key.map(str::to_string),
            kind,
            due_on: due.into(),
            estimated: false,
            what: "Return Desk lamp to Example Store".into(),
            done: false,
        }
    }

    const KEY: &str = "order:example-store.com:1001";

    #[test]
    fn computed_deadlines_upsert_per_order_and_kind_and_keep_done() {
        let db = Db::open_in_memory().unwrap();
        let r = db.upsert_order_deadline(&dl(Some(KEY), DeadlineKind::Return, "2026-12-02")).unwrap();
        let id = r.id();
        assert!(matches!(r, Upsert::Inserted(_)));
        assert_eq!(db.upsert_order_deadline(&dl(Some(KEY), DeadlineKind::Return, "2026-12-02")).unwrap(), Upsert::Unchanged(id));
        db.set_deadline_done(id, true).unwrap();
        assert_eq!(db.upsert_order_deadline(&dl(Some(KEY), DeadlineKind::Return, "2026-12-09")).unwrap(), Upsert::Updated(id));
        let got = db.deadline(id).unwrap();
        assert_eq!(got.due_on, "2026-12-09");
        assert!(got.done, "recomputing never reopens a closed deadline");

        let w = db.upsert_order_deadline(&dl(Some(KEY), DeadlineKind::Warranty, "2027-11-02")).unwrap();
        assert_ne!(w.id(), id);
        assert_eq!(db.deadlines_for_order(KEY).unwrap().len(), 2);
        assert!(db.remove_order_deadline(KEY, DeadlineKind::Warranty).unwrap());
        assert!(!db.remove_order_deadline(KEY, DeadlineKind::Warranty).unwrap());

        assert!(db.upsert_order_deadline(&dl(None, DeadlineKind::Return, "2026-12-02")).is_err());
        assert!(db.upsert_order_deadline(&dl(Some(KEY), DeadlineKind::Custom, "2026-12-02")).is_err());
        assert!(db.add_deadline(&dl(Some(KEY), DeadlineKind::Return, "2026-12-02")).is_err());
    }

    #[test]
    fn custom_deadlines_listing_and_ranges() {
        let db = Db::open_in_memory().unwrap();
        let a = db.add_deadline(&dl(None, DeadlineKind::Custom, "2026-11-20")).unwrap();
        let b = db.add_deadline(&dl(Some(KEY), DeadlineKind::PriceAdjust, "2026-11-18")).unwrap();
        let c = db.add_deadline(&dl(None, DeadlineKind::Custom, "2026-12-31")).unwrap();
        let ids = |v: Vec<Deadline>| v.into_iter().map(|d| d.id).collect::<Vec<_>>();
        assert_eq!(ids(db.list_deadlines(false).unwrap()), vec![b, a, c]);
        assert_eq!(ids(db.open_deadlines_between("2026-11-17", "2026-11-30").unwrap()), vec![b, a]);
        db.set_deadline_done(b, true).unwrap();
        assert_eq!(ids(db.open_deadlines_between("2026-11-17", "2026-11-30").unwrap()), vec![a]);
        assert_eq!(ids(db.list_deadlines(true).unwrap()), vec![b, a, c]);
        assert!(db.open_deadlines_between("2026-11-17", "soon").is_err());
        assert!(db.add_deadline(&dl(None, DeadlineKind::Custom, "2026-02-30")).is_err());
        db.remove_deadline(c).unwrap();
        assert!(matches!(db.deadline(c), Err(Error::NotFound(_))));
        assert!(matches!(db.set_deadline_done(c, true), Err(Error::NotFound(_))));
    }
}
