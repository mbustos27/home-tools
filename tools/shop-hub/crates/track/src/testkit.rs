//! Test helpers shared by the client tests.

use std::sync::Arc;

use crate::{Deps, FakeClock, FakeHttp, MemoryLedger, TrackError, TrackResult};

/// 2026-11-17 12:00:00 UTC.
pub(crate) const T0: i64 = 1_794_916_800_000;

pub(crate) struct Kit {
    pub http: Arc<FakeHttp>,
    pub clock: Arc<FakeClock>,
    pub ledger: Arc<MemoryLedger>,
    pub deps: Deps,
}

pub(crate) fn kit() -> Kit {
    let http = Arc::new(FakeHttp::new());
    let clock = Arc::new(FakeClock::at(T0));
    let ledger = Arc::new(MemoryLedger::new());
    let deps = Deps::new(http.clone(), clock.clone(), ledger.clone());
    Kit { http, clock, ledger, deps }
}

/// Neither the message nor the debug form of an error contains any secret.
pub(crate) fn assert_no_leak(err: &TrackError, secrets: &[&str]) {
    let shown = format!("{err} | {err:?}");
    for s in secrets {
        assert!(!shown.contains(s), "secret leaked: {shown}");
    }
}

/// What the database takes as-is: every event passes core's check, with words, no control
/// characters, and descriptions and places of at most 300 characters; `carrier_says` the same.
pub(crate) fn assert_storable(r: &TrackResult) {
    for e in &r.events {
        shop_core::valid::tracking_event(e).unwrap_or_else(|err| panic!("{err:?}: {e:?}"));
        assert!(!e.description.trim().is_empty() && e.description.chars().count() <= 300, "{e:?}");
        assert!(e.location.as_ref().is_none_or(|l| !l.trim().is_empty() && l.chars().count() <= 300), "{e:?}");
    }
    shop_core::valid::required_text("carrier_says", &r.carrier_says, 300).unwrap_or_else(|err| panic!("{err:?}: {:?}", r.carrier_says));
}

/// `n` copies of `c`, for over-long answers.
pub(crate) fn long(c: char, n: usize) -> String {
    std::iter::repeat_n(c, n).collect()
}

/// Every request went to `host` over https, and no URL carries a secret.
pub(crate) fn assert_requests_stay_on(http: &FakeHttp, host: &str, secrets: &[&str]) {
    let reqs = http.requests();
    assert!(!reqs.is_empty());
    for r in reqs {
        assert_eq!(r.host().as_deref(), Some(host), "{r:?}");
        for s in secrets {
            assert!(!r.url.contains(s), "secret in URL: {}", r.url);
        }
    }
}

#[test]
fn t0_is_the_seventeenth_at_noon() {
    assert_eq!(crate::time::utc_date(T0), "2026-11-17");
    assert_eq!(T0 % 86_400_000, 12 * 3_600_000);
}
