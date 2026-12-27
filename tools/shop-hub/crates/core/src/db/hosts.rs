//! Per-host manners kept between runs: spacing, Retry-After, bot-check stops and the cached
//! robots.txt. `shop_sources` decides the rules; this only remembers them.
//!
//! The window's workers and `shop check` runs share these rows, so writes are built not to lose
//! each other's work: a request's time slot is taken in one atomic step
//! ([`HostStateStore::reserve_host_slot`]), and a save never moves a time back
//! ([`HostStateStore::save_host_state`]).

use rusqlite::{params, OptionalExtension, Row};

use super::Db;
use crate::error::{invalid, Result};
use crate::model::{HostState, Ms};
use crate::valid;

const HOST_COLS: &str =
    "host, last_request_ms, gap_ms, retry_not_before_ms, blocked_until_ms, blocked_why, robots_text, robots_fetched_ms";

/// Where per-host manners are kept. [`Db`] implements it; the sources crate's fetcher reads and
/// writes through it (the CLI adapts it to that crate's own host-state trait).
pub trait HostStateStore {
    /// What is known about `host` (lower case, optionally `:port`); a blank record with only
    /// `host` set when nothing is.
    fn load_host_state(&self, host: &str) -> Result<HostState>;
    /// Stores `state` over what is known about `state.host`, as a merge that never loses a newer
    /// write made meanwhile by another worker or process: the later `last_request_ms`,
    /// `retry_not_before_ms` and `blocked_until_ms` win (the pause with its `blocked_why`); the
    /// robots.txt text goes with its read time, the newer read winning (a record without one
    /// keeps the stored one); `gap_ms` is the given one, or the stored one when not given.
    /// [`Db::forget_host`] is the way to clear a host.
    fn save_host_state(&self, state: &HostState) -> Result<()>;
    /// Takes the next request slot for `host` atomically (`BEGIN IMMEDIATE` and one upsert, so
    /// two connections can never take the same slot) and returns it. The slot is `gap_ms` after
    /// the stored `last_request_ms` and never before `now_ms`; a stored time more than
    /// `max_ahead_ms` ahead (a clock that moved back) counts as `now_ms`. The slot is stored as
    /// `last_request_ms`, with `gap_ms`.
    ///
    /// `None` when that slot would be more than `max_ahead_ms` ahead (a long gap while another
    /// process is reading the host): nothing is taken and nothing changes. A slot is never
    /// moved closer to keep it within reach, so two slots are always at least `gap_ms` apart.
    fn reserve_host_slot(&self, host: &str, gap_ms: Ms, now_ms: Ms, max_ahead_ms: Ms) -> Result<Option<Ms>>;
}

/// The next slot for a stored host. ?2 now, ?3 gap, ?4 the furthest ahead a slot may be.
macro_rules! next_slot_sql {
    () => {
        "CASE
            WHEN host_state.last_request_ms IS NULL THEN ?2
            WHEN host_state.last_request_ms > ?2 + ?4 THEN ?2 + ?3
            ELSE MAX(?2, host_state.last_request_ms + ?3)
        END"
    };
}

/// One statement: insert the host with the slot "now", or move its slot forward when the next
/// one is within reach. When it isn't, the `WHERE` leaves the row alone and nothing is returned.
/// ?1 host, ?2 now, ?3 gap, ?4 the furthest ahead a slot may be.
const RESERVE_SQL: &str = concat!(
    "INSERT INTO host_state (host, last_request_ms, gap_ms) VALUES (?1, ?2, ?3)
     ON CONFLICT (host) DO UPDATE SET last_request_ms = ",
    next_slot_sql!(),
    ", gap_ms = ?3
     WHERE ",
    next_slot_sql!(),
    " <= ?2 + ?4
     RETURNING last_request_ms"
);

fn host_from_row(r: &Row<'_>) -> rusqlite::Result<HostState> {
    Ok(HostState {
        host: r.get(0)?,
        last_request_ms: r.get(1)?,
        gap_ms: r.get(2)?,
        retry_not_before_ms: r.get(3)?,
        blocked_until_ms: r.get(4)?,
        blocked_why: r.get(5)?,
        robots_text: r.get(6)?,
        robots_fetched_ms: r.get(7)?,
    })
}

