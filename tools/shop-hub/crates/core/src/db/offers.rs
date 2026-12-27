//! Offers for "best real price across stores". One row per (group, store host, URL).

use rusqlite::{params, OptionalExtension, Row};
use serde::Serialize;

use super::{col_enum, enum_str, expect_changed, Db, Upsert};
use crate::error::{Error, Result};
use crate::model::Offer;
use crate::valid;

const OFFER_COLS: &str = "id, grp, store_name, store_host, url, listing, price_cents, currency, shipping_cents, \
                          free_shipping_over_cents, code, code_pct_off, member_price_cents, in_stock, return_days, \
                          return_from_delivery, return_note, authorized, seen_at, notes";

/// A comparison group and how many offers it holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GroupCount {
    pub group: String,
    pub offers: u32,
}

fn offer_from_row(r: &Row<'_>) -> rusqlite::Result<Offer> {
    Ok(Offer {
        id: r.get(0)?,
        group: r.get(1)?,
        store_name: r.get(2)?,
        store_host: r.get(3)?,
        url: r.get(4)?,
        listing: r.get(5)?,
        price_cents: r.get(6)?,
        currency: r.get(7)?,
        shipping_cents: r.get(8)?,
        free_shipping_over_cents: r.get(9)?,
        code: r.get(10)?,
        code_pct_off: r.get(11)?,
        member_price_cents: r.get(12)?,
        in_stock: r.get(13)?,
        return_days: r.get(14)?,
        return_from_delivery: r.get(15)?,
        return_note: r.get(16)?,
        authorized: col_enum(r, 17)?,
        seen_at: r.get(18)?,
        notes: r.get(19)?,
    })
}

/// The offer as stored: validated, currency upper case.
fn checked_offer(o: &Offer) -> Result<Offer> {
    valid::offer(o)?;
    let mut out = o.clone();
    out.currency = valid::currency("currency", &o.currency)?;
    Ok(out)
}

