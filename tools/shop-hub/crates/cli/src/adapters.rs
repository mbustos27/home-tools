//! The glue between the crates: each crate defines the small trait it needs, and these adapters
//! back them with shop_core's database (or shop_track's detection).
//!
//! - [`DbHostState`]: `shop_sources::HostState` over `shop_core::HostStateStore`, field for field,
//!   so a store's spacing, Retry-After, bot-check stop and robots.txt survive between runs.
//! - [`DbLedger`]: `shop_track::QuotaLedger` over the `counters` table, so Ship24's monthly and
//!   DHL's daily counts hold across runs.
//! - [`TrackDetect`]: `shop_core::ingest::CarrierDetect` through `shop_track`, read as `shop track add` reads.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use shop_core::ingest::{CarrierDetect, Detected};
use shop_core::model::HostState as CoreHostState;
use shop_core::{Db, HostStateStore};
use shop_sources::{HostRecord, HostState, RobotsCache};
use shop_track::QuotaLedger;

use crate::ops;

fn to_ms(v: Option<u64>) -> Option<i64> {
    v.map(|t| i64::try_from(t).unwrap_or(i64::MAX))
}

fn from_ms(v: Option<i64>) -> Option<u64> {
    v.map(|t| u64::try_from(t).unwrap_or(0))
}

/// shop_sources' record for a host from what shop_core stored. A stored robots.txt body without
/// a fetch time cannot happen (core refuses it), so robots needs the fetch time.
pub fn record_from(s: &CoreHostState) -> HostRecord {
    HostRecord {
        last_request_ms: from_ms(s.last_request_ms),
        gap_ms: from_ms(s.gap_ms),
        retry_not_before_ms: from_ms(s.retry_not_before_ms),
        blocked_until_ms: from_ms(s.blocked_until_ms),
        blocked_why: s.blocked_why.clone(),
        robots: from_ms(s.robots_fetched_ms).map(|fetched_at_ms| RobotsCache { fetched_at_ms, text: s.robots_text.clone() }),
    }
}

/// shop_core's row for `host` from shop_sources' record.
pub fn state_from(host: &str, r: &HostRecord) -> CoreHostState {
    CoreHostState {
        host: host.to_string(),
        last_request_ms: to_ms(r.last_request_ms),
        gap_ms: to_ms(r.gap_ms),
        retry_not_before_ms: to_ms(r.retry_not_before_ms),
        blocked_until_ms: to_ms(r.blocked_until_ms),
        blocked_why: r.blocked_why.clone(),
        robots_text: r.robots.as_ref().and_then(|c| c.text.clone()),
        robots_fetched_ms: to_ms(r.robots.as_ref().map(|c| c.fetched_at_ms)),
    }
}

/// Host manners kept in the database.
pub struct DbHostState<'a> {
    db: &'a Db,
}

impl<'a> DbHostState<'a> {
    pub fn new(db: &'a Db) -> DbHostState<'a> {
        DbHostState { db }
    }
}

impl HostState for DbHostState<'_> {
    fn load(&self, host: &str) -> Result<HostRecord, String> {
        self.db.load_host_state(host).map(|s| record_from(&s)).map_err(|e| e.to_string())
    }

    fn save(&self, host: &str, record: &HostRecord) -> Result<(), String> {
        self.db.save_host_state(&state_from(host, record)).map_err(|e| e.to_string())
    }

    /// One atomic reservation in the database, so the window's workers and `shop check` runs
    /// (each with its own connection) never take the same slot.
    fn reserve(&self, host: &str, gap_ms: u64, now_ms: u64) -> Result<Option<u64>, String> {
        let ms = |v: u64| i64::try_from(v).unwrap_or(i64::MAX);
        self.db
            .reserve_host_slot(host, ms(gap_ms), ms(now_ms), ms(shop_sources::MAX_CRAWL_DELAY_MS))
            .map(|slot| slot.map(|s| u64::try_from(s).unwrap_or(0)))
            .map_err(|e| e.to_string())
    }
}

