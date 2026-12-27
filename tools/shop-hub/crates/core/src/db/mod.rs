//! SQLite storage: one file (`%APPDATA%\shop-hub\shop.db`), WAL, foreign keys on, and a
//! schema-version table with forward-only migrations.
//!
//! [`Db`] is the repository: every function takes and returns model types, validates before it
//! writes (see [`crate::valid`]), and never panics on bad input. Multi-step writes run inside
//! [`Db::atomic`] (`BEGIN IMMEDIATE` outermost, savepoints inside, so they nest), and every
//! connection waits up to [`BUSY_TIMEOUT`] for another process's write to finish.
//!
//! The functions are grouped by table in the submodules: watch items and price points
//! (`watch`), offers (`offers`), orders, shipments and tracking events (`orders`), deadlines
//! (`deadlines`), alerts (`alerts`), per-host manners (`hosts`) and quota counters
//! (`counters`).

mod alerts;
pub mod copies;
mod counters;
mod deadlines;
mod hosts;
mod offers;
mod orders;
mod watch;

use std::path::Path;
use std::time::{Duration, Instant};

use rusqlite::{Connection, OptionalExtension};
use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::error::{Error, Result};
use crate::model::Carrier;

pub use hosts::HostStateStore;
pub use offers::GroupCount;
pub use watch::price_point_from;

/// How long a connection waits for another process's write lock before "database is locked".
pub const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// The schema version this build creates and understands.
pub const SCHEMA_VERSION: i64 = MIGRATIONS.len() as i64;

