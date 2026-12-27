//! Watch items and their price history.

use rusqlite::{params, OptionalExtension, Row};

use super::{col_enum, enum_str, expect_changed, Db};
use crate::date;
use crate::error::{invalid, Error, Result};
use crate::jitter::{jittered_ms, Rng};
use crate::model::{Ms, PricePoint, ProductSnapshot, WatchItem, MIN_CHECK_HOURS};
use crate::valid;

const ITEM_COLS: &str = "id, title, url, store_host, kind, variant, target_cents, alert_on_restock, \
                         check_every_hours, next_check_at, added_at, notes, active";

const POINT_COLS: &str = "item_id, at, price_cents, compare_at_cents, currency, in_stock, source";

fn item_from_row(r: &Row<'_>) -> rusqlite::Result<WatchItem> {
    Ok(WatchItem {
        id: r.get(0)?,
        title: r.get(1)?,
        url: r.get(2)?,
        store_host: r.get(3)?,
        kind: col_enum(r, 4)?,
        variant: r.get(5)?,
        target_cents: r.get(6)?,
        alert_on_restock: r.get(7)?,
        check_every_hours: r.get(8)?,
        next_check_at: r.get(9)?,
        added_at: r.get(10)?,
        notes: r.get(11)?,
        active: r.get(12)?,
    })
}

fn point_from_row(r: &Row<'_>) -> rusqlite::Result<PricePoint> {
    Ok(PricePoint {
        item_id: r.get(0)?,
        at: r.get(1)?,
        price_cents: r.get(2)?,
        compare_at_cents: r.get(3)?,
        currency: r.get(4)?,
        in_stock: r.get(5)?,
        source: col_enum(r, 6)?,
    })
}

/// The store host kept for an item: lower case, as the URL has it.
fn checked_item(item: &WatchItem) -> Result<WatchItem> {
    valid::watch_item(item)?;
    if item.added_at < 0 {
        return invalid("added_at: negative");
    }
    if item.next_check_at.is_some_and(|t| t < 0) {
        return invalid("next_check_at: negative");
    }
    let mut out = item.clone();
    out.store_host = item.store_host.to_ascii_lowercase();
    Ok(out)
}

impl Db {
    /// Saves a new watch item and returns its id (the item's own `id` is ignored). An active
    /// item with the same URL and variant is refused, naming the one already watched.
    pub fn add_watch_item(&self, item: &WatchItem) -> Result<i64> {
        let item = checked_item(item)?;
        if let Some(existing) = self.find_watch_item(&item.url, item.variant.as_deref())? {
            return invalid(format!("url: already watched as item {} ({})", existing.id, existing.title));
        }
        self.conn.execute(
            "INSERT INTO watch_items (title, url, store_host, kind, variant, target_cents, alert_on_restock,
                                      check_every_hours, next_check_at, added_at, notes, active)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                item.title,
                item.url,
                item.store_host,
                enum_str(&item.kind)?,
                item.variant,
                item.target_cents,
                item.alert_on_restock,
                item.check_every_hours,
                item.next_check_at,
                item.added_at,
                item.notes,
                item.active,
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// One watch item.
    pub fn watch_item(&self, id: i64) -> Result<WatchItem> {
        self.conn
            .query_row(&format!("SELECT {ITEM_COLS} FROM watch_items WHERE id = ?1"), [id], item_from_row)
            .optional()?
            .ok_or_else(|| Error::NotFound(format!("watch item {id}")))
    }

    /// Every watch item (only active ones when `active_only`), oldest first.
    pub fn list_watch_items(&self, active_only: bool) -> Result<Vec<WatchItem>> {
        let sql = format!(
            "SELECT {ITEM_COLS} FROM watch_items {} ORDER BY id",
            if active_only { "WHERE active = 1" } else { "" }
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([], item_from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// The active item watching `url` (and `variant`, compared ignoring ASCII case), if any.
    pub fn find_watch_item(&self, url: &str, variant: Option<&str>) -> Result<Option<WatchItem>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {ITEM_COLS} FROM watch_items
                     WHERE active = 1 AND url = ?1 AND lower(variant) IS lower(?2)
                     ORDER BY id LIMIT 1"
                ),
                params![url, variant],
                item_from_row,
            )
            .optional()?)
    }

    /// Replaces every field of item `item.id` (validated like a new item).
    pub fn update_watch_item(&self, item: &WatchItem) -> Result<()> {
        let item = checked_item(item)?;
        let n = self.conn.execute(
            "UPDATE watch_items SET title = ?2, url = ?3, store_host = ?4, kind = ?5, variant = ?6,
                    target_cents = ?7, alert_on_restock = ?8, check_every_hours = ?9, next_check_at = ?10,
                    added_at = ?11, notes = ?12, active = ?13
             WHERE id = ?1",
            params![
                item.id,
                item.title,
                item.url,
                item.store_host,
                enum_str(&item.kind)?,
                item.variant,
                item.target_cents,
                item.alert_on_restock,
                item.check_every_hours,
                item.next_check_at,
                item.added_at,
                item.notes,
                item.active,
            ],
        )?;
        expect_changed(n, || format!("watch item {}", item.id))
    }