/// Quota counts kept in the database. Opens its own connection on first use (the ledger is
/// shared across threads, a [`Db`] is not), so commands that never track open nothing.
///
/// When the database cannot be read the ledger answers "used up", so a client stops before a
/// service has to say no; a count that cannot be written is reported on stderr.
pub struct DbLedger {
    path: PathBuf,
    db: Mutex<Option<Db>>,
}

impl DbLedger {
    pub fn new(db_path: &Path) -> DbLedger {
        DbLedger { path: db_path.to_path_buf(), db: Mutex::new(None) }
    }

    fn with<T>(&self, f: impl FnOnce(&Db) -> shop_core::Result<T>) -> Result<T, String> {
        let mut guard = self.db.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            *guard = Some(Db::open(&self.path).map_err(|e| e.to_string())?);
        }
        match guard.as_ref() {
            Some(db) => f(db).map_err(|e| e.to_string()),
            None => Err("the quota ledger has no database".into()),
        }
    }
}

impl QuotaLedger for DbLedger {
    fn used(&self, service: &str, period: &str) -> u32 {
        self.with(|db| db.count_used(service, period)).unwrap_or(u32::MAX)
    }

    fn seen(&self, service: &str, key: &str) -> bool {
        self.with(|db| db.count_seen(service, key)).unwrap_or(false)
    }

    fn record(&self, service: &str, period: &str, key: &str) {
        if let Err(e) = self.with(|db| db.record_count(service, period, key, shop_core::date::now_ms())) {
            eprintln!("shop: could not count a {service} lookup in the quota ledger: {e}");
        }
    }
}

/// Carrier detection for `orders ingest`, the same as `shop track add` and the window
/// ([`ops::detect_written`], [`ops::stored_number`]): the best match whose check digit is not
/// wrong, read from the number as the email wrote it, with the carrier's public tracking page and
/// the carrier's own form of the number to store.
#[derive(Debug, Clone, Copy, Default)]
pub struct TrackDetect;