impl Db {
    /// Saves an offer, keyed by (group, store host, URL). A stored offer seen later than this
    /// one is kept ([`Upsert::Older`]); identical values write nothing ([`Upsert::Unchanged`]).
    pub fn upsert_offer(&self, offer: &Offer) -> Result<Upsert> {
        let o = checked_offer(offer)?;
        let existing = self
            .conn
            .query_row(
                &format!("SELECT {OFFER_COLS} FROM offers WHERE grp = ?1 AND store_host = ?2 AND url = ?3"),
                params![o.group, o.store_host, o.url],
                offer_from_row,
            )
            .optional()?;
        let Some(old) = existing else {
            self.conn.execute(
                "INSERT INTO offers (grp, store_name, store_host, url, listing, price_cents, currency, shipping_cents,
                                     free_shipping_over_cents, code, code_pct_off, member_price_cents, in_stock,
                                     return_days, return_from_delivery, return_note, authorized, seen_at, notes)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
                params![
                    o.group,
                    o.store_name,
                    o.store_host,
                    o.url,
                    o.listing,
                    o.price_cents,
                    o.currency,
                    o.shipping_cents,
                    o.free_shipping_over_cents,
                    o.code,
                    o.code_pct_off,
                    o.member_price_cents,
                    o.in_stock,
                    o.return_days,
                    o.return_from_delivery,
                    o.return_note,
                    enum_str(&o.authorized)?,
                    o.seen_at,
                    o.notes,
                ],
            )?;
            return Ok(Upsert::Inserted(self.conn.last_insert_rowid()));
        };
        if o.seen_at < old.seen_at {
            return Ok(Upsert::Older(old.id));
        }
        let new = Offer { id: old.id, ..o };
        if new == old {
            return Ok(Upsert::Unchanged(old.id));
        }
        self.conn.execute(
            "UPDATE offers SET store_name = ?2, listing = ?3, price_cents = ?4, currency = ?5, shipping_cents = ?6,
                    free_shipping_over_cents = ?7, code = ?8, code_pct_off = ?9, member_price_cents = ?10,
                    in_stock = ?11, return_days = ?12, return_from_delivery = ?13, return_note = ?14,
                    authorized = ?15, seen_at = ?16, notes = ?17
             WHERE id = ?1",
            params![
                new.id,
                new.store_name,
                new.listing,
                new.price_cents,
                new.currency,
                new.shipping_cents,
                new.free_shipping_over_cents,
                new.code,
                new.code_pct_off,
                new.member_price_cents,
                new.in_stock,
                new.return_days,
                new.return_from_delivery,
                new.return_note,
                enum_str(&new.authorized)?,
                new.seen_at,
                new.notes,
            ],
        )?;
        Ok(Upsert::Updated(old.id))
    }

    /// One offer.
    pub fn offer(&self, id: i64) -> Result<Offer> {
        self.conn
            .query_row(&format!("SELECT {OFFER_COLS} FROM offers WHERE id = ?1"), [id], offer_from_row)
            .optional()?
            .ok_or_else(|| Error::NotFound(format!("offer {id}")))
    }

    /// Every offer in a group, cheapest list price first (use [`crate::rank`] for the real order).
    pub fn offers_in_group(&self, group: &str) -> Result<Vec<Offer>> {
        let mut stmt = self
            .conn
            .prepare(&format!("SELECT {OFFER_COLS} FROM offers WHERE grp = ?1 ORDER BY price_cents, id"))?;
        let rows = stmt.query_map([group], offer_from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// The groups that have offers, by name, with their offer counts.
    pub fn offer_groups(&self) -> Result<Vec<GroupCount>> {
        let mut stmt = self.conn.prepare("SELECT grp, COUNT(*) FROM offers GROUP BY grp ORDER BY grp")?;
        let rows = stmt
            .query_map([], |r| Ok(GroupCount { group: r.get(0)?, offers: r.get(1)? }))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Deletes one offer.
    pub fn remove_offer(&self, id: i64) -> Result<()> {
        let n = self.conn.execute("DELETE FROM offers WHERE id = ?1", [id])?;
        expect_changed(n, || format!("offer {id}"))
    }

    /// Deletes a whole group; returns how many offers went.
    pub fn remove_offer_group(&self, group: &str) -> Result<usize> {
        Ok(self.conn.execute("DELETE FROM offers WHERE grp = ?1", [group])?)
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::offer;
    use super::*;

    #[test]
    fn upsert_inserts_updates_and_keeps_newer() {
        let db = Db::open_in_memory().unwrap();
        let o = offer("sample-lamp", "maker.example.com", 5089);
        let id = match db.upsert_offer(&o).unwrap() {
            Upsert::Inserted(id) => id,
            other => panic!("{other:?}"),
        };
        let stored = db.offer(id).unwrap();
        assert_eq!(stored.currency, "USD");
        assert_eq!(stored, Offer { id, currency: "USD".into(), ..o.clone() });

        assert_eq!(db.upsert_offer(&o).unwrap(), Upsert::Unchanged(id));
        let mut newer = o.clone();
        newer.price_cents = 4599;
        newer.seen_at = 2000;
        newer.shipping_cents = Some(0);
        assert_eq!(db.upsert_offer(&newer).unwrap(), Upsert::Updated(id));
        assert_eq!(db.offer(id).unwrap().price_cents, 4599);

        let mut stale = o.clone();
        stale.price_cents = 9999;
        stale.seen_at = 1500;
        assert_eq!(db.upsert_offer(&stale).unwrap(), Upsert::Older(id));
        assert_eq!(db.offer(id).unwrap().price_cents, 4599, "an older read never overwrites a newer one");

        // Another store, and the same store in another group, are separate offers.
        db.upsert_offer(&offer("sample-lamp", "shop.example.net", 4999)).unwrap();
        db.upsert_offer(&offer("other-thing", "maker.example.com", 100)).unwrap();
        assert_eq!(
            db.offer_groups().unwrap(),
            vec![
                GroupCount { group: "other-thing".into(), offers: 1 },
                GroupCount { group: "sample-lamp".into(), offers: 2 }
            ]
        );
        let prices: Vec<i64> = db.offers_in_group("sample-lamp").unwrap().iter().map(|o| o.price_cents).collect();
        assert_eq!(prices, vec![4599, 4999]);

        db.remove_offer(id).unwrap();
        assert!(matches!(db.offer(id), Err(Error::NotFound(_))));
        assert!(matches!(db.remove_offer(id), Err(Error::NotFound(_))));
        assert_eq!(db.remove_offer_group("sample-lamp").unwrap(), 1);
        assert_eq!(db.remove_offer_group("sample-lamp").unwrap(), 0);
    }

    #[test]
    fn invalid_offers_are_refused() {
        let db = Db::open_in_memory().unwrap();
        let mut o = offer("Bad Group", "maker.example.com", 100);
        assert!(db.upsert_offer(&o).is_err());
        o.group = "ok".into();
        o.code_pct_off = Some(10);
        assert!(db.upsert_offer(&o).is_err(), "a percentage needs its code");
        o.code = Some("SAVE10".into());
        o.store_host = "evil.example.org".into();
        assert!(db.upsert_offer(&o).is_err(), "URL host must match");
        o.store_host = "maker.example.com".into();
        o.price_cents = -1;
        assert!(db.upsert_offer(&o).is_err());
        o.price_cents = 100;
        assert!(db.upsert_offer(&o).is_ok());
    }
}