impl HostStateStore for Db {
    fn load_host_state(&self, host: &str) -> Result<HostState> {
        valid::host_key("host", host)?;
        Ok(self
            .conn
            .query_row(&format!("SELECT {HOST_COLS} FROM host_state WHERE host = ?1"), [host], host_from_row)
            .optional()?
            .unwrap_or_else(|| HostState { host: host.to_string(), ..HostState::default() }))
    }

    fn save_host_state(&self, s: &HostState) -> Result<()> {
        valid::host_state(s)?;
        // `MAX(COALESCE(a, b), COALESCE(b, a))` is the later of two times, either may be NULL.
        // Every SET expression reads the old row, so the pause reason and the robots.txt text
        // are chosen by comparing the old and new times.
        self.conn.execute(
            &format!(
                "INSERT INTO host_state ({HOST_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT (host) DO UPDATE SET
                     blocked_why = CASE
                         WHEN host_state.blocked_until_ms IS NULL THEN excluded.blocked_why
                         WHEN excluded.blocked_until_ms >= host_state.blocked_until_ms THEN excluded.blocked_why
                         ELSE host_state.blocked_why
                     END,
                     robots_text = CASE
                         WHEN excluded.robots_fetched_ms IS NULL THEN host_state.robots_text
                         WHEN host_state.robots_fetched_ms > excluded.robots_fetched_ms THEN host_state.robots_text
                         ELSE excluded.robots_text
                     END,
                     robots_fetched_ms = MAX(COALESCE(host_state.robots_fetched_ms, excluded.robots_fetched_ms),
                                             COALESCE(excluded.robots_fetched_ms, host_state.robots_fetched_ms)),
                     last_request_ms = MAX(COALESCE(host_state.last_request_ms, excluded.last_request_ms),
                                           COALESCE(excluded.last_request_ms, host_state.last_request_ms)),
                     gap_ms = COALESCE(excluded.gap_ms, host_state.gap_ms),
                     retry_not_before_ms = MAX(COALESCE(host_state.retry_not_before_ms, excluded.retry_not_before_ms),
                                               COALESCE(excluded.retry_not_before_ms, host_state.retry_not_before_ms)),
                     blocked_until_ms = MAX(COALESCE(host_state.blocked_until_ms, excluded.blocked_until_ms),
                                            COALESCE(excluded.blocked_until_ms, host_state.blocked_until_ms))"
            ),
            params![
                s.host,
                s.last_request_ms,
                s.gap_ms,
                s.retry_not_before_ms,
                s.blocked_until_ms,
                s.blocked_why,
                s.robots_text,
                s.robots_fetched_ms
            ],
        )?;
        Ok(())
    }

    fn reserve_host_slot(&self, host: &str, gap_ms: Ms, now_ms: Ms, max_ahead_ms: Ms) -> Result<Option<Ms>> {
        valid::host_key("host", host)?;
        if gap_ms < 0 || now_ms < 0 || max_ahead_ms < 0 {
            return invalid("reserve: the gap, the time and the limit must not be negative");
        }
        // `atomic` takes the write lock first (`BEGIN IMMEDIATE`, waiting out the busy timeout),
        // so no other connection can read the same last slot in between; inside the caller's
        // transaction it is a savepoint. Its guard rolls back whatever fails after BEGIN, the
        // COMMIT included, so no transaction is ever left open on the connection.
        self.atomic(|db| {
            Ok(db
                .conn
                .query_row(RESERVE_SQL, params![host, now_ms, gap_ms, max_ahead_ms], |r| r.get::<_, Ms>(0))
                .optional()?)
        })
    }
}

