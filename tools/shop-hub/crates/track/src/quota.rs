//! Usage counts for plans with small quotas (Ship24's 10 new shipments a month, DHL's 250 calls a
//! day), so the clients stop before the service has to say no.
//!
//! Every client gets its ledger from [`Deps`](crate::Deps); no constructor picks one by itself.
//! The CLI passes a ledger kept in shop-hub's database, so the counts hold across runs.
//! [`MemoryLedger`] counts within one process only: for tests and throwaway runs.

use std::sync::Mutex;

use crate::http::lock;

pub trait QuotaLedger: Send + Sync {
    /// Units `service` used in `period` (`YYYY-MM` or `YYYY-MM-DD`).
    fn used(&self, service: &str, period: &str) -> u32;
    /// Whether `key` (a tracking number) was ever recorded for `service`, in any period.
    fn seen(&self, service: &str, key: &str) -> bool;
    /// Records one unit used by `key` in `period`.
    fn record(&self, service: &str, period: &str, key: &str);
}

/// Counts in memory only, forgotten when the process ends: for tests and throwaway runs, never
/// for the real program (a fresh count every run would let Ship24's free shipments run out).
#[derive(Debug, Default)]
pub struct MemoryLedger {
    entries: Mutex<Vec<(String, String, String)>>,
}

impl MemoryLedger {
    pub fn new() -> MemoryLedger {
        MemoryLedger::default()
    }
}

impl QuotaLedger for MemoryLedger {
    fn used(&self, service: &str, period: &str) -> u32 {
        lock(&self.entries).iter().filter(|(s, p, _)| s == service && p == period).count() as u32
    }
    fn seen(&self, service: &str, key: &str) -> bool {
        lock(&self.entries).iter().any(|(s, _, k)| s == service && k == key)
    }
    fn record(&self, service: &str, period: &str, key: &str) {
        lock(&self.entries).push((service.into(), period.into(), key.into()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_per_service_and_period() {
        let l = MemoryLedger::new();
        l.record("ship24", "2026-11", "A");
        l.record("ship24", "2026-11", "B");
        l.record("ship24", "2026-12", "C");
        l.record("dhl", "2026-11-17", "");
        assert_eq!(l.used("ship24", "2026-11"), 2);
        assert_eq!(l.used("ship24", "2026-10"), 0);
        assert!(l.seen("ship24", "C"));
        assert!(!l.seen("dhl", "C"));
    }
}
