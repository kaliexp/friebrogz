//! Decides which loaded tabs to unload.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use crate::sysmem::Pressure;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabSnapshot {
    pub id: u64,
    pub loaded: bool,
    pub active: bool,
    pub pinned: bool,
    pub audible: bool,
    pub last_active: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    pub max_live_tabs: usize,
    pub unload_after: Duration,
}

/// Ids of tabs to unload, least recently active first, without duplicates.
///
/// Never selects active, audible or already unloaded tabs.
/// - Normal: tabs idle longer than `unload_after` (pinned exempt), then least recently used
///   tabs until at most `max_live_tabs` remain loaded (pinned last).
/// - Moderate: as Normal with the cap halved (minimum 1); pinned tabs are not exempt from idle.
/// - Critical: every eligible tab.
pub fn tabs_to_unload(tabs: &[TabSnapshot], policy: &Policy, pressure: Pressure, now: Instant) -> Vec<u64> {
    let mut seen = HashSet::new();
    let unique: Vec<&TabSnapshot> = tabs.iter().filter(|t| seen.insert(t.id)).collect();

    let mut eligible: Vec<&TabSnapshot> =
        unique.iter().copied().filter(|t| t.loaded && !t.active && !t.audible).collect();
    eligible.sort_by_key(|t| t.last_active);

    if pressure == Pressure::Critical {
        return eligible.iter().map(|t| t.id).collect();
    }

    let (cap, pinned_idle_exempt) = match pressure {
        Pressure::Normal => (policy.max_live_tabs, true),
        _ => ((policy.max_live_tabs / 2).max(1), false),
    };

    let mut chosen: HashSet<u64> = eligible
        .iter()
        .filter(|t| {
            let idle = now.saturating_duration_since(t.last_active) > policy.unload_after;
            idle && !(pinned_idle_exempt && t.pinned)
        })
        .map(|t| t.id)
        .collect();

    let loaded = unique.iter().filter(|t| t.loaded).count();
    let mut excess = (loaded - chosen.len()).saturating_sub(cap);
    if excess > 0 {
        let unpinned_first = eligible
            .iter()
            .filter(|t| !t.pinned)
            .chain(eligible.iter().filter(|t| t.pinned));
        for t in unpinned_first {
            if excess == 0 {
                break;
            }
            if chosen.insert(t.id) {
                excess -= 1;
            }
        }
    }

    eligible.iter().filter(|t| chosen.contains(&t.id)).map(|t| t.id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fx {
        now: Instant,
    }

    impl Fx {
        fn new() -> Fx {
            Fx { now: Instant::now() + Duration::from_secs(10_000) }
        }

        /// Tab last active `age` seconds ago.
        fn tab(&self, id: u64, age: u64) -> TabSnapshot {
            TabSnapshot {
                id,
                loaded: true,
                active: false,
                pinned: false,
                audible: false,
                last_active: self.now - Duration::from_secs(age),
            }
        }
    }

    fn policy(max: usize, idle_secs: u64) -> Policy {
        Policy { max_live_tabs: max, unload_after: Duration::from_secs(idle_secs) }
    }

    #[test]
    fn active_and_audible_never_unloaded() {
        let fx = Fx::new();
        let mut active = fx.tab(1, 9000);
        active.active = true;
        let mut audible = fx.tab(2, 9000);
        audible.audible = true;
        let tabs = [active, audible];
        for p in [Pressure::Normal, Pressure::Moderate, Pressure::Critical] {
            assert!(tabs_to_unload(&tabs, &policy(0, 1), p, fx.now).is_empty(), "{p:?}");
        }
    }

    #[test]
    fn unloaded_tabs_are_ignored() {
        let fx = Fx::new();
        let mut gone = fx.tab(1, 9000);
        gone.loaded = false;
        let live = fx.tab(2, 1);
        // Only one loaded tab, cap 1: nothing to do; the unloaded tab doesn't count toward the cap.
        assert!(tabs_to_unload(&[gone, live], &policy(1, 600), Pressure::Normal, fx.now).is_empty());
        assert!(tabs_to_unload(&[gone], &policy(1, 600), Pressure::Critical, fx.now).is_empty());
    }

    #[test]
    fn idle_tabs_unload_in_lru_order() {
        let fx = Fx::new();
        let tabs = [fx.tab(1, 700), fx.tab(2, 900), fx.tab(3, 10), fx.tab(4, 800)];
        assert_eq!(tabs_to_unload(&tabs, &policy(10, 600), Pressure::Normal, fx.now), vec![2, 4, 1]);
    }

    #[test]
    fn idle_threshold_is_strict() {
        let fx = Fx::new();
        let tabs = [fx.tab(1, 600)];
        assert!(tabs_to_unload(&tabs, &policy(10, 600), Pressure::Normal, fx.now).is_empty());
    }

    #[test]
    fn pinned_exempt_from_idle_only_under_normal() {
        let fx = Fx::new();
        let mut pinned = fx.tab(1, 5000);
        pinned.pinned = true;
        let tabs = [pinned, fx.tab(2, 1)];
        let p = policy(10, 600);
        assert!(tabs_to_unload(&tabs, &p, Pressure::Normal, fx.now).is_empty());
        assert_eq!(tabs_to_unload(&tabs, &p, Pressure::Moderate, fx.now), vec![1]);
    }

    #[test]
    fn over_cap_unloads_lru_unpinned_first() {
        let fx = Fx::new();
        let mut pinned_old = fx.tab(1, 500);
        pinned_old.pinned = true;
        let tabs = [pinned_old, fx.tab(2, 300), fx.tab(3, 200), fx.tab(4, 100)];
        // 4 loaded, cap 2 → unload two; pinned is the oldest but goes last.
        assert_eq!(tabs_to_unload(&tabs, &policy(2, 600), Pressure::Normal, fx.now), vec![2, 3]);
    }

    #[test]
    fn pinned_unloaded_when_nothing_else_left() {
        let fx = Fx::new();
        let mut a = fx.tab(1, 50);
        a.pinned = true;
        let mut b = fx.tab(2, 40);
        b.pinned = true;
        let mut active = fx.tab(3, 0);
        active.active = true;
        let tabs = [a, b, active];
        assert_eq!(tabs_to_unload(&tabs, &policy(1, 600), Pressure::Normal, fx.now), vec![1, 2]);
    }

    #[test]
    fn active_tab_counts_toward_cap() {
        let fx = Fx::new();
        let mut active = fx.tab(1, 0);
        active.active = true;
        let tabs = [active, fx.tab(2, 20), fx.tab(3, 10)];
        assert_eq!(tabs_to_unload(&tabs, &policy(2, 600), Pressure::Normal, fx.now), vec![2]);
    }

    #[test]
    fn moderate_halves_cap_with_minimum_one() {
        let fx = Fx::new();
        let tabs: Vec<_> = (1..=6).map(|i| fx.tab(i, 70 - i * 10)).collect();
        // ages: 1→60 ... 6→10. cap 4 → 2 under Moderate → unload the 4 oldest.
        assert_eq!(tabs_to_unload(&tabs, &policy(4, 600), Pressure::Moderate, fx.now), vec![1, 2, 3, 4]);
        assert_eq!(tabs_to_unload(&tabs, &policy(4, 600), Pressure::Normal, fx.now), vec![1, 2]);
        // cap 1 halves to 0 but the minimum is 1.
        assert_eq!(tabs_to_unload(&tabs[..3], &policy(1, 600), Pressure::Moderate, fx.now), vec![1, 2]);
    }

    #[test]
    fn critical_unloads_all_eligible_including_pinned() {
        let fx = Fx::new();
        let mut pinned = fx.tab(1, 1);
        pinned.pinned = true;
        let mut active = fx.tab(2, 0);
        active.active = true;
        let tabs = [pinned, active, fx.tab(3, 5), fx.tab(4, 9)];
        assert_eq!(tabs_to_unload(&tabs, &policy(100, 600), Pressure::Critical, fx.now), vec![4, 3, 1]);
    }

    #[test]
    fn no_duplicates() {
        let fx = Fx::new();
        let tabs = [fx.tab(1, 900), fx.tab(1, 900), fx.tab(2, 800)];
        assert_eq!(tabs_to_unload(&tabs, &policy(0, 600), Pressure::Normal, fx.now), vec![1, 2]);
        assert_eq!(tabs_to_unload(&tabs, &policy(0, 600), Pressure::Critical, fx.now), vec![1, 2]);
    }
}