    /// Sets the variant of an item that has none, so later reads follow it. An item that already
    /// has a variant keeps it. Returns true when it pinned.
    pub fn pin_watch_variant(&self, id: i64, variant: &str) -> Result<bool> {
        valid::required_text("variant", variant, valid::MAX_NAME)?;
        let n = self
            .conn
            .execute("UPDATE watch_items SET variant = ?2 WHERE id = ?1 AND variant IS NULL", params![id, variant])?;
        if n == 0 {
            self.watch_item(id)?; // NotFound for a missing item; otherwise it had a variant
        }
        Ok(n > 0)
    }

    /// Turns automatic checks for an item off (kept, with its history) or back on.
    pub fn set_watch_active(&self, id: i64, active: bool) -> Result<()> {
        let n = self.conn.execute("UPDATE watch_items SET active = ?2 WHERE id = ?1", params![id, active])?;
        expect_changed(n, || format!("watch item {id}"))
    }

    /// Deletes an item and its price history.
    pub fn remove_watch_item(&self, id: i64) -> Result<()> {
        let n = self.conn.execute("DELETE FROM watch_items WHERE id = ?1", [id])?;
        expect_changed(n, || format!("watch item {id}"))
    }

    /// Active items whose next check is due at `now` (never-checked items first, then the most
    /// overdue).
    pub fn due_watch_items(&self, now: Ms) -> Result<Vec<WatchItem>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {ITEM_COLS} FROM watch_items
             WHERE active = 1 AND (next_check_at IS NULL OR next_check_at <= ?1)
             ORDER BY next_check_at IS NOT NULL, next_check_at, id"
        ))?;
        let rows = stmt.query_map([now], item_from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Sets the next automatic check to `from` plus the item's interval moved by up to ±10%
    /// jitter, never sooner than [`MIN_CHECK_HOURS`] (a 6 h item waits 6 to 6.6 h). Returns the
    /// time set.
    pub fn schedule_next_check(&self, id: i64, from: Ms, rng: &mut dyn Rng) -> Result<Ms> {
        let item = self.watch_item(id)?;
        let min = date::hours_ms(MIN_CHECK_HOURS);
        let interval = date::hours_ms(item.check_every_hours.max(MIN_CHECK_HOURS));
        let next = from.saturating_add(jittered_ms(interval, rng).max(min));
        self.set_next_check_at(id, Some(next))?;
        Ok(next)
    }

    /// Sets (or clears, making it due now) an item's next automatic check, e.g. to wait out a
    /// store's Retry-After.
    pub fn set_next_check_at(&self, id: i64, at: Option<Ms>) -> Result<()> {
        if at.is_some_and(|t| t < 0) {
            return invalid("next_check_at: negative");
        }
        let n = self.conn.execute("UPDATE watch_items SET next_check_at = ?2 WHERE id = ?1", params![id, at])?;
        expect_changed(n, || format!("watch item {id}"))
    }

    /// Stores one read of an item's price. The item must exist.
    pub fn add_price_point(&self, p: &PricePoint) -> Result<()> {
        valid::price_point(p)?;
        let currency = valid::currency("currency", &p.currency)?;
        self.watch_item(p.item_id)?;
        self.conn.execute(
            &format!("INSERT INTO price_points ({POINT_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)"),
            params![
                p.item_id,
                p.at,
                p.price_cents,
                p.compare_at_cents,
                currency,
                p.in_stock,
                enum_str(&p.source)?,
            ],
        )?;
        Ok(())
    }

    /// Stores a product read as a price point for `item_id` and returns the point stored.
    pub fn add_snapshot(&self, item_id: i64, snap: &ProductSnapshot) -> Result<PricePoint> {
        let p = price_point_from(item_id, snap);
        self.add_price_point(&p)?;
        Ok(PricePoint { currency: p.currency.to_ascii_uppercase(), ..p })
    }

    /// Every price point for an item, oldest first.
    pub fn price_history(&self, item_id: i64) -> Result<Vec<PricePoint>> {
        let mut stmt = self
            .conn
            .prepare(&format!("SELECT {POINT_COLS} FROM price_points WHERE item_id = ?1 ORDER BY at, id"))?;
        let rows = stmt.query_map([item_id], point_from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// The newest `n` price points for an item, oldest first (for sparklines and alert rules).
    pub fn price_history_tail(&self, item_id: i64, n: usize) -> Result<Vec<PricePoint>> {
        let limit = i64::try_from(n).unwrap_or(i64::MAX);
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {POINT_COLS} FROM price_points WHERE item_id = ?1 ORDER BY at DESC, id DESC LIMIT ?2"
        ))?;
        let mut rows = stmt.query_map(params![item_id, limit], point_from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        rows.reverse();
        Ok(rows)
    }

    /// The newest price point for an item, if it has been read.
    pub fn latest_price_point(&self, item_id: i64) -> Result<Option<PricePoint>> {
        Ok(self.price_history_tail(item_id, 1)?.pop())
    }
}

/// A product read as a price point for `item_id`.
pub fn price_point_from(item_id: i64, snap: &ProductSnapshot) -> PricePoint {
    PricePoint {
        item_id,
        at: snap.read_at,
        price_cents: snap.price_cents,
        compare_at_cents: snap.compare_at_cents,
        currency: snap.currency.clone(),
        in_stock: snap.in_stock,
        source: snap.source,
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support;
    use super::*;
    use crate::model::{ReadSource, StoreKind};

    fn point(item_id: i64, at: Ms, price: Option<i64>) -> PricePoint {
        PricePoint {
            item_id,
            at,
            price_cents: price,
            compare_at_cents: None,
            currency: "usd".into(),
            in_stock: Some(true),
            source: ReadSource::ShopifyProductJs,
        }
    }

    #[test]
    fn add_get_list_update_and_remove() {
        let db = Db::open_in_memory().unwrap();
        let mut item = test_support::watch_item("https://example-store.com/products/lamp");
        item.store_host = "Example-Store.com".into();
        // The validator wants lower-case hosts; the stored host is normalised either way.
        assert!(db.add_watch_item(&item).is_err());
        item.store_host = "example-store.com".into();
        let id = db.add_watch_item(&item).unwrap();
        let got = db.watch_item(id).unwrap();
        assert_eq!(got, WatchItem { id, ..item.clone() });
        assert_eq!(got.kind, StoreKind::Shopify);

        // Same URL and variant (any case) is refused while active.
        let mut dup = item.clone();
        dup.variant = Some("MATTE BLACK".into());
        let e = db.add_watch_item(&dup).unwrap_err();
        assert!(e.message().contains(&format!("item {id}")), "{e}");
        // A different variant of the same page is a different watch.
        dup.variant = Some("Ocean Blue".into());
        let id2 = db.add_watch_item(&dup).unwrap();

        let mut changed = got.clone();
        changed.target_cents = Some(3900);
        changed.check_every_hours = 24;
        db.update_watch_item(&changed).unwrap();
        assert_eq!(db.watch_item(id).unwrap(), changed);

        db.set_watch_active(id2, false).unwrap();
        assert_eq!(db.list_watch_items(true).unwrap().len(), 1);
        assert_eq!(db.list_watch_items(false).unwrap().len(), 2);

        db.add_price_point(&point(id, 10, Some(5000))).unwrap();
        db.remove_watch_item(id).unwrap();
        assert!(matches!(db.watch_item(id), Err(Error::NotFound(_))));
        assert!(db.price_history(id).unwrap().is_empty(), "history goes with the item");
        assert!(matches!(db.remove_watch_item(id), Err(Error::NotFound(_))));
        assert!(matches!(db.pin_watch_variant(id, "Matte Black"), Err(Error::NotFound(_))));
        assert!(!db.pin_watch_variant(id2, "Matte Black").unwrap(), "an item with a variant keeps it");
        assert!(db.pin_watch_variant(id2, "bad\nname").is_err());
        assert!(matches!(db.set_watch_active(999, true), Err(Error::NotFound(_))));
        let mut ghost = changed;
        ghost.id = 999;
        assert!(matches!(db.update_watch_item(&ghost), Err(Error::NotFound(_))));
    }

    #[test]
    fn invalid_items_are_refused_before_writing() {
        let db = Db::open_in_memory().unwrap();
        let mut item = test_support::watch_item("http://example-store.com/products/x");
        assert!(db.add_watch_item(&item).is_err(), "http is refused");
        item.url = "https://other-store.com/products/x".into();
        assert!(db.add_watch_item(&item).is_err(), "host must match the URL");
        item.url = "https://www.example-store.com/products/x".into();
        item.check_every_hours = MIN_CHECK_HOURS - 1;
        assert!(db.add_watch_item(&item).is_err(), "never more often than every 6 hours");
        item.check_every_hours = 12;
        item.added_at = -1;
        assert!(db.add_watch_item(&item).is_err());
        item.added_at = 0;
        item.title = "line\nbreak".into();
        assert!(db.add_watch_item(&item).is_err());
        assert!(db.list_watch_items(false).unwrap().is_empty());
    }

    #[test]
    fn due_items_and_jittered_scheduling() {
        let db = Db::open_in_memory().unwrap();
        let a = db.add_watch_item(&test_support::watch_item("https://example-store.com/products/a")).unwrap();
        let b = db.add_watch_item(&test_support::watch_item("https://example-store.com/products/b")).unwrap();
        let c = db.add_watch_item(&test_support::watch_item("https://example-store.com/products/c")).unwrap();
        let now = 1_800_000_000_000;
        db.set_next_check_at(b, Some(now - 1000)).unwrap();
        db.set_next_check_at(c, Some(now + 1000)).unwrap();
        let due: Vec<i64> = db.due_watch_items(now).unwrap().into_iter().map(|i| i.id).collect();
        assert_eq!(due, vec![a, b], "never-checked first, then overdue; not-yet-due left out");

        // A fixed "random" 0 gives the earliest jittered time: 12 h less 10%.
        let next = db.schedule_next_check(a, now, &mut || 0u64).unwrap();
        assert_eq!(next, now + date::hours_ms(12) * 9 / 10);
        assert_eq!(db.watch_item(a).unwrap().next_check_at, Some(next));
        db.set_watch_active(b, false).unwrap();
        assert!(db.due_watch_items(now).unwrap().is_empty());
        assert!(db.set_next_check_at(a, Some(-5)).is_err());
        db.set_next_check_at(a, None).unwrap();
        assert_eq!(db.due_watch_items(now).unwrap().len(), 1);
        assert!(matches!(db.schedule_next_check(999, now, &mut || 0u64), Err(Error::NotFound(_))));
    }

    #[test]
    fn a_six_hour_item_is_never_scheduled_sooner_than_six_hours() {
        let db = Db::open_in_memory().unwrap();
        let mut item = test_support::watch_item("https://example-store.com/products/a");
        item.check_every_hours = MIN_CHECK_HOURS;
        let id = db.add_watch_item(&item).unwrap();
        let now = 1_800_000_000_000;
        let min = date::hours_ms(MIN_CHECK_HOURS);
        // The earliest jitter would be 5.4 h: it is held at 6 h.
        assert_eq!(db.schedule_next_check(id, now, &mut || 0u64).unwrap(), now + min);
        let mut later = 0;
        for seed in 0..500u64 {
            let mut rng = crate::jitter::SplitMix64::new(seed);
            let next = db.schedule_next_check(id, now, &mut rng).unwrap();
            assert!(next - now >= min, "seed {seed}: {} ms is under {MIN_CHECK_HOURS} h", next - now);
            assert!(next - now <= min * 11 / 10, "seed {seed}");
            later += i32::from(next - now > min);
        }
        assert!(later > 100, "still spread out above the minimum ({later} of 500)");
    }

    #[test]
    fn price_points_round_trip_in_order() {
        let db = Db::open_in_memory().unwrap();
        let id = db.add_watch_item(&test_support::watch_item("https://example-store.com/products/a")).unwrap();
        assert_eq!(db.latest_price_point(id).unwrap(), None);
        db.add_price_point(&point(id, 300, Some(4800))).unwrap();
        db.add_price_point(&point(id, 100, Some(5000))).unwrap();
        db.add_price_point(&point(id, 200, None)).unwrap();
        let hist = db.price_history(id).unwrap();
        assert_eq!(hist.iter().map(|p| p.at).collect::<Vec<_>>(), vec![100, 200, 300]);
        assert_eq!(hist[0].currency, "USD", "currency stored upper case");
        assert_eq!(hist[1].price_cents, None, "unknown stays unknown");
        assert_eq!(db.latest_price_point(id).unwrap().unwrap().at, 300);
        let tail = db.price_history_tail(id, 2).unwrap();
        assert_eq!(tail.iter().map(|p| p.at).collect::<Vec<_>>(), vec![200, 300]);

        assert!(matches!(db.add_price_point(&point(999, 1, Some(1))), Err(Error::NotFound(_))));
        assert!(db.add_price_point(&point(id, 1, Some(-1))).is_err());
        let mut bad = point(id, 1, Some(1));
        bad.currency = "dollars".into();
        assert!(db.add_price_point(&bad).is_err());
        assert!(db.add_price_point(&point(id, -1, Some(1))).is_err());

        let snap = ProductSnapshot {
            title: "Sample Lamp".into(),
            variant: Some("Matte Black".into()),
            price_cents: Some(4326),
            compare_at_cents: Some(5089),
            currency: "usd".into(),
            in_stock: Some(false),
            image_url: None,
            url: "https://example-store.com/products/a".into(),
            source: ReadSource::JsonLd,
            read_at: 400,
        };
        let p = db.add_snapshot(id, &snap).unwrap();
        assert_eq!(db.latest_price_point(id).unwrap().unwrap(), p);
        assert_eq!((p.price_cents, p.compare_at_cents, p.in_stock, p.currency.as_str()), (Some(4326), Some(5089), Some(false), "USD"));
    }
}