/// Forward-only migrations. Entry `n` takes the schema from version `n` to `n + 1`.
/// Never edit a shipped entry; append a new one.
const MIGRATIONS: &[&str] = &[
    // 1: the v0.1 schema.
    r#"
    CREATE TABLE watch_items (
        id                INTEGER PRIMARY KEY,
        title             TEXT    NOT NULL,
        url               TEXT    NOT NULL,
        store_host        TEXT    NOT NULL,
        kind              TEXT    NOT NULL,
        variant           TEXT,
        target_cents      INTEGER,
        alert_on_restock  INTEGER NOT NULL DEFAULT 1,
        check_every_hours INTEGER NOT NULL,
        next_check_at     INTEGER,
        added_at          INTEGER NOT NULL,
        notes             TEXT    NOT NULL DEFAULT '',
        active            INTEGER NOT NULL DEFAULT 1
    );
    CREATE INDEX watch_items_due ON watch_items (active, next_check_at);

    CREATE TABLE price_points (
        id               INTEGER PRIMARY KEY,
        item_id          INTEGER NOT NULL REFERENCES watch_items (id) ON DELETE CASCADE,
        at               INTEGER NOT NULL,
        price_cents      INTEGER,
        compare_at_cents INTEGER,
        currency         TEXT    NOT NULL,
        in_stock         INTEGER,
        source           TEXT    NOT NULL
    );
    CREATE INDEX price_points_item_at ON price_points (item_id, at);

    CREATE TABLE offers (
        id                       INTEGER PRIMARY KEY,
        grp                      TEXT    NOT NULL,
        store_name               TEXT    NOT NULL,
        store_host               TEXT    NOT NULL,
        url                      TEXT    NOT NULL,
        listing                  TEXT    NOT NULL DEFAULT '',
        price_cents              INTEGER NOT NULL,
        currency                 TEXT    NOT NULL,
        shipping_cents           INTEGER,
        free_shipping_over_cents INTEGER,
        code                     TEXT,
        code_pct_off             INTEGER,
        member_price_cents       INTEGER,
        in_stock                 INTEGER,
        return_days              INTEGER,
        return_from_delivery     INTEGER NOT NULL DEFAULT 0,
        return_note              TEXT    NOT NULL DEFAULT '',
        authorized               TEXT    NOT NULL,
        seen_at                  INTEGER NOT NULL,
        notes                    TEXT    NOT NULL DEFAULT '',
        UNIQUE (grp, store_host, url)
    );

    CREATE TABLE orders (
        id                   INTEGER PRIMARY KEY,
        key                  TEXT    NOT NULL UNIQUE,
        merchant             TEXT    NOT NULL,
        merchant_host        TEXT,
        order_no             TEXT,
        ordered_on           TEXT,
        total_cents          INTEGER,
        currency             TEXT    NOT NULL,
        items_json           TEXT    NOT NULL DEFAULT '[]',
        return_days          INTEGER,
        return_from_delivery INTEGER NOT NULL DEFAULT 1,
        return_note          TEXT    NOT NULL DEFAULT '',
        warranty_months      INTEGER,
        source               TEXT    NOT NULL,
        email_ref            TEXT
    );

    -- No foreign key to orders: a tracking number can be typed in before its order is ingested.
    CREATE TABLE shipments (
        id              INTEGER PRIMARY KEY,
        tracking_no     TEXT    NOT NULL UNIQUE,
        carrier         TEXT    NOT NULL,
        order_key       TEXT,
        status          TEXT    NOT NULL,
        eta             TEXT,
        delivered_on    TEXT,
        last_event      TEXT,
        last_checked_at INTEGER,
        link            TEXT    NOT NULL DEFAULT ''
    );
    CREATE INDEX shipments_order ON shipments (order_key);

    CREATE TABLE tracking_events (
        id          INTEGER PRIMARY KEY,
        shipment_id INTEGER NOT NULL REFERENCES shipments (id) ON DELETE CASCADE,
        at          INTEGER NOT NULL,
        status      TEXT    NOT NULL,
        location    TEXT,
        description TEXT    NOT NULL,
        UNIQUE (shipment_id, at, status, description)
    );

    CREATE TABLE deadlines (
        id        INTEGER PRIMARY KEY,
        order_key TEXT,
        kind      TEXT    NOT NULL,
        due_on    TEXT    NOT NULL,
        estimated INTEGER NOT NULL DEFAULT 0,
        what      TEXT    NOT NULL,
        done      INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX deadlines_due ON deadlines (done, due_on);
    -- One computed return and one warranty deadline per order.
    CREATE UNIQUE INDEX deadlines_order_kind ON deadlines (order_key, kind)
        WHERE order_key IS NOT NULL AND kind IN ('return', 'warranty');

    CREATE TABLE alerts (
        id    INTEGER PRIMARY KEY,
        key   TEXT    NOT NULL UNIQUE,
        kind  TEXT    NOT NULL,
        at    INTEGER NOT NULL,
        title TEXT    NOT NULL,
        body  TEXT    NOT NULL,
        url   TEXT,
        seen  INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX alerts_seen_at ON alerts (seen, at);

    CREATE TABLE host_state (
        host                TEXT PRIMARY KEY,
        last_request_ms     INTEGER,
        gap_ms              INTEGER,
        retry_not_before_ms INTEGER,
        blocked_until_ms    INTEGER,
        blocked_why         TEXT,
        robots_text         TEXT,
        robots_fetched_ms   INTEGER
    );
    "#,
    // 2: usage counters for tracking services with small quotas (Ship24 shipments a month, DHL
    // calls a day), so the counts hold across runs. One row per unit used.
    r#"
    CREATE TABLE counters (
        id      INTEGER PRIMARY KEY,
        service TEXT    NOT NULL,
        period  TEXT    NOT NULL,
        key     TEXT    NOT NULL DEFAULT '',
        at      INTEGER NOT NULL
    );
    CREATE INDEX counters_service_period ON counters (service, period);
    CREATE INDEX counters_service_key ON counters (service, key);
    "#,
];

/// How an upsert went. Every variant carries the row id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Upsert {
    /// A new row.
    Inserted(i64),
    /// An existing row took newer values.
    Updated(i64),
    /// The stored row already had these values; nothing was written.
    Unchanged(i64),
    /// The incoming values are older than the stored ones (offers: `seen_at`); kept the stored row.
    Older(i64),
}

impl Upsert {
    /// The row id.
    pub fn id(self) -> i64 {
        match self {
            Upsert::Inserted(id) | Upsert::Updated(id) | Upsert::Unchanged(id) | Upsert::Older(id) => id,
        }
    }

    /// True when the call wrote something.
    pub fn changed(self) -> bool {
        matches!(self, Upsert::Inserted(_) | Upsert::Updated(_))
    }
}

/// The shop-hub database. Not `Sync`: open one per thread.
pub struct Db {
    conn: Connection,
}

impl std::fmt::Debug for Db {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Db").field("path", &self.conn.path()).finish()
    }
}

impl Db {
    /// Opens (creating if needed) the database at `path` and brings its schema up to date.
    pub fn open(path: &Path) -> Result<Db> {
        let conn = Connection::open(path)
            .map_err(|e| Error::Storage(format!("cannot open {}: {e}", path.display())))?;
        Db::init(conn)
    }

