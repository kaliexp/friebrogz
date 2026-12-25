//! Servo `Preferences` and `Opts` tuned for low memory use.

use friebrogz_core::paths::Paths;
use friebrogz_core::settings::{Language, ProcessMode, Settings};
use servo::{Opts, Preferences};

const HISTORY_MAX_LENGTH: i64 = 5;
const DISK_CACHE_BYTES: u64 = 64 * 1024 * 1024;
/// The memory cache uses a unit weigher: this is the number of cached responses, not bytes.
/// 128 entries stay well under 16 MB for typical subresources (the large ones go to disk).
const MEMORY_CACHE_ENTRIES: u64 = 128;
const MAX_THREADS: usize = 4;

fn thread_count() -> u64 {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    cores.clamp(1, MAX_THREADS) as u64
}

/// The UI language resolved from the setting; `Auto` follows the system locale.
fn resolved_russian(language: Language) -> bool {
    match language {
        Language::Ru => true,
        Language::En => false,
        Language::Auto => sys_locale_is_russian(),
    }
}

fn sys_locale_is_russian() -> bool {
    ["LC_ALL", "LC_MESSAGES", "LANGUAGE", "LANG"]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .find(|v| !v.is_empty())
        .is_some_and(|v| v.to_ascii_lowercase().starts_with("ru"))
}

/// Servo prefs tuned for memory: session_history_max_length 5, disk HTTP cache in
/// `paths.http_cache_dir()` (in-memory cache weight lowered), layout_threads/thread pools sized to
/// min(cores, 4), JIT per `settings.javascript_jit`, embedder_name "Friebrogz", user agent with
/// "Friebrogz/<version>" appended, language from settings.
pub fn servo_preferences(settings: &Settings, paths: &Paths) -> Preferences {
    let mut prefs = Preferences::default();
    let threads = thread_count();

    prefs.session_history_max_length = HISTORY_MAX_LENGTH;
    prefs.network_http_disk_cache = paths.http_cache_dir().join("cache").to_string_lossy().into_owned();
    prefs.network_http_disk_cache_size = DISK_CACHE_BYTES;
    prefs.network_http_cache_size = MEMORY_CACHE_ENTRIES;

    prefs.layout_threads = threads;
    prefs.thread_pool_workers_max = threads;
    prefs.thread_pool_fallback_workers = threads;
    prefs.thread_pool_async_runtime_workers_max = threads;
    prefs.thread_pool_canvas_workers = threads.min(2);
    prefs.thread_pool_webrender_workers_max = threads;

    prefs.js_baseline_jit_enabled = settings.javascript_jit;
    prefs.js_ion_enabled = settings.javascript_jit;
    prefs.js_disable_jit = !settings.javascript_jit;

    prefs.embedder_name = "Friebrogz".into();
    prefs.user_agent = format!("{} Friebrogz/{}", prefs.user_agent, env!("CARGO_PKG_VERSION"));
    prefs.intl_locale_override = if resolved_russian(settings.language) { "ru-RU".into() } else { String::new() };
    prefs
}

/// multiprocess per `settings.process_mode`; sandbox only when opted in (see `SANDBOX_ENV`);
/// config_dir = `paths.servo_dir()`; hard_fail false.
pub fn servo_opts(settings: &Settings, paths: &Paths) -> Opts {
    let multiprocess = settings.process_mode == ProcessMode::Multi;
    let opted_in = std::env::var(SANDBOX_ENV).is_ok_and(|v| v == "1");
    Opts {
        multiprocess,
        sandbox: sandbox_enabled(multiprocess, opted_in),
        config_dir: Some(paths.servo_dir()),
        hard_fail: false,
        ..Opts::default()
    }
}

/// Set to `1` to run content processes in Servo's sandbox. Off by default on every platform:
/// - Linux: gaol 0.2.1's seccomp allowlist (platform/linux/seccomp.rs, ALLOWED_SYSCALLS, 21
///   syscalls) has no `prlimit64`, which glibc >= 2.33 uses for `getrlimit`, so every sandboxed
///   content process is killed right after entering the sandbox and no page loads.
/// - macOS: the same code path is never exercised by Servo's CI (no `--sandbox` in its
///   workflows) and is unverified here.
///
/// Content processes stay separate processes either way, just without seccomp/chroot/Seatbelt.
/// Only the browser process reads this; content processes receive `Opts` over IPC.
pub const SANDBOX_ENV: &str = "FRIEBROGZ_SANDBOX";

/// Targets where Servo has a sandbox at all; elsewhere `create_sandbox` panics.
const SANDBOX_AVAILABLE: bool = cfg!(any(all(target_os = "linux", target_arch = "x86_64"), target_os = "macos"));

fn sandbox_enabled(multiprocess: bool, opted_in: bool) -> bool {
    multiprocess && opted_in && SANDBOX_AVAILABLE
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> (std::path::PathBuf, Paths) {
        let root = std::env::temp_dir().join(format!("friebrogz-platform-test-{}", std::process::id()));
        let paths = Paths::under(&root).unwrap();
        (root, paths)
    }

    #[test]
    fn preferences_follow_settings() {
        let (root, paths) = paths();
        let mut settings = Settings { language: Language::Ru, ..Settings::default() };
        let prefs = servo_preferences(&settings, &paths);
        assert_eq!(prefs.session_history_max_length, 5);
        assert!((1..=4).contains(&prefs.layout_threads));
        assert!(prefs.thread_pool_workers_max <= 4 && prefs.thread_pool_workers_max >= 1);
        assert!(prefs.user_agent.ends_with(&format!(" Friebrogz/{}", env!("CARGO_PKG_VERSION"))));
        assert_eq!(prefs.embedder_name, "Friebrogz");
        assert_eq!(prefs.intl_locale_override, "ru-RU");
        assert!(prefs.network_http_disk_cache.starts_with(paths.http_cache_dir().to_str().unwrap()));
        assert!(prefs.js_ion_enabled && !prefs.js_disable_jit);

        settings.javascript_jit = false;
        settings.language = Language::En;
        let prefs = servo_preferences(&settings, &paths);
        assert!(!prefs.js_ion_enabled && !prefs.js_baseline_jit_enabled && prefs.js_disable_jit);
        assert_eq!(prefs.intl_locale_override, "");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn opts_follow_process_mode() {
        let (root, paths) = paths();
        let mut settings = Settings { process_mode: ProcessMode::Single, ..Settings::default() };
        let opts = servo_opts(&settings, &paths);
        assert!(!opts.multiprocess && !opts.sandbox && !opts.hard_fail);
        assert_eq!(opts.config_dir.as_deref(), Some(paths.servo_dir().as_path()));
        settings.process_mode = ProcessMode::Multi;
        let opts = servo_opts(&settings, &paths);
        assert!(opts.multiprocess);
        assert!(!opts.sandbox, "sandbox must stay off unless {SANDBOX_ENV}=1");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn sandbox_needs_multiprocess_and_opt_in() {
        assert!(!sandbox_enabled(false, true));
        assert!(!sandbox_enabled(true, false));
        assert_eq!(sandbox_enabled(true, true), SANDBOX_AVAILABLE);
    }
}
