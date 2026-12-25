//! Fixed-window rate limiter, one counter per key.

use std::collections::HashMap;
use std::time::{Duration, Instant};

pub struct RateLimiter {
    limit: u32,
    window: Duration,
    windows: HashMap<String, (Instant, u32)>,
}

impl RateLimiter {
    pub fn new(limit: u32, window: Duration) -> RateLimiter {
        RateLimiter {
            limit,
            window,
            windows: HashMap::new(),
        }
    }

    /// Counts one request for `key`; false when the key is over its limit in the current window.
    pub fn allow(&mut self, key: &str, now: Instant) -> bool {
        if let Some((start, count)) = self.windows.get_mut(key) {
            if now.saturating_duration_since(*start) >= self.window {
                *start = now;
                *count = 1;
                return true;
            }
            if *count >= self.limit {
                return false;
            }
            *count += 1;
            return true;
        }
        self.windows.insert(key.to_owned(), (now, 1));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_per_key_and_resets() {
        let mut rl = RateLimiter::new(3, Duration::from_secs(1));
        let t0 = Instant::now();
        assert!(rl.allow("a", t0));
        assert!(rl.allow("a", t0));
        assert!(rl.allow("a", t0));
        assert!(!rl.allow("a", t0));
        assert!(rl.allow("b", t0), "other keys are independent");
        assert!(!rl.allow("a", t0 + Duration::from_millis(999)));
        assert!(rl.allow("a", t0 + Duration::from_secs(1)), "new window");
        assert!(rl.allow("a", t0 + Duration::from_secs(1)));
        assert!(rl.allow("a", t0 + Duration::from_secs(1)));
        assert!(!rl.allow("a", t0 + Duration::from_secs(1)));
    }
}