impl CarrierDetect for TrackDetect {
    fn detect(&self, written: &str) -> Detected {
        let m = ops::detect_written(written);
        let number = ops::stored_number(written, m.as_ref());
        let carrier = m.and_then(|m| {
            let link = m.url.or_else(|| shop_track::tracking_url(&m.carrier, &m.normalized))?;
            Some((m.carrier, link))
        });
        Detected { number, carrier }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shop_core::model::Carrier;

    #[test]
    fn host_records_map_one_to_one_both_ways() {
        let rec = HostRecord {
            last_request_ms: Some(1_794_916_800_000),
            gap_ms: Some(5_000),
            retry_not_before_ms: Some(1_794_916_860_000),
            blocked_until_ms: Some(1_795_003_200_000),
            blocked_why: Some("Cloudflare challenge".into()),
            robots: Some(RobotsCache { fetched_at_ms: 1_794_916_795_000, text: Some("User-agent: *\nDisallow: /cart\n".into()) }),
        };
        let state = state_from("store.example.com", &rec);
        assert_eq!(state.host, "store.example.com");
        assert_eq!(record_from(&state), rec);

        let no_robots_file = HostRecord { robots: Some(RobotsCache { fetched_at_ms: 7, text: None }), ..HostRecord::default() };
        assert_eq!(record_from(&state_from("a.example", &no_robots_file)), no_robots_file);
        assert_eq!(record_from(&state_from("a.example", &HostRecord::default())), HostRecord::default());
    }

    #[test]
    fn db_host_state_round_trips_through_sqlite() {
        let db = Db::open_in_memory().unwrap();
        let hs = DbHostState::new(&db);
        assert_eq!(hs.load("store.example.com").unwrap(), HostRecord::default());
        let rec = HostRecord {
            last_request_ms: Some(10),
            gap_ms: Some(5_000),
            robots: Some(RobotsCache { fetched_at_ms: 9, text: Some("User-agent: *\n".into()) }),
            ..HostRecord::default()
        };
        hs.save("store.example.com", &rec).unwrap();
        assert_eq!(hs.load("store.example.com").unwrap(), rec);
        assert!(hs.save("not a host", &rec).is_err(), "core's validation still applies");
    }

    #[test]
    fn db_host_state_reserves_like_the_sources_rule() {
        let db = Db::open_in_memory().unwrap();
        let hs = DbHostState::new(&db);
        let now = 1_794_916_800_000;
        for (last, gap) in [(None, 5_000), (Some(now - 1_000), 5_000), (Some(now + 4_000), 12_000), (Some(now + 50_000), 30_000), (Some(now + 9_000_000), 5_000)] {
            let host = format!("h{}.example.com", gap + last.map_or(0, |l: u64| l % 1_000_000));
            hs.save(&host, &HostRecord { last_request_ms: last, ..HostRecord::default() }).unwrap();
            let slot = hs.reserve(&host, gap, now).unwrap();
            assert_eq!(slot, shop_sources::next_slot(last, gap, now), "{last:?} {gap}");
            // A refused slot (more than a minute away) leaves the row as it was.
            assert_eq!(hs.load(&host).unwrap().last_request_ms, slot.or(last));
            assert_eq!(hs.load(&host).unwrap().gap_ms, slot.map(|_| gap));
        }
        assert!(hs.reserve("not a host", 5_000, now).is_err());
    }

    #[test]
    fn ledger_counts_persist_and_fail_safe() {
        let dir = crate::testdir("ledger");
        let path = dir.join("shop.db");
        {
            let l = DbLedger::new(&path);
            l.record("ship24", "2026-11", "1Z5R89390357567127");
            l.record("ship24", "2026-11", "9400111206206406260787");
            l.record("dhl", "2026-11-17", "");
        }
        let l = DbLedger::new(&path);
        assert_eq!(l.used("ship24", "2026-11"), 2);
        assert_eq!(l.used("dhl", "2026-11-17"), 1);
        assert!(l.seen("ship24", "1Z5R89390357567127"));
        assert!(!l.seen("dhl", "1Z5R89390357567127"));

        let broken = DbLedger::new(&dir.join("no-such-folder").join("shop.db"));
        assert_eq!(broken.used("ship24", "2026-11"), u32::MAX, "an unreadable ledger counts as used up");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn detection_gives_carrier_link_and_the_number_to_store() {
        let d = TrackDetect.detect("1Z5R89390357567127");
        let (c, link) = d.carrier.unwrap();
        assert_eq!((c, d.number.as_str()), (Carrier::Ups, "1Z5R89390357567127"));
        assert!(link.starts_with("https://www.ups.com/track"), "{link}");
        assert_eq!(TrackDetect.detect("hello"), Detected { number: "HELLO".into(), carrier: None });
    }

    // Review 2, #1 and #2: detection reads the number as written. A phone or order number keeps
    // the layout that gives it away; a FedEx number printed in fours with dashes is still FedEx.
    // Whatever the layout, the number to store is the carrier's own form.
    #[test]
    fn detection_reads_numbers_as_written() {
        let read = |w: &str| {
            let d = TrackDetect.detect(w);
            (d.number, d.carrier.map(|(c, _)| c))
        };
        assert_eq!(read("7712-3456-7890"), ("771234567890".into(), Some(Carrier::Fedex)));
        assert_eq!(read("7712 3456 7890"), ("771234567890".into(), Some(Carrier::Fedex)));
        assert_eq!(read("1z5r-8939-0357-5671-27"), ("1Z5R89390357567127".into(), Some(Carrier::Ups)));
        assert_eq!(read("1Z5R 8939 0357 5671 27"), ("1Z5R89390357567127".into(), Some(Carrier::Ups)));
        assert_eq!(read("1ls7119013618127-1"), ("1LS7119013618127-1".into(), Some(Carrier::Ontrac)), "LaserShip's -1 stays");
        for (phone_or_order, plain) in [
            ("212 555 0125", "2125550125"),
            ("212-555-0125", "2125550125"),
            ("1-212-555-0125", "12125550125"),
            ("12-34567-89012", "123456789012"),
            ("112-1234567-1234567", "11212345671234567"),
        ] {
            assert_eq!(read(phone_or_order), (plain.to_string(), None), "{phone_or_order}");
        }
    }
}
