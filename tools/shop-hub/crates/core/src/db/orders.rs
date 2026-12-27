//! Orders (keyed by `order:<store>:<no>`), shipments (keyed by tracking number) and tracking
//! events. Only the fields features need are stored; never email text.

use rusqlite::{params, OptionalExtension, Row};

use super::{carrier_to_db, col_carrier, col_enum, col_json, enum_str, expect_changed, Db, Upsert};
use crate::error::{Error, Result};
use crate::model::{Order, Shipment, TrackingEvent};
use crate::valid;

const ORDER_COLS: &str = "id, key, merchant, merchant_host, order_no, ordered_on, total_cents, currency, items_json, \
                          return_days, return_from_delivery, return_note, warranty_months, source, email_ref";

const SHIPMENT_COLS: &str =
    "id, tracking_no, carrier, order_key, status, eta, delivered_on, last_event, last_checked_at, link";

fn order_from_row(r: &Row<'_>) -> rusqlite::Result<Order> {
    Ok(Order {
        id: r.get(0)?,
        key: r.get(1)?,
        merchant: r.get(2)?,
        merchant_host: r.get(3)?,
        order_no: r.get(4)?,
        ordered_on: r.get(5)?,
        total_cents: r.get(6)?,
        currency: r.get(7)?,
        items: col_json(r, 8)?,
        return_days: r.get(9)?,
        return_from_delivery: r.get(10)?,
        return_note: r.get(11)?,
        warranty_months: r.get(12)?,
        source: r.get(13)?,
        email_ref: r.get(14)?,
    })
}

fn shipment_from_row(r: &Row<'_>) -> rusqlite::Result<Shipment> {
    Ok(Shipment {
        id: r.get(0)?,
        tracking_no: r.get(1)?,
        carrier: col_carrier(r, 2)?,
        order_key: r.get(3)?,
        status: col_enum(r, 4)?,
        eta: r.get(5)?,
        delivered_on: r.get(6)?,
        last_event: r.get(7)?,
        last_checked_at: r.get(8)?,
        link: r.get(9)?,
    })
}

fn event_from_row(r: &Row<'_>) -> rusqlite::Result<TrackingEvent> {
    Ok(TrackingEvent { at: r.get(0)?, status: col_enum(r, 1)?, location: r.get(2)?, description: r.get(3)? })
}

fn checked_order(o: &Order) -> Result<Order> {
    valid::order(o)?;
    let mut out = o.clone();
    out.currency = valid::currency("currency", &o.currency)?;
    Ok(out)
}

