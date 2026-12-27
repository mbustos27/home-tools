//! Jitter for check schedules: each item's next check moves by up to ±10% of its interval, so
//! items added together drift apart instead of hitting stores in bursts.
//!
//! The randomness is injectable: tests pass a seeded [`SplitMix64`] or a closure.

use crate::model::Ms;

/// How far a check may move, as a percentage of its interval (either way).
pub const JITTER_PCT: i64 = 10;

/// A source of random `u64`s. Implemented by [`SplitMix64`] and by any `FnMut() -> u64`.
pub trait Rng {
    /// The next random value.
    fn next_u64(&mut self) -> u64;
}

impl<F: FnMut() -> u64> Rng for F {
    fn next_u64(&mut self) -> u64 {
        self()
    }
}

/// A small, fast, seedable generator (SplitMix64). Not for secrets; fine for spreading checks.
#[derive(Debug, Clone)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    /// A generator with a fixed seed: the same seed gives the same sequence.
    pub fn new(seed: u64) -> SplitMix64 {
        SplitMix64 { state: seed }
    }

    /// A generator seeded from the clock and the process id.
    pub fn from_clock() -> SplitMix64 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        SplitMix64::new(nanos ^ (u64::from(std::process::id()) << 32))
    }
}

impl Rng for SplitMix64 {
    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

/// `interval_ms` moved by a uniform random amount in `[-10%, +10%]` of itself. A zero or
/// negative interval comes back unchanged.
pub fn jittered_ms(interval_ms: Ms, rng: &mut dyn Rng) -> Ms {
    if interval_ms <= 0 {
        return interval_ms;
    }
    let span = interval_ms / 100 * JITTER_PCT + (interval_ms % 100) * JITTER_PCT / 100;
    if span == 0 {
        return interval_ms;
    }
    // span <= interval/10, so 2*span+1 fits easily in u64.
    let width = (span as u64) * 2 + 1;
    let offset = (rng.next_u64() % width) as i64 - span;
    interval_ms + offset
}

#[cfg(test)]
mod tests {
    use super::*;

    const TWELVE_HOURS: Ms = 12 * 3_600_000;

    #[test]
    fn stays_within_ten_percent_and_uses_the_whole_range() {
        let mut rng = SplitMix64::new(42);
        let (mut lo, mut hi) = (Ms::MAX, Ms::MIN);
        for _ in 0..20_000 {
            let v = jittered_ms(TWELVE_HOURS, &mut rng);
            assert!((TWELVE_HOURS * 9 / 10..=TWELVE_HOURS * 11 / 10).contains(&v), "{v}");
            lo = lo.min(v);
            hi = hi.max(v);
        }
        // Spread close to both edges, so it is really ±10% and not a constant.
        assert!(lo < TWELVE_HOURS * 91 / 100, "lo {lo}");
        assert!(hi > TWELVE_HOURS * 109 / 100, "hi {hi}");
    }

    #[test]
    fn seeded_is_repeatable_and_closures_work() {
        let a: Vec<Ms> = {
            let mut r = SplitMix64::new(7);
            (0..5).map(|_| jittered_ms(TWELVE_HOURS, &mut r)).collect()
        };
        let b: Vec<Ms> = {
            let mut r = SplitMix64::new(7);
            (0..5).map(|_| jittered_ms(TWELVE_HOURS, &mut r)).collect()
        };
        assert_eq!(a, b);
        // A fixed "random" value of 0 gives the earliest time; the largest gives the latest.
        let span = TWELVE_HOURS / 10;
        assert_eq!(jittered_ms(TWELVE_HOURS, &mut || 0u64), TWELVE_HOURS - span);
        assert_eq!(jittered_ms(TWELVE_HOURS, &mut || (2 * span) as u64), TWELVE_HOURS + span);
        assert_eq!(jittered_ms(TWELVE_HOURS, &mut || span as u64), TWELVE_HOURS);
    }

    #[test]
    fn degenerate_intervals() {
        assert_eq!(jittered_ms(0, &mut || 123u64), 0);
        assert_eq!(jittered_ms(-5, &mut || 123u64), -5);
        assert_eq!(jittered_ms(5, &mut || 123u64), 5);
        let big = Ms::MAX / 2;
        let v = jittered_ms(big, &mut || u64::MAX);
        assert!(v > 0);
        let _ = SplitMix64::from_clock().next_u64();
    }
}
