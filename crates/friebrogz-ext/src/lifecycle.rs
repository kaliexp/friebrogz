//! Lifecycle of one background context: start on demand, stop after idle.
//!
//! Pure bookkeeping with an injected clock. The host asks `poll` what to do, performs the
//! start or stop, and reports back with `started` and `stopped`.
//!
//! Idle rule (the MV3 one): a running context stops after [`IDLE_TIMEOUT`] without activity
//! while no port is open and no message awaits an answer. A persistent MV2 background never
//! idles.

use std::time::{Duration, Instant};

pub const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
/// A context that has not reported in this long after its start was ordered is given up on.
pub const START_TIMEOUT: Duration = Duration::from_secs(20);
/// After a failed or crashed run, the next start waits this long.
pub const RESTART_COOLDOWN: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Stopped,
    Starting,
    Running,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Start,
    Stop,
}

#[derive(Clone, Debug)]
pub struct Lifecycle {
    persistent: bool,
    phase: Phase,
    since: Instant,
    last_activity: Instant,
    wanted: bool,
    ports: usize,
    pending: usize,
    failed_at: Option<Instant>,
}

impl Lifecycle {
    pub fn new(persistent: bool, now: Instant) -> Lifecycle {
        Lifecycle {
            persistent,
            phase: Phase::Stopped,
            since: now,
            last_activity: now,
            wanted: false,
            ports: 0,
            pending: 0,
            failed_at: None,
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn is_persistent(&self) -> bool {
        self.persistent
    }

    /// An event the context can observe arrived. A stopped context is started by the next
    /// `poll`; a running one counts it as activity.
    pub fn wake(&mut self, now: Instant) {
        match self.phase {
            Phase::Stopped => self.wanted = true,
            Phase::Starting => {}
            Phase::Running => self.last_activity = now,
        }
    }

    /// The running context did something (API call, handled event): extend the idle timer.
    pub fn activity(&mut self, now: Instant) {
        if self.phase == Phase::Running {
            self.last_activity = now;
        }
    }

    /// The context reported in (a poll). Only the first report after a start counts as
    /// activity: a running page polls again every few seconds, and that must not keep it alive.
    pub fn started(&mut self, now: Instant) {
        if self.phase != Phase::Running {
            self.phase = Phase::Running;
            self.since = now;
            self.last_activity = now;
        }
        self.failed_at = None;
    }

    /// The context is gone (stopped on request, closed by the page, crashed, disabled).
    pub fn stopped(&mut self, now: Instant, crashed: bool) {
        self.phase = Phase::Stopped;
        self.since = now;
        self.wanted = false;
        self.ports = 0;
        self.pending = 0;
        if crashed {
            self.failed_at = Some(now);
        }
    }

    pub fn set_ports(&mut self, ports: usize) {
        self.ports = ports;
    }

    pub fn set_pending(&mut self, pending: usize) {
        self.pending = pending;
    }

    fn busy(&self) -> bool {
        self.persistent || self.ports > 0 || self.pending > 0
    }

    fn cooldown_end(&self) -> Option<Instant> {
        self.failed_at.map(|at| at + RESTART_COOLDOWN)
    }

    /// What the host must do now, if anything. Transitions state on the way: a returned
    /// `Start` moves to `Starting`, a returned `Stop` to `Stopped`.
    pub fn poll(&mut self, now: Instant) -> Option<Command> {
        match self.phase {
            Phase::Stopped => {
                if self.wanted && self.cooldown_end().is_none_or(|end| now >= end) {
                    self.wanted = false;
                    self.phase = Phase::Starting;
                    self.since = now;
                    self.last_activity = now;
                    return Some(Command::Start);
                }
                None
            }
            Phase::Starting => {
                if now.duration_since(self.since) >= START_TIMEOUT {
                    self.stopped(now, true);
                    return Some(Command::Stop);
                }
                None
            }
            Phase::Running => {
                if !self.busy() && now.duration_since(self.last_activity) >= IDLE_TIMEOUT {
                    self.stopped(now, false);
                    return Some(Command::Stop);
                }
                None
            }
        }
    }

    /// When `poll` next has something to say, for the host's timer.
    pub fn next_deadline(&self, now: Instant) -> Option<Instant> {
        match self.phase {
            Phase::Stopped => self
                .wanted
                .then(|| self.cooldown_end().map_or(now, |end| end.max(now))),
            Phase::Starting => Some(self.since + START_TIMEOUT),
            Phase::Running => (!self.busy()).then(|| self.last_activity + IDLE_TIMEOUT),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    fn running(persistent: bool) -> (Lifecycle, Instant) {
        let t0 = Instant::now();
        let mut lc = Lifecycle::new(persistent, t0);
        lc.wake(t0);
        assert_eq!(lc.poll(t0), Some(Command::Start));
        lc.started(t0);
        (lc, t0)
    }

    #[test]
    fn stopped_context_starts_only_when_woken() {
        let t0 = Instant::now();
        let mut lc = Lifecycle::new(false, t0);
        assert_eq!(lc.poll(t0), None);
        assert_eq!(lc.next_deadline(t0), None);
        lc.wake(t0);
        assert_eq!(lc.poll(t0), Some(Command::Start));
        assert_eq!(lc.phase(), Phase::Starting);
        assert_eq!(lc.poll(t0), None, "one start per wake");
    }

    #[test]
    fn stops_after_thirty_idle_seconds_and_restarts_on_the_next_event() {
        let (mut lc, t0) = running(false);
        assert_eq!(lc.poll(t0 + secs(29)), None);
        assert_eq!(lc.next_deadline(t0), Some(t0 + IDLE_TIMEOUT));
        assert_eq!(lc.poll(t0 + secs(30)), Some(Command::Stop));
        assert_eq!(lc.phase(), Phase::Stopped);

        let t1 = t0 + secs(100);
        lc.wake(t1);
        assert_eq!(lc.poll(t1), Some(Command::Start));
        lc.started(t1);
        assert_eq!(lc.phase(), Phase::Running);
        assert_eq!(lc.poll(t1 + secs(29)), None);
        assert_eq!(lc.poll(t1 + secs(30)), Some(Command::Stop));
    }

    #[test]
    fn activity_and_events_extend_the_idle_timer() {
        let (mut lc, t0) = running(false);
        lc.activity(t0 + secs(20));
        assert_eq!(lc.poll(t0 + secs(30)), None);
        lc.wake(t0 + secs(45));
        assert_eq!(lc.poll(t0 + secs(60)), None);
        assert_eq!(lc.poll(t0 + secs(75)), Some(Command::Stop));
    }

    #[test]
    fn open_ports_and_pending_messages_keep_it_alive() {
        let (mut lc, t0) = running(false);
        lc.set_ports(1);
        assert_eq!(lc.poll(t0 + secs(600)), None);
        assert_eq!(lc.next_deadline(t0), None);
        lc.set_ports(0);
        lc.set_pending(2);
        assert_eq!(lc.poll(t0 + secs(600)), None);
        lc.set_pending(0);
        assert_eq!(lc.poll(t0 + secs(600)), Some(Command::Stop));
    }

    #[test]
    fn polling_again_does_not_extend_the_idle_timer() {
        let (mut lc, t0) = running(false);
        for s in [10, 20, 29] {
            lc.started(t0 + secs(s));
        }
        assert_eq!(lc.poll(t0 + secs(30)), Some(Command::Stop));
    }

    #[test]
    fn persistent_context_never_idles() {
        let (mut lc, t0) = running(true);
        assert_eq!(lc.poll(t0 + secs(86_400)), None);
        assert_eq!(lc.next_deadline(t0), None);
        lc.stopped(t0 + secs(10), false);
        assert_eq!(lc.phase(), Phase::Stopped);
    }

    #[test]
    fn a_context_that_never_reports_in_is_given_up_on() {
        let t0 = Instant::now();
        let mut lc = Lifecycle::new(false, t0);
        lc.wake(t0);
        assert_eq!(lc.poll(t0), Some(Command::Start));
        assert_eq!(lc.poll(t0 + secs(19)), None);
        assert_eq!(lc.poll(t0 + secs(20)), Some(Command::Stop));
        // Events that arrive during the cooldown wait for it.
        let t1 = t0 + secs(21);
        lc.wake(t1);
        assert_eq!(lc.poll(t1), None);
        assert_eq!(lc.next_deadline(t1), Some(t0 + secs(25)));
        assert_eq!(lc.poll(t0 + secs(25)), Some(Command::Start));
    }

    #[test]
    fn crash_resets_counters_and_applies_the_cooldown() {
        let (mut lc, t0) = running(false);
        lc.set_ports(3);
        lc.set_pending(1);
        lc.stopped(t0 + secs(1), true);
        lc.wake(t0 + secs(2));
        assert_eq!(lc.poll(t0 + secs(2)), None);
        assert_eq!(lc.poll(t0 + secs(6)), Some(Command::Start));
        lc.started(t0 + secs(7));
        assert_eq!(lc.poll(t0 + secs(37)), Some(Command::Stop), "counters did not survive the crash");
    }

    #[test]
    fn a_clean_stop_has_no_cooldown() {
        let (mut lc, t0) = running(false);
        assert_eq!(lc.poll(t0 + secs(30)), Some(Command::Stop));
        lc.wake(t0 + secs(31));
        assert_eq!(lc.poll(t0 + secs(31)), Some(Command::Start));
    }
}
