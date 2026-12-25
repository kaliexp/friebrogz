//! Servo `Preferences` and `Opts` tuned for low memory use.

use friebrogz_core::paths::Paths;
use friebrogz_core::settings::{Language, ProcessMode, Settings};
use servo::{Opts, Preferences};

use crate::sandbox;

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

/// multiprocess per `settings.process_mode`; sandbox per `SANDBOX_ENV` and the platform default
/// (see `sandbox_enabled`); config_dir = `paths.servo_dir()`; hard_fail false.
///
/// Call it in the browser process only: on Linux x86_64 it may run the sandbox probe (once).
pub fn servo_opts(settings: &Settings, paths: &Paths) -> Opts {
    let multiprocess = settings.process_mode == ProcessMode::Multi;
    let setting = std::env::var(SANDBOX_ENV).ok();
    Opts {
        multiprocess,
        sandbox: sandbox_enabled(multiprocess, setting.as_deref(), SANDBOX_PLATFORM, sandbox::probe),
        config_dir: Some(paths.servo_dir()),
        hard_fail: false,
        ..Opts::default()
    }
}

/// Switch for the content-process sandbox: `1` forces it on, `0` forces it off, anything else
/// (or unset) is the platform default:
/// - Linux x86_64: on when the sandbox probe shows it works on this machine, otherwise off with a
///   warning. The patched gaol in `vendor/gaol` has the seccomp allowlist glibc >= 2.33 needs.
/// - macOS x86_64: off. Servo's Seatbelt profile is unverified (CI has no Intel Mac runner); `1`
///   still forces it on.
/// - macOS arm64, Windows and other architectures: Servo 0.9.0 has no sandbox. `create_sandbox`
///   panics on aarch64 (servo.rs:1522-1534), which CI saw in the content process on macos-15
///   arm64 with `FRIEBROGZ_SANDBOX=1`, so the switch is ignored there.
///
/// The sandbox only applies in multiprocess mode. Only the browser process reads this; content
/// processes receive `Opts` over IPC.
pub const SANDBOX_ENV: &str = "FRIEBROGZ_SANDBOX";

/// What Servo offers for the sandbox on the target this was built for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SandboxPlatform {
    /// gaol with namespaces, chroot and seccomp. On by default if the probe passes.
    LinuxX86_64,
    /// gaol with Seatbelt, Intel Macs only. Unverified, so off unless forced.
    MacOs,
    /// No sandbox in Servo.
    Unsupported,
}

const SANDBOX_PLATFORM: SandboxPlatform = if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    SandboxPlatform::LinuxX86_64
} else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
    SandboxPlatform::MacOs
} else {
    SandboxPlatform::Unsupported
};

/// Whether content processes run in Servo's sandbox. `setting` is the value of `SANDBOX_ENV`;
/// `probe` says whether the sandbox works on this machine and runs only when the answer depends
/// on it (platform default on Linux x86_64, multiprocess mode).
fn sandbox_enabled(
    multiprocess: bool,
    setting: Option<&str>,
    platform: SandboxPlatform,
    probe: impl FnOnce() -> Result<(), String>,
) -> bool {
    if !multiprocess {
        return false;
    }
    if platform == SandboxPlatform::Unsupported {
        if setting == Some("1") {
            log::warn!("{SANDBOX_ENV}=1 ignored: Servo has no content-process sandbox on this platform");
        }
        return false;
    }
    match (setting, platform) {
        (Some("0"), _) => false,
        (Some("1"), _) => true,
        (_, SandboxPlatform::LinuxX86_64) => match probe() {
            Ok(()) => true,
            Err(reason) => {
                log::warn!("content-process sandbox disabled, pages run without it: {reason}");
                false
            },
        },
        _ => false,
    }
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
        assert!(opts.multiprocess && !opts.hard_fail);
        let _ = std::fs::remove_dir_all(root);
    }

    const PLATFORMS: [SandboxPlatform; 3] =
        [SandboxPlatform::LinuxX86_64, SandboxPlatform::MacOs, SandboxPlatform::Unsupported];

    /// Runs `sandbox_enabled` with a probe that returns `result`; also returns how often it ran.
    fn decide(multiprocess: bool, setting: Option<&str>, platform: SandboxPlatform, result: Result<(), &str>) -> (bool, u32) {
        let calls = std::cell::Cell::new(0);
        let enabled = sandbox_enabled(multiprocess, setting, platform, || {
            calls.set(calls.get() + 1);
            result.map_err(str::to_string)
        });
        (enabled, calls.get())
    }

    #[test]
    fn single_process_is_never_sandboxed_or_probed() {
        for platform in PLATFORMS {
            for setting in [None, Some("1"), Some("0")] {
                assert_eq!(decide(false, setting, platform, Ok(())), (false, 0), "{platform:?} {setting:?}");
            }
        }
    }

    #[test]
    fn linux_default_follows_the_probe() {
        let linux = SandboxPlatform::LinuxX86_64;
        assert_eq!(decide(true, None, linux, Ok(())), (true, 1));
        assert_eq!(decide(true, None, linux, Err("user namespaces are disabled")), (false, 1));
        // Values other than 0 and 1 mean "default".
        for setting in ["", "yes", "true", "2"] {
            assert_eq!(decide(true, Some(setting), linux, Ok(())), (true, 1), "{setting:?}");
            assert_eq!(decide(true, Some(setting), linux, Err("no")), (false, 1), "{setting:?}");
        }
    }

    #[test]
    fn explicit_setting_overrides_the_probe_without_running_it() {
        for platform in [SandboxPlatform::LinuxX86_64, SandboxPlatform::MacOs] {
            assert_eq!(decide(true, Some("0"), platform, Ok(())), (false, 0), "{platform:?}");
            assert_eq!(decide(true, Some("1"), platform, Err("no")), (true, 0), "{platform:?}");
        }
    }

    #[test]
    fn macos_is_off_by_default() {
        assert_eq!(decide(true, None, SandboxPlatform::MacOs, Ok(())), (false, 0));
    }

    #[test]
    fn unsupported_platform_ignores_the_setting() {
        for setting in [None, Some("1"), Some("0")] {
            assert_eq!(decide(true, setting, SandboxPlatform::Unsupported, Ok(())), (false, 0), "{setting:?}");
        }
    }
}
