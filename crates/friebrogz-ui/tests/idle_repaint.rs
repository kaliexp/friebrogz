//! Repaint scheduling: the chrome must not keep the app redrawing while idle, ambient effects
//! are throttled to 20 fps and freeze without input, and loading pulses at <= 30 fps.

mod common;

use std::time::Duration;

use common::{Data, Harness, pointer};

/// Runs enough frames for every animation to settle and returns the repaint delay the last
/// frame asked for (`Duration::MAX` = no repaint requested).
fn settled_repaint_delay(effects: bool, loading: bool) -> Duration {
    let mut data = Data::new();
    data.settings.ui.effects = effects;
    data.page.loading = loading;
    let mut h = Harness::new(data);
    for _ in 0..15 {
        h.step(0.25, Vec::new());
    }
    h.step(0.25, Vec::new()).1
}

#[test]
fn idle_with_effects_off_requests_no_repaint() {
    assert_eq!(settled_repaint_delay(false, false), Duration::MAX);
}

#[test]
fn ambient_effects_are_throttled_to_20_fps() {
    let delay = settled_repaint_delay(true, false);
    assert!(delay <= Duration::from_millis(50), "effects asked for {delay:?}");
}

#[test]
fn loading_pulse_runs_at_30_fps_even_with_effects_off() {
    let delay = settled_repaint_delay(false, true);
    assert!(delay <= Duration::from_millis(33), "loading asked for {delay:?}");
}

#[test]
fn ambient_effects_freeze_when_idle() {
    let mut data = Data::new();
    data.settings.ui.effects = true;
    let mut h = Harness::new(data);
    for _ in 0..40 {
        h.step(0.25, Vec::new());
    }
    assert_eq!(h.step(0.25, Vec::new()).1, Duration::MAX, "idle effects must stop requesting repaints");
}

#[test]
fn ambient_effects_resume_on_input() {
    let mut data = Data::new();
    data.settings.ui.effects = true;
    let mut h = Harness::new(data);
    for _ in 0..40 {
        h.step(0.25, Vec::new());
    }
    let delay = h.step(0.25, vec![pointer(400.0, 300.0)]).1;
    assert!(delay <= Duration::from_millis(50), "input should restart effects, got {delay:?}");
}