impl Db {
    /// Every host shop-hub has manners for, by name.
    pub fn list_host_states(&self) -> Result<Vec<HostState>> {
        let mut stmt = self.conn.prepare(&format!("SELECT {HOST_COLS} FROM host_state ORDER BY host"))?;
        let rows = stmt.query_map([], host_from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Forgets a host's manners (spacing, waits, robots.txt). Returns whether anything was kept.
    pub fn forget_host(&self, host: &str) -> Result<bool> {
        Ok(self.conn.execute("DELETE FROM host_state WHERE host = ?1", [host])? > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_host_loads_blank_and_saves_round_trip() {
        let db = Db::open_in_memory().unwrap();
        let blank = db.load_host_state("example-store.com").unwrap();
        assert_eq!(blank, HostState { host: "example-store.com".into(), ..Default::default() });

        let s = HostState {
            host: "example-store.com".into(),
            last_request_ms: Some(1_800_000_000_000),
            gap_ms: Some(5_000),
            retry_not_before_ms: Some(1_800_000_060_000),
            blocked_until_ms: None,
            blocked_why: None,
            robots_text: Some("User-agent: *\r\nDisallow: /cart\r\nCrawl-delay: 10\r\n".into()),
            robots_fetched_ms: Some(1_799_999_000_000),
        };
        db.save_host_state(&s).unwrap();
        assert_eq!(db.load_host_state("example-store.com").unwrap(), s);

        // A save merges: times the new record leaves out are kept, a robots.txt read at the same
        // time is replaced (here by "no robots.txt"), the pause is added.
        let blocked = HostState {
            host: "example-store.com".into(),
            blocked_until_ms: Some(1_800_086_400_000),
            blocked_why: Some("The store answered with a bot check (HTTP 403 challenge).".into()),
            robots_fetched_ms: Some(1_799_999_000_000),
            ..Default::default()
        };
        db.save_host_state(&blocked).unwrap();
        let merged = HostState { blocked_until_ms: blocked.blocked_until_ms, blocked_why: blocked.blocked_why.clone(), robots_text: None, ..s.clone() };
        assert_eq!(db.load_host_state("example-store.com").unwrap(), merged);

        db.save_host_state(&HostState { host: "shop.example.net:8443".into(), ..Default::default() }).unwrap();
        let hosts: Vec<String> = db.list_host_states().unwrap().into_iter().map(|h| h.host).collect();
        assert_eq!(hosts, vec!["example-store.com", "shop.example.net:8443"]);
        assert!(db.forget_host("example-store.com").unwrap());
        assert!(!db.forget_host("example-store.com").unwrap());
        assert_eq!(db.load_host_state("example-store.com").unwrap().gap_ms, None);
    }

    #[test]
    fn bad_hosts_and_values_are_refused() {
        let db = Db::open_in_memory().unwrap();
        assert!(db.load_host_state("Example-Store.com").is_err());
        assert!(db.load_host_state("").is_err());
        let mut s = HostState { host: "example-store.com".into(), ..Default::default() };
        s.retry_not_before_ms = Some(-1);
        assert!(db.save_host_state(&s).is_err());
        s.retry_not_before_ms = None;
        s.robots_text = Some("Disallow: /".into());
        assert!(db.save_host_state(&s).is_err(), "robots text without its read time");
        assert!(db.list_host_states().unwrap().is_empty());
    }

    #[test]
    fn a_save_from_an_older_copy_never_moves_times_back_or_drops_a_pause() {
        let db = Db::open_in_memory().unwrap();
        let host = "example-store.com";
        let stale = db.load_host_state(host).unwrap();
        // Meanwhile another worker sends a request and meets a bot check.
        db.save_host_state(&HostState {
            host: host.into(),
            last_request_ms: Some(2_000),
            gap_ms: Some(5_000),
            blocked_until_ms: Some(90_000),
            blocked_why: Some("Cloudflare challenge".into()),
            retry_not_before_ms: Some(60_000),
            ..Default::default()
        })
        .unwrap();
        // The stale copy comes back with a fresh robots.txt read.
        db.save_host_state(&HostState { robots_text: Some("User-agent: *\n".into()), robots_fetched_ms: Some(3_000), ..stale }).unwrap();
        let now = db.load_host_state(host).unwrap();
        assert_eq!((now.last_request_ms, now.retry_not_before_ms, now.blocked_until_ms), (Some(2_000), Some(60_000), Some(90_000)));
        assert_eq!(now.blocked_why.as_deref(), Some("Cloudflare challenge"));
        assert_eq!((now.robots_text.as_deref(), now.robots_fetched_ms), (Some("User-agent: *\n"), Some(3_000)));
        assert_eq!(now.gap_ms, Some(5_000), "a record without a gap keeps the stored one");
        // An older robots.txt read never replaces a newer one; a later pause replaces an earlier.
        db.save_host_state(&HostState { host: host.into(), robots_text: None, robots_fetched_ms: Some(1_000), ..Default::default() }).unwrap();
        db.save_host_state(&HostState { host: host.into(), blocked_until_ms: Some(95_000), blocked_why: Some("HTTP 403 Forbidden".into()), ..Default::default() }).unwrap();
        let now = db.load_host_state(host).unwrap();
        assert_eq!((now.robots_text.as_deref(), now.robots_fetched_ms), (Some("User-agent: *\n"), Some(3_000)));
        assert_eq!((now.blocked_until_ms, now.blocked_why.as_deref()), (Some(95_000), Some("HTTP 403 Forbidden")));
    }

    const T: Ms = 1_800_000_000_000;

    #[test]
    fn reserving_spaces_slots_and_never_goes_far_ahead() {
        let db = Db::open_in_memory().unwrap();
        let h = "example-store.com";
        assert_eq!(db.reserve_host_slot(h, 5_000, T, 60_000).unwrap(), Some(T), "a new host goes now");
        assert_eq!(db.reserve_host_slot(h, 5_000, T, 60_000).unwrap(), Some(T + 5_000), "the next waits a gap");
        assert_eq!(db.reserve_host_slot(h, 5_000, T + 60_000, 60_000).unwrap(), Some(T + 60_000), "never in the past");
        let row = db.load_host_state(h).unwrap();
        assert_eq!((row.last_request_ms, row.gap_ms), (Some(T + 60_000), Some(5_000)));
        // Asked again and again at one moment: each slot a full gap after the last, until the
        // next would be more than the limit ahead; from then on nothing is taken.
        let slots: Vec<Option<Ms>> = (0..5).map(|_| db.reserve_host_slot(h, 30_000, T + 60_000, 60_000).unwrap()).collect();
        assert_eq!(slots, [Some(T + 90_000), Some(T + 120_000), None, None, None]);
        assert_eq!(db.load_host_state(h).unwrap().last_request_ms, Some(T + 120_000), "a refusal changes nothing");
        // A stored time far ahead (a clock moved back) is treated as now.
        db.save_host_state(&HostState { host: "far.example".into(), last_request_ms: Some(T + 10 * 86_400_000), ..Default::default() }).unwrap();
        assert_eq!(db.reserve_host_slot("far.example", 5_000, T, 60_000).unwrap(), Some(T + 5_000));
        // Robots-only rows (no request yet) go now; the rest of the row is untouched.
        db.save_host_state(&HostState { host: "robots.example".into(), robots_fetched_ms: Some(T), ..Default::default() }).unwrap();
        assert_eq!(db.reserve_host_slot("robots.example", 5_000, T + 1, 60_000).unwrap(), Some(T + 1));
        assert_eq!(db.load_host_state("robots.example").unwrap().robots_fetched_ms, Some(T));
        // Inside a transaction it joins it.
        let slot = db.atomic(|db| db.reserve_host_slot("tx.example", 5_000, T, 60_000)).unwrap();
        assert_eq!(slot, Some(T));
        assert!(db.reserve_host_slot("Bad Host", 5_000, T, 60_000).is_err());
        assert!(db.reserve_host_slot(h, -1, T, 60_000).is_err());
    }

    // Review 2, #3: under a 60 s crawl-delay, three processes asking within 200 ms. The second
    // waits the whole gap; the third would have to wait two minutes, so it gets no slot.
    #[test]
    fn a_long_gap_is_kept_or_the_reservation_is_refused() {
        let db = Db::open_in_memory().unwrap();
        let h = "slow.example";
        let a = db.reserve_host_slot(h, 60_000, T, 60_000).unwrap();
        let b = db.reserve_host_slot(h, 60_000, T + 100, 60_000).unwrap();
        let c = db.reserve_host_slot(h, 60_000, T + 200, 60_000).unwrap();
        assert_eq!((a, b), (Some(T), Some(T + 60_000)));
        assert_eq!(c, None, "the third would wait two minutes: refused, not squeezed in");
        assert_eq!(db.load_host_state(h).unwrap().last_request_ms, Some(T + 60_000));
    }

    // Review 2, #6: a failed COMMIT never leaves the reservation's transaction open.
    #[test]
    fn a_failed_commit_rolls_the_reservation_back() {
        let db = Db::open_in_memory().unwrap();
        // A deferred foreign-key violation makes COMMIT fail and leaves the transaction open.
        db.conn
            .execute_batch(
                "CREATE TEMP TABLE parent (id INTEGER PRIMARY KEY);
                 CREATE TEMP TABLE child (p INTEGER REFERENCES parent (id) DEFERRABLE INITIALLY DEFERRED);
                 CREATE TEMP TRIGGER fail_commit AFTER INSERT ON main.host_state BEGIN INSERT INTO child VALUES (1); END;",
            )
            .unwrap();
        assert!(db.reserve_host_slot("example-store.com", 5_000, T, 60_000).is_err(), "COMMIT failed");
        assert!(db.conn.is_autocommit(), "no transaction left open");
        db.conn.execute_batch("DROP TRIGGER fail_commit").unwrap();
        assert_eq!(db.load_host_state("example-store.com").unwrap().last_request_ms, None, "the slot was rolled back");
    }

    #[test]
    fn three_connections_under_a_long_gap_never_share_a_minute() {
        let dir = std::env::temp_dir().join(format!("shop-core-reserve-long-{}-{}", std::process::id(), crate::date::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("shop.db");
        Db::open(&path).unwrap();
        let start = std::sync::Barrier::new(3);
        let mut slots: Vec<Option<Ms>> = std::thread::scope(|s| {
            let workers: Vec<_> = (0..3)
                .map(|_| {
                    s.spawn(|| {
                        let db = Db::open(&path).unwrap();
                        start.wait();
                        db.reserve_host_slot("slow.example", 60_000, T, 60_000).unwrap()
                    })
                })
                .collect();
            workers.into_iter().map(|w| w.join().unwrap()).collect()
        });
        slots.sort_unstable();
        assert_eq!(slots, [None, Some(T), Some(T + 60_000)], "one goes now, one a full gap later, one is refused");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_threads_reserving_one_host_never_share_a_slot() {
        let dir = std::env::temp_dir().join(format!("shop-core-reserve-{}-{}", std::process::id(), crate::date::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("shop.db");
        Db::open(&path).unwrap();
        let slots: Vec<Ms> = std::thread::scope(|s| {
            let workers: Vec<_> = (0..2)
                .map(|_| {
                    s.spawn(|| {
                        let db = Db::open(&path).unwrap();
                        (0..15).map(|_| db.reserve_host_slot("example-store.com", 1_000, T, 1_000_000).unwrap().unwrap()).collect::<Vec<_>>()
                    })
                })
                .collect();
            workers.into_iter().flat_map(|w| w.join().unwrap()).collect()
        });
        let mut sorted = slots.clone();
        sorted.sort_unstable();
        let expected: Vec<Ms> = (0..30).map(|i| T + i * 1_000).collect();
        assert_eq!(sorted, expected, "30 reservations, 30 slots a gap apart");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn works_through_the_trait_object() {
        let db = Db::open_in_memory().unwrap();
        let store: &dyn HostStateStore = &db;
        store.save_host_state(&HostState { host: "example-store.com".into(), gap_ms: Some(7000), ..Default::default() }).unwrap();
        assert_eq!(store.load_host_state("example-store.com").unwrap().gap_ms, Some(7000));
    }
}
