//! Usage counters for services with small quotas (Ship24's new shipments a month, DHL's calls a
//! day), kept in the database so the counts hold across runs. `shop_track` decides the limits;
//! this only counts. One row per unit used; nothing here is a key or a secret.

use rusqlite::{params, OptionalExtension};

use super::Db;
use crate::error::Result;
use crate::model::Ms;
use crate::valid;

/// Longest service name kept (`ship24`, `dhl`, ...).
pub const MAX_COUNTER_SERVICE: usize = 40;
/// Longest period kept (`YYYY-MM` or `YYYY-MM-DD`).
pub const MAX_COUNTER_PERIOD: usize = 20;
/// Longest key kept (a tracking number, or empty).
pub const MAX_COUNTER_KEY: usize = 100;

fn check(service: &str, period: Option<&str>, key: Option<&str>) -> Result<()> {
    valid::required_text("service", service, MAX_COUNTER_SERVICE)?;
    if let Some(p) = period {
        valid::required_text("period", p, MAX_COUNTER_PERIOD)?;
    }
    if let Some(k) = key {
        valid::text("key", k, MAX_COUNTER_KEY)?;
    }
    Ok(())
}

impl Db {
    /// Records one unit `service` used in `period` for `key` (a tracking number, or empty).
    pub fn record_count(&self, service: &str, period: &str, key: &str, at: Ms) -> Result<()> {
        check(service, Some(period), Some(key))?;
        self.conn.execute(
            "INSERT INTO counters (service, period, key, at) VALUES (?1, ?2, ?3, ?4)",
            params![service, period, key, at],
        )?;
        Ok(())
    }

    /// Units `service` used in `period`.
    pub fn count_used(&self, service: &str, period: &str) -> Result<u32> {
        check(service, Some(period), None)?;
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM counters WHERE service = ?1 AND period = ?2",
            params![service, period],
            |r| r.get(0),
        )?;
        Ok(u32::try_from(n).unwrap_or(u32::MAX))
    }

    /// When `key` was last recorded for `service` (the latest `at`, in any period), if ever.
    /// shop_sources keeps the time an item's product page was last read for its currency this
    /// way (service `currency-probe`, the item id as the key).
    pub fn last_counted_at(&self, service: &str, key: &str) -> Result<Option<Ms>> {
        check(service, None, Some(key))?;
        Ok(self.conn.query_row("SELECT MAX(at) FROM counters WHERE service = ?1 AND key = ?2", params![service, key], |r| r.get(0))?)
    }

    /// Whether `key` was ever recorded for `service`, in any period.
    pub fn count_seen(&self, service: &str, key: &str) -> Result<bool> {
        check(service, None, Some(key))?;
        Ok(self
            .conn
            .query_row("SELECT 1 FROM counters WHERE service = ?1 AND key = ?2 LIMIT 1", params![service, key], |_| Ok(()))
            .optional()?
            .is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Error;

    #[test]
    fn counts_per_service_and_period_and_remembers_keys() {
        let db = Db::open_in_memory().unwrap();
        db.record_count("ship24", "2026-11", "1Z5R89390357567127", 1).unwrap();
        db.record_count("ship24", "2026-11", "9400111206206406260787", 2).unwrap();
        db.record_count("ship24", "2026-12", "LX123", 3).unwrap();
        db.record_count("dhl", "2026-11-17", "", 4).unwrap();
        db.record_count("dhl", "2026-11-17", "", 5).unwrap();
        assert_eq!(db.count_used("ship24", "2026-11").unwrap(), 2);
        assert_eq!(db.count_used("ship24", "2026-10").unwrap(), 0);
        assert_eq!(db.count_used("dhl", "2026-11-17").unwrap(), 2, "every unit counts, even with the same key");
        assert!(db.count_seen("ship24", "LX123").unwrap());
        assert!(!db.count_seen("dhl", "LX123").unwrap());
        assert!(!db.count_seen("ship24", "nope").unwrap());
        assert_eq!(db.last_counted_at("ship24", "LX123").unwrap(), Some(3));
        assert_eq!(db.last_counted_at("dhl", "").unwrap(), Some(5), "the latest of several");
        assert_eq!(db.last_counted_at("dhl", "LX123").unwrap(), None);
        assert!(db.last_counted_at("", "x").is_err());
    }

    #[test]
    fn bad_input_is_refused_not_stored() {
        let db = Db::open_in_memory().unwrap();
        assert!(matches!(db.record_count("", "2026-11", "x", 1), Err(Error::Invalid(_))));
        assert!(matches!(db.record_count("ship24", " ", "x", 1), Err(Error::Invalid(_))));
        assert!(matches!(db.record_count("ship24", "2026-11", "a\nb", 1), Err(Error::Invalid(_))));
        assert!(matches!(db.record_count("ship24", "2026-11", &"9".repeat(101), 1), Err(Error::Invalid(_))));
        assert!(db.count_used("", "x").is_err());
        assert_eq!(db.count_used("ship24", "2026-11").unwrap(), 0);
    }

    #[test]
    fn counts_survive_reopening_the_file() {
        let dir = std::env::temp_dir().join(format!("shop-core-counters-{}-{}", std::process::id(), crate::date::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("shop.db");
        Db::open(&path).unwrap().record_count("ship24", "2026-11", "A", 1).unwrap();
        let db = Db::open(&path).unwrap();
        assert_eq!(db.count_used("ship24", "2026-11").unwrap(), 1);
        assert!(db.count_seen("ship24", "A").unwrap());
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
