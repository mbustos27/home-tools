//! Alerts, deduplicated by key: the same key never alerts twice.

use rusqlite::{params, OptionalExtension, Row};

use super::{col_enum, enum_str, expect_changed, Db};
use crate::error::{Error, Result};
use crate::model::Alert;
use crate::valid;

const ALERT_COLS: &str = "id, kind, at, title, body, key, url, seen";

fn alert_from_row(r: &Row<'_>) -> rusqlite::Result<Alert> {
    Ok(Alert {
        id: r.get(0)?,
        kind: col_enum(r, 1)?,
        at: r.get(2)?,
        title: r.get(3)?,
        body: r.get(4)?,
        key: r.get(5)?,
        url: r.get(6)?,
        seen: r.get(7)?,
    })
}

impl Db {
    /// Stores an alert unless its key has alerted before. Returns the new id, or `None` when the
    /// key was already there (nothing written).
    pub fn add_alert(&self, a: &Alert) -> Result<Option<i64>> {
        valid::alert(a)?;
        let n = self.conn.execute(
            "INSERT INTO alerts (key, kind, at, title, body, url, seen) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT (key) DO NOTHING",
            params![a.key, enum_str(&a.kind)?, a.at, a.title, a.body, a.url, a.seen],
        )?;
        Ok((n > 0).then(|| self.conn.last_insert_rowid()))
    }

    /// True when an alert with this key exists.
    pub fn alert_key_exists(&self, key: &str) -> Result<bool> {
        Ok(self.conn.query_row("SELECT 1 FROM alerts WHERE key = ?1", [key], |_| Ok(())).optional()?.is_some())
    }

    /// One alert.
    pub fn alert(&self, id: i64) -> Result<Alert> {
        self.conn
            .query_row(&format!("SELECT {ALERT_COLS} FROM alerts WHERE id = ?1"), [id], alert_from_row)
            .optional()?
            .ok_or_else(|| Error::NotFound(format!("alert {id}")))
    }

    /// Alerts, newest first (only unseen ones when `unseen_only`).
    pub fn list_alerts(&self, unseen_only: bool) -> Result<Vec<Alert>> {
        let sql = format!(
            "SELECT {ALERT_COLS} FROM alerts {} ORDER BY at DESC, id DESC",
            if unseen_only { "WHERE seen = 0" } else { "" }
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([], alert_from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Marks one alert seen.
    pub fn mark_alert_seen(&self, id: i64) -> Result<()> {
        let n = self.conn.execute("UPDATE alerts SET seen = 1 WHERE id = ?1", [id])?;
        expect_changed(n, || format!("alert {id}"))
    }

    /// Marks every alert seen; returns how many were unseen.
    pub fn mark_all_alerts_seen(&self) -> Result<usize> {
        Ok(self.conn.execute("UPDATE alerts SET seen = 1 WHERE seen = 0", [])?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::AlertKind;

    fn alert(key: &str, at: i64) -> Alert {
        Alert {
            id: 0,
            kind: AlertKind::BelowTarget,
            at,
            title: "Sample Lamp: $43.26 (target $45.00)".into(),
            body: "At or below your target.".into(),
            key: key.into(),
            url: Some("https://example-store.com/products/lamp".into()),
            seen: false,
        }
    }

    #[test]
    fn same_key_alerts_once() {
        let db = Db::open_in_memory().unwrap();
        let id = db.add_alert(&alert("below-target:1:100", 100)).unwrap().unwrap();
        assert_eq!(db.add_alert(&alert("below-target:1:100", 200)).unwrap(), None);
        assert!(db.alert_key_exists("below-target:1:100").unwrap());
        assert!(!db.alert_key_exists("below-target:1:999").unwrap());
        let got = db.alert(id).unwrap();
        assert_eq!(got, Alert { id, ..alert("below-target:1:100", 100) }, "the first one is kept");
    }

    #[test]
    fn list_newest_first_and_mark_seen() {
        let db = Db::open_in_memory().unwrap();
        let a = db.add_alert(&alert("a", 100)).unwrap().unwrap();
        let b = db.add_alert(&alert("b", 300)).unwrap().unwrap();
        let c = db.add_alert(&alert("c", 200)).unwrap().unwrap();
        let ids = |v: Vec<Alert>| v.into_iter().map(|a| a.id).collect::<Vec<_>>();
        assert_eq!(ids(db.list_alerts(false).unwrap()), vec![b, c, a]);
        db.mark_alert_seen(c).unwrap();
        assert_eq!(ids(db.list_alerts(true).unwrap()), vec![b, a]);
        assert_eq!(db.mark_all_alerts_seen().unwrap(), 2);
        assert!(db.list_alerts(true).unwrap().is_empty());
        assert_eq!(db.list_alerts(false).unwrap().len(), 3);
        assert!(matches!(db.mark_alert_seen(999), Err(Error::NotFound(_))));
    }

    #[test]
    fn invalid_alerts_are_refused() {
        let db = Db::open_in_memory().unwrap();
        let mut a = alert("", 1);
        assert!(db.add_alert(&a).is_err());
        a.key = "k".into();
        a.url = Some("http://example-store.com/".into());
        assert!(db.add_alert(&a).is_err());
        a.url = None;
        a.at = -1;
        assert!(db.add_alert(&a).is_err());
        assert!(db.list_alerts(false).unwrap().is_empty());
    }
}