    /// Makes today's copy beside the database if there is none yet (see [`copies`]).
    pub fn keep_day_copy(&self, path: &Path) -> Result<bool> {
        copies::keep(&self.conn, path, std::time::SystemTime::now()).map_err(Error::Storage)
    }

    /// Opens `%APPDATA%\shop-hub\shop.db` (or under `SHOP_HUB_DATA_DIR`), creating the folder.
    pub fn open_default() -> Result<Db> {
        let dir = crate::paths::ensure_data_dir()?;
        Db::open(&dir.join(crate::paths::DB_FILE))
    }

    /// A private in-memory database (tests, previews).
    pub fn open_in_memory() -> Result<Db> {
        Db::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Db> {
        conn.busy_timeout(BUSY_TIMEOUT)?;
        use_wal(&conn)?;
        conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA synchronous = NORMAL;")?;
        let fk: i64 = conn.query_row("PRAGMA foreign_keys", [], |r| r.get(0))?;
        if fk != 1 {
            return Err(Error::Storage("SQLite refused to turn foreign keys on".into()));
        }
        let db = Db { conn };
        db.migrate()?;
        Ok(db)
    }

    /// Brings the schema up to date in one write transaction. The version is read inside it, so
    /// when two processes open a new file at once, the second waits for the first and then finds
    /// nothing left to do (instead of creating the tables twice).
    fn migrate(&self) -> Result<()> {
        self.atomic(|db| {
            db.conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS schema_version (
                     version    INTEGER PRIMARY KEY,
                     applied_at INTEGER NOT NULL
                 );",
            )?;
            let current = db.schema_version()?;
            if current > SCHEMA_VERSION {
                return Err(Error::Storage(format!(
                    "this database has schema version {current}, but this shop-hub only knows up to {SCHEMA_VERSION}; use a newer shop-hub"
                )));
            }
            for (i, sql) in MIGRATIONS.iter().enumerate() {
                let to = i as i64 + 1;
                if to <= current {
                    continue;
                }
                db.atomic(|db| {
                    db.conn.execute_batch(sql)?;
                    db.conn.execute(
                        "INSERT INTO schema_version (version, applied_at) VALUES (?1, ?2)",
                        rusqlite::params![to, crate::date::now_ms()],
                    )?;
                    Ok(())
                })
                .map_err(|e| Error::Storage(format!("migration to schema {to} failed: {}", e.message())))?;
            }
            Ok(())
        })
    }

    /// The schema version stored in the database (0 for a brand-new file).
    pub fn schema_version(&self) -> Result<i64> {
        let v: Option<i64> = self
            .conn
            .query_row("SELECT MAX(version) FROM schema_version", [], |r| r.get(0))
            .optional()?
            .flatten();
        Ok(v.unwrap_or(0))
    }

    /// Runs `f` all-or-nothing: if it returns an error (or panics), everything it wrote is rolled
    /// back. Nests: the outermost call is a `BEGIN IMMEDIATE` transaction, inner calls are
    /// savepoints.
    ///
    /// `IMMEDIATE` takes the write lock up front, waiting up to the busy timeout when another
    /// process (the window, `shop check`) is writing. A deferred transaction that reads and then
    /// writes would instead fail with "database is locked" whenever the other process wrote in
    /// between, which no busy timeout can help.
    pub fn atomic<T>(&self, f: impl FnOnce(&Db) -> Result<T>) -> Result<T> {
        let outermost = self.conn.is_autocommit();
        self.conn.execute_batch(if outermost { "BEGIN IMMEDIATE" } else { "SAVEPOINT shop_hub_atomic" })?;
        let mut undo = Undo { conn: &self.conn, outermost, armed: true };
        let v = f(self)?;
        self.conn.execute_batch(if outermost { "COMMIT" } else { "RELEASE shop_hub_atomic" })?;
        undo.armed = false;
        Ok(v)
    }
}

/// Switches the file to WAL (an in-memory database answers "memory", which is fine). When two
/// processes open a brand-new file at once, SQLite answers "busy" here without waiting for the
/// busy timeout, so this waits and retries for up to [`BUSY_TIMEOUT`] itself.
fn use_wal(conn: &Connection) -> Result<()> {
    let deadline = Instant::now() + BUSY_TIMEOUT;
    loop {
        match conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get::<_, String>(0)) {
            Ok(_) => return Ok(()),
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == rusqlite::ErrorCode::DatabaseBusy && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => return Err(e.into()),
        }
    }
}

