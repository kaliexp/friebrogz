//! `--smoke-test`: start on a throwaway profile, load a page that runs JS, and exit 0 as soon as
//! the active tab's title becomes [`OK_TITLE`]. A watchdog thread exits 1 after the timeout.
//! Exactly one `smoke: ok` or `smoke: timeout` line is printed to stderr before exiting.

use std::io;
use std::path::PathBuf;
use std::process;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

/// The title the smoke page sets once its script has run.
pub const OK_TITLE: &str = "friebrogz-smoke-ok";

/// A data: page (no network) whose script sums 0..1000 and only then sets the ok title.
pub const DEFAULT_URL: &str = "data:text/html,%3Ctitle%3Eloading%3C/title%3E%3Cscript%3E\
    let%20s=0;for(let%20i=0;i%3C1000;i++)s+=i;\
    document.title=s===499500?'friebrogz-smoke-ok':'friebrogz-smoke-bad'%3C/script%3E";

struct State {
    /// Set by whoever finishes first (title hook or watchdog); the other one then does nothing.
    finished: AtomicBool,
    profile: PathBuf,
}

static STATE: OnceLock<State> = OnceLock::new();

/// Creates the temporary profile directory, arms the watchdog and returns the profile path.
pub fn init(timeout: Duration) -> io::Result<PathBuf> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let profile = std::env::temp_dir().join(format!("friebrogz-smoke-{}-{nanos}", process::id()));
    std::fs::create_dir_all(&profile)?;
    let state = State { finished: AtomicBool::new(false), profile: profile.clone() };
    if STATE.set(state).is_err() {
        return Err(io::Error::other("smoke test initialised twice"));
    }
    let started = Instant::now();
    thread::Builder::new().name("friebrogz-smoke-watchdog".to_owned()).spawn(move || {
        while started.elapsed() < timeout {
            thread::sleep(Duration::from_millis(100));
        }
        finish(false, &format!("smoke: timeout after {}s without title {OK_TITLE:?}", timeout.as_secs()));
    })?;
    Ok(profile)
}

/// Called for every title change of a tab. Does nothing outside smoke mode.
pub fn on_title(is_active_tab: bool, title: Option<&str>) {
    if STATE.get().is_some() && is_active_tab && title == Some(OK_TITLE) {
        finish(true, "smoke: ok");
    }
}

/// Prints the result line, removes the profile and exits; only the first caller gets to do so.
fn finish(ok: bool, line: &str) {
    let Some(state) = STATE.get() else { return };
    if state.finished.swap(true, Ordering::SeqCst) {
        // Another path is already exiting; do not return into a half-torn-down browser.
        loop {
            thread::park();
        }
    }
    eprintln!("{line}");
    kill_children();
    let _ = std::fs::remove_dir_all(&state.profile);
    process::exit(if ok { 0 } else { 1 });
}

/// Content processes must not outlive the smoke run. `process::exit` skips Servo's shutdown.
#[cfg(unix)]
fn kill_children() {
    let _ = process::Command::new("pkill")
        .args(["-TERM", "-P", &process::id().to_string()])
        .stdout(process::Stdio::null())
        .stderr(process::Stdio::null())
        .status();
}

#[cfg(not(unix))]
fn kill_children() {}