impl Db {
    /// Saves an order by its key: a new key inserts, a known key updates (never duplicates).
    pub fn upsert_order(&self, order: &Order) -> Result<Upsert> {
        let o = checked_order(order)?;
        let items_json = serde_json::to_string(&o.items).map_err(|e| Error::Storage(e.to_string()))?;
        let Some(old) = self.order_by_key(&o.key)? else {
            self.conn.execute(
                "INSERT INTO orders (key, merchant, merchant_host, order_no, ordered_on, total_cents, currency,
                                     items_json, return_days, return_from_delivery, return_note, warranty_months,
                                     source, email_ref)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                params![
                    o.key,
                    o.merchant,
                    o.merchant_host,
                    o.order_no,
                    o.ordered_on,
                    o.total_cents,
                    o.currency,
                    items_json,
                    o.return_days,
                    o.return_from_delivery,
                    o.return_note,
                    o.warranty_months,
                    o.source,
                    o.email_ref,
                ],
            )?;
            return Ok(Upsert::Inserted(self.conn.last_insert_rowid()));
        };
        let new = Order { id: old.id, ..o };
        if new == old {
            return Ok(Upsert::Unchanged(old.id));
        }
        self.conn.execute(
            "UPDATE orders SET merchant = ?2, merchant_host = ?3, order_no = ?4, ordered_on = ?5, total_cents = ?6,
                    currency = ?7, items_json = ?8, return_days = ?9, return_from_delivery = ?10, return_note = ?11,
                    warranty_months = ?12, source = ?13, email_ref = ?14
             WHERE id = ?1",
            params![
                new.id,
                new.merchant,
                new.merchant_host,
                new.order_no,
                new.ordered_on,
                new.total_cents,
                new.currency,
                items_json,
                new.return_days,
                new.return_from_delivery,
                new.return_note,
                new.warranty_months,
                new.source,
                new.email_ref,
            ],
        )?;
        Ok(Upsert::Updated(old.id))
    }

    /// The order with this key, if stored.
    pub fn order_by_key(&self, key: &str) -> Result<Option<Order>> {
        Ok(self
            .conn
            .query_row(&format!("SELECT {ORDER_COLS} FROM orders WHERE key = ?1"), [key], order_from_row)
            .optional()?)
    }

    /// Every order, newest order date first (orders without a date last).
    pub fn list_orders(&self) -> Result<Vec<Order>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {ORDER_COLS} FROM orders ORDER BY ordered_on IS NULL, ordered_on DESC, id DESC"
        ))?;
        let rows = stmt.query_map([], order_from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Deletes an order by key. Its shipments stay (unlinked); its deadlines are deleted.
    pub fn remove_order(&self, key: &str) -> Result<()> {
        self.atomic(|db| {
            let n = db.conn.execute("DELETE FROM orders WHERE key = ?1", [key])?;
            expect_changed(n, || format!("order {key}"))?;
            db.conn.execute("DELETE FROM deadlines WHERE order_key = ?1", [key])?;
            db.conn.execute("UPDATE shipments SET order_key = NULL WHERE order_key = ?1", [key])?;
            Ok(())
        })
    }

    /// Saves a shipment by tracking number, replacing every stored field. The tracking number
    /// must be normalised (see [`valid::tracking_no`]).
    pub fn save_shipment(&self, s: &Shipment) -> Result<Upsert> {
        valid::shipment(s)?;
        let carrier = carrier_to_db(&s.carrier)?;
        let status = enum_str(&s.status)?;
        let Some(old) = self.shipment_by_tracking(&s.tracking_no)? else {
            self.conn.execute(
                "INSERT INTO shipments (tracking_no, carrier, order_key, status, eta, delivered_on, last_event,
                                        last_checked_at, link)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    s.tracking_no,
                    carrier,
                    s.order_key,
                    status,
                    s.eta,
                    s.delivered_on,
                    s.last_event,
                    s.last_checked_at,
                    s.link
                ],
            )?;
            return Ok(Upsert::Inserted(self.conn.last_insert_rowid()));
        };
        let new = Shipment { id: old.id, ..s.clone() };
        if new == old {
            return Ok(Upsert::Unchanged(old.id));
        }
        self.conn.execute(
            "UPDATE shipments SET carrier = ?2, order_key = ?3, status = ?4, eta = ?5, delivered_on = ?6,
                    last_event = ?7, last_checked_at = ?8, link = ?9
             WHERE id = ?1",
            params![
                old.id,
                carrier,
                new.order_key,
                status,
                new.eta,
                new.delivered_on,
                new.last_event,
                new.last_checked_at,
                new.link
            ],
        )?;
        Ok(Upsert::Updated(old.id))
    }

    /// One shipment.
    pub fn shipment(&self, id: i64) -> Result<Shipment> {
        self.conn
            .query_row(&format!("SELECT {SHIPMENT_COLS} FROM shipments WHERE id = ?1"), [id], shipment_from_row)
            .optional()?
            .ok_or_else(|| Error::NotFound(format!("shipment {id}")))
    }

    /// The shipment with this (normalised) tracking number, if stored.
    pub fn shipment_by_tracking(&self, tracking_no: &str) -> Result<Option<Shipment>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {SHIPMENT_COLS} FROM shipments WHERE tracking_no = ?1"),
                [tracking_no],
                shipment_from_row,
            )
            .optional()?)
    }

    /// Every shipment, newest first.
    pub fn list_shipments(&self) -> Result<Vec<Shipment>> {
        let mut stmt = self.conn.prepare(&format!("SELECT {SHIPMENT_COLS} FROM shipments ORDER BY id DESC"))?;
        let rows = stmt.query_map([], shipment_from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// The shipments linked to an order, oldest first.
    pub fn shipments_for_order(&self, order_key: &str) -> Result<Vec<Shipment>> {
        let mut stmt =
            self.conn.prepare(&format!("SELECT {SHIPMENT_COLS} FROM shipments WHERE order_key = ?1 ORDER BY id"))?;
        let rows = stmt.query_map([order_key], shipment_from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Deletes a shipment and its events.
    pub fn remove_shipment(&self, id: i64) -> Result<()> {
        let n = self.conn.execute("DELETE FROM shipments WHERE id = ?1", [id])?;
        expect_changed(n, || format!("shipment {id}"))
    }

    /// Adds tracking events to a shipment, skipping ones already stored (same time, status and
    /// description). Returns how many were new. All or nothing.
    pub fn add_tracking_events(&self, shipment_id: i64, events: &[TrackingEvent]) -> Result<usize> {
        for e in events {
            valid::tracking_event(e)?;
        }
        self.shipment(shipment_id)?;
        self.atomic(|db| {
            let mut added = 0;
            for e in events {
                added += db.conn.execute(
                    "INSERT INTO tracking_events (shipment_id, at, status, location, description)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT (shipment_id, at, status, description) DO NOTHING",
                    params![shipment_id, e.at, enum_str(&e.status)?, e.location, e.description],
                )?;
            }
            Ok(added)
        })
    }

    /// A shipment's tracking events, newest first.
    pub fn tracking_events(&self, shipment_id: i64) -> Result<Vec<TrackingEvent>> {
        let mut stmt = self.conn.prepare(
            "SELECT at, status, location, description FROM tracking_events
             WHERE shipment_id = ?1 ORDER BY at DESC, id DESC",
        )?;
        let rows = stmt.query_map([shipment_id], event_from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support;
    use super::*;
    use crate::model::{Carrier, OrderItem, ShipStatus};

    #[test]
    fn orders_upsert_by_key_and_list_newest_first() {
        let db = Db::open_in_memory().unwrap();
        let o = test_support::order("order:example-store.com:1001");
        let id = db.upsert_order(&o).unwrap();
        assert!(matches!(id, Upsert::Inserted(_)));
        assert_eq!(db.upsert_order(&o).unwrap(), Upsert::Unchanged(id.id()));
        let mut changed = o.clone();
        changed.items.push(OrderItem { title: "Lamp shade".into(), qty: 2, price_cents: None });
        changed.currency = "usd".into();
        assert_eq!(db.upsert_order(&changed).unwrap(), Upsert::Updated(id.id()));
        let got = db.order_by_key(&o.key).unwrap().unwrap();
        assert_eq!(got.items.len(), 2);
        assert_eq!(got.currency, "USD");
        assert_eq!(got, Order { id: id.id(), currency: "USD".into(), ..changed });

        let mut older = test_support::order("order:example-store.com:0999");
        older.ordered_on = Some("2026-01-05".into());
        db.upsert_order(&older).unwrap();
        let mut undated = test_support::order("order:example-store.com:1002");
        undated.ordered_on = None;
        db.upsert_order(&undated).unwrap();
        let keys: Vec<String> = db.list_orders().unwrap().into_iter().map(|o| o.key).collect();
        assert_eq!(keys, vec!["order:example-store.com:1001", "order:example-store.com:0999", "order:example-store.com:1002"]);

        let mut bad = test_support::order("not-a-key");
        assert!(db.upsert_order(&bad).is_err());
        bad.key = "order:example-store.com:1003".into();
        bad.ordered_on = Some("2026-02-30".into());
        assert!(db.upsert_order(&bad).is_err());
        assert_eq!(db.order_by_key("order:example-store.com:1003").unwrap(), None);
    }

    #[test]
    fn removing_an_order_unlinks_shipments_and_drops_deadlines() {
        let db = Db::open_in_memory().unwrap();
        let key = "order:example-store.com:1001";
        db.upsert_order(&test_support::order(key)).unwrap();
        let sid = db.save_shipment(&test_support::shipment("1Z999AA10123456784", Some(key))).unwrap().id();
        db.conn
            .execute("INSERT INTO deadlines (order_key, kind, due_on, what) VALUES (?1, 'return', '2026-12-01', 'x')", [key])
            .unwrap();
        db.remove_order(key).unwrap();
        assert_eq!(db.order_by_key(key).unwrap(), None);
        assert_eq!(db.shipment(sid).unwrap().order_key, None);
        let n: i64 = db.conn.query_row("SELECT COUNT(*) FROM deadlines", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
        assert!(matches!(db.remove_order(key), Err(Error::NotFound(_))));
    }

    #[test]
    fn shipments_save_by_tracking_number() {
        let db = Db::open_in_memory().unwrap();
        let s = test_support::shipment("1Z999AA10123456784", None);
        let id = db.save_shipment(&s).unwrap().id();
        assert_eq!(db.save_shipment(&s).unwrap(), Upsert::Unchanged(id));
        let mut delivered = s.clone();
        delivered.status = ShipStatus::Delivered;
        delivered.delivered_on = Some("2026-11-12".into());
        delivered.carrier = Carrier::Other("Regional Courier".into());
        delivered.link = "https://courier.example.com/track?n=1Z999AA10123456784".into();
        assert_eq!(db.save_shipment(&delivered).unwrap(), Upsert::Updated(id));
        assert_eq!(db.shipment(id).unwrap(), Shipment { id, ..delivered });
        assert_eq!(db.shipment_by_tracking("1Z999AA10123456784").unwrap().unwrap().id, id);

        db.save_shipment(&test_support::shipment("9400100000000000000000", Some("order:example-store.com:1001"))).unwrap();
        assert_eq!(db.list_shipments().unwrap()[0].tracking_no, "9400100000000000000000");
        assert_eq!(db.shipments_for_order("order:example-store.com:1001").unwrap().len(), 1);

        assert!(db.save_shipment(&test_support::shipment("1z999aa10123456784", None)).is_err(), "store normalised");
        let mut bad_link = test_support::shipment("1Z999AA10123456785", None);
        bad_link.link = "javascript:alert(1)".into();
        assert!(db.save_shipment(&bad_link).is_err());
        db.remove_shipment(id).unwrap();
        assert!(matches!(db.shipment(id), Err(Error::NotFound(_))));
    }

    #[test]
    fn tracking_events_dedupe_and_cascade() {
        let db = Db::open_in_memory().unwrap();
        let id = db.save_shipment(&test_support::shipment("1Z999AA10123456784", None)).unwrap().id();
        let ev = |at: i64, status: ShipStatus, d: &str| TrackingEvent { at, status, location: None, description: d.into() };
        let events = vec![ev(10, ShipStatus::LabelCreated, "Label created"), ev(20, ShipStatus::InTransit, "Departed")];
        assert_eq!(db.add_tracking_events(id, &events).unwrap(), 2);
        assert_eq!(db.add_tracking_events(id, &events).unwrap(), 0, "same events again add nothing");
        assert_eq!(db.add_tracking_events(id, &[ev(30, ShipStatus::Delivered, "Delivered")]).unwrap(), 1);
        let got: Vec<i64> = db.tracking_events(id).unwrap().iter().map(|e| e.at).collect();
        assert_eq!(got, vec![30, 20, 10]);
        // A bad event refuses the whole batch.
        assert!(db.add_tracking_events(id, &[ev(40, ShipStatus::Exception, "Held"), ev(50, ShipStatus::Exception, "")]).is_err());
        assert_eq!(db.tracking_events(id).unwrap().len(), 3);
        assert!(matches!(db.add_tracking_events(999, &events), Err(Error::NotFound(_))));
        db.remove_shipment(id).unwrap();
        assert!(db.tracking_events(id).unwrap().is_empty());
    }
}