/// Rolls back an [`Db::atomic`] block that did not finish: an error, a failed commit, or a panic
/// unwinding through it (so a caught panic never leaves a transaction open on the connection).
struct Undo<'a> {
    conn: &'a Connection,
    outermost: bool,
    armed: bool,
}

impl Drop for Undo<'_> {
    fn drop(&mut self) {
        if self.armed {
            // Best effort: the caller reports the original error, not a rollback hiccup.
            let _ = self.conn.execute_batch(if self.outermost {
                "ROLLBACK"
            } else {
                "ROLLBACK TO shop_hub_atomic; RELEASE shop_hub_atomic"
            });
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Column helpers shared by the table modules
// ---------------------------------------------------------------------------------------------

/// A unit enum's serde name (`"kebab-case"`) for a TEXT column.
pub(crate) fn enum_str<T: Serialize>(v: &T) -> Result<String> {
    match serde_json::to_value(v) {
        Ok(serde_json::Value::String(s)) => Ok(s),
        Ok(other) => Err(Error::Storage(format!("expected a unit enum, got {other}"))),
        Err(e) => Err(Error::Storage(e.to_string())),
    }
}

fn conversion_error(idx: usize, msg: String) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        idx,
        rusqlite::types::Type::Text,
        Box::new(Error::Storage(msg)),
    )
}

/// Reads a unit enum from a TEXT column.
pub(crate) fn col_enum<T: DeserializeOwned>(row: &rusqlite::Row<'_>, idx: usize) -> rusqlite::Result<T> {
    let s: String = row.get(idx)?;
    serde_json::from_value(serde_json::Value::String(s.clone()))
        .map_err(|e| conversion_error(idx, format!("unknown value {s:?}: {e}")))
}

/// Reads a JSON column.
pub(crate) fn col_json<T: DeserializeOwned>(row: &rusqlite::Row<'_>, idx: usize) -> rusqlite::Result<T> {
    let s: String = row.get(idx)?;
    serde_json::from_str(&s).map_err(|e| conversion_error(idx, format!("bad JSON: {e}")))
}

/// `ups`, `fedex`, ... for named carriers; `other:<name>` for the rest.
pub(crate) fn carrier_to_db(c: &Carrier) -> Result<String> {
    match c {
        Carrier::Other(name) => Ok(format!("other:{name}")),
        named => enum_str(named),
    }
}

pub(crate) fn col_carrier(row: &rusqlite::Row<'_>, idx: usize) -> rusqlite::Result<Carrier> {
    let s: String = row.get(idx)?;
    if let Some(name) = s.strip_prefix("other:") {
        return Ok(Carrier::Other(name.to_string()));
    }
    serde_json::from_value(serde_json::Value::String(s.clone()))
        .map_err(|e| conversion_error(idx, format!("unknown carrier {s:?}: {e}")))
}

