//! Transfer rates: bytes counted as they arrive or leave, and the rate over the last few seconds.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// The span a rate is measured over.
pub const WINDOW: Duration = Duration::from_secs(5);

/// Bytes moved, with the rate over the last [`WINDOW`].
#[derive(Clone, Debug, Default)]
pub struct Meter {
    recent: VecDeque<(Instant, u64)>,
    total: u64,
    first: Option<Instant>,
    last: Option<Instant>,
}

impl Meter {
    /// Counts `bytes` moved at `now`.
    pub fn add(&mut self, now: Instant, bytes: u64) {
        self.total = self.total.saturating_add(bytes);
        self.first.get_or_insert(now);
        self.last = Some(now);
        self.recent.push_back((now, bytes));
        while self.recent.front().is_some_and(|(t, _)| now.saturating_duration_since(*t) > WINDOW) {
            self.recent.pop_front();
        }
    }

    /// Bytes per second over the last [`WINDOW`] (over the time since the first bytes when that is shorter, and at
    /// least one second).
    pub fn rate(&self, now: Instant) -> u64 {
        let Some(first) = self.first else { return 0 };
        let sum: u64 =
            self.recent.iter().filter(|(t, _)| now.saturating_duration_since(*t) <= WINDOW).map(|x| x.1).sum();
        let span = now.saturating_duration_since(first).clamp(Duration::from_secs(1), WINDOW);
        (sum as f64 / span.as_secs_f64()) as u64
    }

    /// Every byte counted.
    pub fn total(&self) -> u64 {
        self.total
    }

    /// When bytes were last counted.
    pub fn last(&self) -> Option<Instant> {
        self.last
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_over_the_window() {
        let t0 = Instant::now();
        let mut m = Meter::default();
        assert_eq!(m.rate(t0), 0);
        m.add(t0, 1000);
        // At least a second.
        assert_eq!(m.rate(t0), 1000);
        for i in 1..=10 {
            m.add(t0 + Duration::from_secs(i), 1000);
        }
        let now = t0 + Duration::from_secs(10);
        // Six additions within the last five seconds (5..=10).
        assert_eq!(m.rate(now), 1200);
        assert_eq!(m.total(), 11_000);
        assert_eq!(m.rate(now + Duration::from_secs(6)), 0);
        assert_eq!(m.last(), Some(now));
    }
}
