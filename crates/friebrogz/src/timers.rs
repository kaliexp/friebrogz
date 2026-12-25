//! Deadlines for the periodic jobs (session/history/extension storage saves, tab policy check,
//! the delayed allocator purge after unloading). Pure bookkeeping: the app asks what is due and
//! when to wake next.

use std::time::{Duration, Instant};

pub const SESSION_DEBOUNCE: Duration = Duration::from_secs(2);
pub const HISTORY_EVERY: Duration = Duration::from_secs(60);
pub const NET_FLUSH_EVERY: Duration = Duration::from_secs(30);
pub const POLICY_EVERY: Duration = Duration::from_secs(30);
/// Servo frees a closed page's memory a moment after the WebView is dropped; purge again then.
pub const TRIM_DELAY: Duration = Duration::from_secs(3);

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Due {
    pub session: bool,
    pub history: bool,
    pub net_flush: bool,
    pub policy: bool,
    pub trim: bool,
}

impl Due {
    #[cfg(test)]
    pub fn any(&self) -> bool {
        self.session || self.history || self.net_flush || self.policy || self.trim
    }
}

pub struct Timers {
    /// Set by the first change after the last save; later changes join the same save.
    session_due: Option<Instant>,
    history_due: Instant,
    net_flush_due: Instant,
    policy_due: Instant,
    trim_due: Option<Instant>,
}

impl Timers {
    pub fn new(now: Instant) -> Timers {
        Timers {
            session_due: None,
            history_due: now + HISTORY_EVERY,
            net_flush_due: now + NET_FLUSH_EVERY,
            policy_due: now + POLICY_EVERY,
            trim_due: None,
        }
    }

    pub fn session_changed(&mut self, now: Instant) {
        self.session_due.get_or_insert(now + SESSION_DEBOUNCE);
    }

    pub fn trim_later(&mut self, now: Instant) {
        self.trim_due = Some(now + TRIM_DELAY);
    }

    /// Returns the jobs whose deadline has passed and schedules their next run.
    pub fn poll(&mut self, now: Instant) -> Due {
        let mut due = Due::default();
        if self.session_due.is_some_and(|at| at <= now) {
            self.session_due = None;
            due.session = true;
        }
        if self.trim_due.is_some_and(|at| at <= now) {
            self.trim_due = None;
            due.trim = true;
        }
        if self.history_due <= now {
            self.history_due = now + HISTORY_EVERY;
            due.history = true;
        }
        if self.net_flush_due <= now {
            self.net_flush_due = now + NET_FLUSH_EVERY;
            due.net_flush = true;
        }
        if self.policy_due <= now {
            self.policy_due = now + POLICY_EVERY;
            due.policy = true;
        }
        due
    }

    /// A policy check ran for another reason (memory tick): push the periodic one back.
    pub fn policy_ran(&mut self, now: Instant) {
        self.policy_due = now + POLICY_EVERY;
    }

    pub fn next_deadline(&self) -> Instant {
        let mut next = self.history_due.min(self.net_flush_due).min(self.policy_due);
        for at in [self.session_due, self.trim_due].into_iter().flatten() {
            next = next.min(at);
        }
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_changes_coalesce_into_one_save() {
        let t0 = Instant::now();
        let mut timers = Timers::new(t0);
        timers.session_changed(t0);
        timers.session_changed(t0 + Duration::from_secs(1));
        assert!(!timers.poll(t0 + Duration::from_secs(1)).session);
        assert!(timers.poll(t0 + SESSION_DEBOUNCE).session);
        assert!(!timers.poll(t0 + SESSION_DEBOUNCE + Duration::from_secs(1)).session);
    }

    #[test]
    fn a_change_after_a_save_schedules_a_new_one() {
        let t0 = Instant::now();
        let mut timers = Timers::new(t0);
        timers.session_changed(t0);
        assert!(timers.poll(t0 + SESSION_DEBOUNCE).session);
        let t1 = t0 + Duration::from_secs(10);
        timers.session_changed(t1);
        assert!(!timers.poll(t1).session);
        assert!(timers.poll(t1 + SESSION_DEBOUNCE).session);
    }

    #[test]
    fn periodic_jobs_reschedule_after_running() {
        let t0 = Instant::now();
        let mut timers = Timers::new(t0);
        assert!(!timers.poll(t0 + Duration::from_secs(29)).any());
        let due = timers.poll(t0 + NET_FLUSH_EVERY);
        assert_eq!(due, Due { net_flush: true, policy: true, ..Due::default() });
        assert!(!timers.poll(t0 + NET_FLUSH_EVERY + Duration::from_secs(1)).any());
        assert!(timers.poll(t0 + HISTORY_EVERY).history);
    }

    #[test]
    fn next_deadline_is_the_earliest_pending() {
        let t0 = Instant::now();
        let mut timers = Timers::new(t0);
        assert_eq!(timers.next_deadline(), t0 + NET_FLUSH_EVERY);
        timers.session_changed(t0);
        assert_eq!(timers.next_deadline(), t0 + SESSION_DEBOUNCE);
    }

    #[test]
    fn policy_ran_postpones_the_periodic_check() {
        let t0 = Instant::now();
        let mut timers = Timers::new(t0);
        let later = t0 + Duration::from_secs(20);
        timers.policy_ran(later);
        assert!(!timers.poll(t0 + POLICY_EVERY).policy);
        assert!(timers.poll(later + POLICY_EVERY).policy);
    }

    #[test]
    fn trim_runs_once_after_its_delay() {
        let t0 = Instant::now();
        let mut timers = Timers::new(t0);
        timers.trim_later(t0);
        assert_eq!(timers.next_deadline(), t0 + TRIM_DELAY);
        assert!(!timers.poll(t0 + Duration::from_secs(1)).trim);
        assert!(timers.poll(t0 + TRIM_DELAY).trim);
        assert!(!timers.poll(t0 + TRIM_DELAY + Duration::from_secs(1)).trim);
    }
}
