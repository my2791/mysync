//! Slows down guessing: after too many failed attempts from one address, or
//! on one account, further attempts are refused for a while.
//!
//! Only failures count, and only sign-in style checks (password, code). The
//! counts live in memory; restarting the server forgets them.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy)]
pub struct Rule {
    pub failures: usize,
    pub within: Duration,
}

/// From one address: 10 failures in a quarter of an hour.
pub const PER_ADDRESS: Rule = Rule { failures: 10, within: Duration::from_secs(15 * 60) };
/// On one account, from anywhere: 50 failures in an hour. Loose on purpose, so
/// that somebody else's guessing does not easily lock the owner out; and
/// where the account is at home it does not at all (`App::guarded`).
pub const PER_ACCOUNT: Rule = Rule { failures: 50, within: Duration::from_secs(60 * 60) };

#[derive(Default)]
pub struct Limiter {
    failures: Mutex<HashMap<String, VecDeque<Instant>>>,
}

impl Limiter {
    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<String, VecDeque<Instant>>> {
        self.failures.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// How long to wait before the next attempt, if at all.
    pub fn blocked(&self, keys: &[(String, Rule)], now: Instant) -> Option<Duration> {
        let map = self.map();
        keys.iter()
            .filter_map(|(key, rule)| {
                let recent: Vec<&Instant> =
                    map.get(key)?.iter().filter(|at| now.duration_since(**at) < rule.within).collect();
                // Free again once the oldest of the last `failures` has aged out.
                (recent.len() >= rule.failures)
                    .then(|| rule.within - now.duration_since(*recent[recent.len() - rule.failures]))
            })
            .max()
    }

    pub fn failed(&self, keys: &[(String, Rule)], now: Instant) {
        let mut map = self.map();
        for (key, rule) in keys {
            let times = map.entry(key.clone()).or_default();
            while times.front().is_some_and(|at| now.duration_since(*at) >= rule.within) {
                times.pop_front();
            }
            times.push_back(now);
            if times.len() > rule.failures {
                times.pop_front();
            }
        }
        // Keep the table small whatever is thrown at it.
        if map.len() > 10_000 {
            let longest = PER_ACCOUNT.within.max(PER_ADDRESS.within);
            map.retain(|_, times| times.back().is_some_and(|at| now.duration_since(*at) < longest));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_after_the_limit_and_lets_go_again() {
        let limiter = Limiter::default();
        let rule = Rule { failures: 3, within: Duration::from_secs(60) };
        let keys = [("address:1.2.3.4".to_string(), rule)];
        let start = Instant::now();
        for i in 0..3 {
            assert_eq!(limiter.blocked(&keys, start + Duration::from_secs(i)), None);
            limiter.failed(&keys, start + Duration::from_secs(i));
        }
        assert_eq!(limiter.blocked(&keys, start + Duration::from_secs(10)), Some(Duration::from_secs(50)));
        let other = [("address:5.6.7.8".to_string(), rule)];
        assert_eq!(limiter.blocked(&other, start + Duration::from_secs(10)), None);
        // The first failure has aged out: one attempt is free again.
        assert_eq!(limiter.blocked(&keys, start + Duration::from_secs(60)), None);
        limiter.failed(&keys, start + Duration::from_secs(60));
        assert_eq!(limiter.blocked(&keys, start + Duration::from_secs(60)), Some(Duration::from_secs(1)));
    }
}