/// Turns "no row changed" into a NotFound error.
pub(crate) fn expect_changed(changed: usize, what: impl FnOnce() -> String) -> Result<()> {
    if changed == 0 {
        Err(Error::NotFound(what()))
    } else {
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    //! Invented fixtures for the storage tests. No real people, no real orders.
    use crate::model::*;

    pub fn watch_item(url: &str) -> WatchItem {
        WatchItem {
            id: 0,
            title: "Sample Lamp 4-piece".into(),
            url: url.into(),
            store_host: "example-store.com".into(),
            kind: StoreKind::Shopify,
            variant: Some("Matte Black".into()),
            target_cents: Some(4500),
            alert_on_restock: true,
            check_every_hours: 12,
            next_check_at: None,
            added_at: 1_700_000_000_000,
            notes: String::new(),
            active: true,
        }
    }

    pub fn order(key: &str) -> Order {
        Order {
            id: 0,
            key: key.into(),
            merchant: "Example Store".into(),
            merchant_host: Some("example-store.com".into()),
            order_no: Some("1001".into()),
            ordered_on: Some("2026-11-02".into()),
            total_cents: Some(4999),
            currency: "USD".into(),
            items: vec![OrderItem { title: "Desk lamp".into(), qty: 1, price_cents: Some(4999) }],
            return_days: Some(30),
            return_from_delivery: true,
            return_note: String::new(),
            warranty_months: Some(12),
            source: "manual".into(),
            email_ref: None,
        }
    }

    pub fn offer(group: &str, host: &str, price: i64) -> Offer {
        Offer {
            id: 0,
            group: group.into(),
            store_name: format!("Store {host}"),
            store_host: host.into(),
            url: format!("https://{host}/products/sample-lamp"),
            listing: "Sample Lamp, Matte Black".into(),
            price_cents: price,
            currency: "usd".into(),
            shipping_cents: None,
            free_shipping_over_cents: None,
            code: None,
            code_pct_off: None,
            member_price_cents: None,
            in_stock: Some(true),
            return_days: Some(30),
            return_from_delivery: false,
            return_note: String::new(),
            authorized: Authorized::Unknown,
            seen_at: 1000,
            notes: String::new(),
        }
    }

    pub fn shipment(no: &str, order_key: Option<&str>) -> Shipment {
        Shipment {
            id: 0,
            tracking_no: no.into(),
            carrier: Carrier::Ups,
            order_key: order_key.map(str::to_string),
            status: ShipStatus::InTransit,
            eta: None,
            delivered_on: None,
            last_event: None,
            last_checked_at: None,
            link: String::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_database_is_at_the_current_schema_with_foreign_keys_on() {
        let db = Db::open_in_memory().unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        let fk: i64 = db.conn.query_row("PRAGMA foreign_keys", [], |r| r.get(0)).unwrap();
        assert_eq!(fk, 1);
        for table in [
            "watch_items", "price_points", "offers", "orders", "shipments", "tracking_events", "deadlines",
            "alerts", "host_state", "counters",
        ] {
            let n: i64 = db
                .conn
                .query_row("SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1", [table], |r| r.get(0))
                .unwrap();
            assert_eq!(n, 1, "{table}");
        }
    }

    #[test]
    fn file_database_uses_wal_and_reopens_without_migrating_twice() {
        let dir = std::env::temp_dir().join(format!("shop-core-test-{}-{}", std::process::id(), crate::date::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("shop.db");
        {
            let db = Db::open(&path).unwrap();
            let mode: String = db.conn.query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap();
            assert_eq!(mode.to_ascii_lowercase(), "wal");
            db.add_watch_item(&test_support::watch_item("https://example-store.com/products/a")).unwrap();
        }
        {
            let db = Db::open(&path).unwrap();
            assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
            let rows: i64 = db.conn.query_row("SELECT COUNT(*) FROM schema_version", [], |r| r.get(0)).unwrap();
            assert_eq!(rows, SCHEMA_VERSION);
            assert_eq!(db.list_watch_items(true).unwrap().len(), 1);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_version_1_database_gains_the_counters_table_and_keeps_its_rows() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE schema_version (version INTEGER PRIMARY KEY, applied_at INTEGER NOT NULL);")
            .unwrap();
        conn.execute_batch(MIGRATIONS[0]).unwrap();
        conn.execute("INSERT INTO schema_version (version, applied_at) VALUES (1, 0)", []).unwrap();
        conn.execute(
            "INSERT INTO alerts (key, kind, at, title, body) VALUES ('k1', 'price-drop', 1, 'Old alert', 'kept')",
            [],
        )
        .unwrap();
        let db = Db::init(conn).unwrap();
        assert_eq!(db.schema_version().unwrap(), 2);
        assert_eq!(db.list_alerts(false).unwrap().len(), 1, "rows from version 1 are kept");
        db.record_count("ship24", "2026-11", "A", 1).unwrap();
        assert_eq!(db.count_used("ship24", "2026-11").unwrap(), 1);
    }

    /// The window and `shop check` are separate processes on one file. Here several connections
    /// open a brand-new file at the same moment (the WAL switch and the first migration race)
    /// and then each runs read-then-write transactions at once. None may fail with "database is
    /// locked". Repeated on fresh files, because the opening race is timing-dependent.
    #[test]
    fn connections_opening_a_new_file_and_writing_at_once_never_see_locked() {
        let dir = std::env::temp_dir().join(format!("shop-core-race-{}-{}", std::process::id(), crate::date::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        for attempt in 0..8 {
            race_on_a_new_file(&dir.join(format!("shop-{attempt}.db")));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn race_on_a_new_file(path: &Path) {
        use std::sync::{Arc, Barrier};
        const CONNS: usize = 4;
        const ROUNDS: usize = 15;
        let path = path.to_path_buf();
        let start = Arc::new(Barrier::new(CONNS));
        let handles: Vec<_> = (0..CONNS)
            .map(|t| {
                let (path, start) = (path.clone(), Arc::clone(&start));
                std::thread::spawn(move || -> Result<()> {
                    start.wait();
                    let db = Db::open(&path).map_err(|e| Error::Storage(format!("open: {e}")))?;
                    for r in 0..ROUNDS {
                        db.atomic(|db| {
                            // Read, then write: the write needs a lock another connection may hold.
                            let seen = db.list_alerts(false)?.len();
                            let alert = crate::model::Alert {
                                id: 0,
                                kind: crate::model::AlertKind::PriceDrop,
                                at: 1,
                                title: format!("conn {t} round {r}"),
                                body: format!("{seen} before"),
                                key: format!("race:{t}:{r}"),
                                url: None,
                                seen: false,
                            };
                            db.add_alert(&alert)?.ok_or_else(|| Error::Storage("duplicate".into()))?;
                            Ok(())
                        })?;
                    }
                    Ok(())
                })
            })
            .collect();
        let results: Vec<Result<()>> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        for (t, r) in results.iter().enumerate() {
            assert!(r.is_ok(), "connection {t}: {}", r.as_ref().unwrap_err());
        }
        let db = Db::open(&path).unwrap();
        assert_eq!(db.list_alerts(false).unwrap().len(), CONNS * ROUNDS);
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        let rows: i64 = db.conn.query_row("SELECT COUNT(*) FROM schema_version", [], |r| r.get(0)).unwrap();
        assert_eq!(rows, SCHEMA_VERSION, "each migration applied once");
    }

    #[test]
    fn atomic_rolls_back_after_a_panic_too() {
        let db = Db::open_in_memory().unwrap();
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _: Result<()> = db.atomic(|db| {
                db.add_watch_item(&test_support::watch_item("https://example-store.com/products/a"))?;
                panic!("a bug inside a transaction");
            });
        }));
        assert!(caught.is_err());
        assert!(db.conn.is_autocommit(), "no transaction left open");
        assert!(db.list_watch_items(false).unwrap().is_empty(), "the write was rolled back");
        db.add_watch_item(&test_support::watch_item("https://example-store.com/products/b")).unwrap();
        assert_eq!(db.list_watch_items(false).unwrap().len(), 1);
    }

    #[test]
    fn refuses_a_database_from_a_newer_build() {
        let db = Db::open_in_memory().unwrap();
        db.conn
            .execute("INSERT INTO schema_version (version, applied_at) VALUES (?1, 0)", [SCHEMA_VERSION + 1])
            .unwrap();
        let err = db.migrate().unwrap_err();
        assert!(matches!(err, Error::Storage(ref m) if m.contains("newer shop-hub")), "{err}");
    }

    #[test]
    fn atomic_rolls_back_on_error_and_nests() {
        let db = Db::open_in_memory().unwrap();
        let r: Result<()> = db.atomic(|db| {
            db.add_watch_item(&test_support::watch_item("https://example-store.com/products/a"))?;
            Err(Error::Invalid("stop".into()))
        });
        assert!(r.is_err());
        assert!(db.list_watch_items(true).unwrap().is_empty());

        db.atomic(|db| {
            db.add_watch_item(&test_support::watch_item("https://example-store.com/products/b"))?;
            let inner: Result<()> = db.atomic(|db| {
                db.add_watch_item(&test_support::watch_item("https://example-store.com/products/c"))?;
                Err(Error::Invalid("inner".into()))
            });
            assert!(inner.is_err());
            Ok(())
        })
        .unwrap();
        let urls: Vec<String> = db.list_watch_items(true).unwrap().into_iter().map(|i| i.url).collect();
        assert_eq!(urls, vec!["https://example-store.com/products/b".to_string()]);
    }

    #[test]
    fn carrier_and_enum_columns_round_trip() {
        assert_eq!(carrier_to_db(&Carrier::Fedex).unwrap(), "fedex");
        assert_eq!(carrier_to_db(&Carrier::AmazonLogistics).unwrap(), "amazon-logistics");
        assert_eq!(carrier_to_db(&Carrier::Other("Royal Mail".into())).unwrap(), "other:Royal Mail");
        assert_eq!(enum_str(&crate::model::ShipStatus::OutForDelivery).unwrap(), "out-for-delivery");
        assert!(enum_str(&Carrier::Other("x".into())).is_err());
        assert_eq!(Upsert::Older(4).id(), 4);
        assert!(Upsert::Inserted(1).changed() && !Upsert::Unchanged(1).changed());
    }
}
