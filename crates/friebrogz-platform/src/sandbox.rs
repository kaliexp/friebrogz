//! Runtime check that Servo's content-process sandbox can run on this machine.
//!
//! Servo's Linux sandbox (the vendored `gaol`, see `vendor/gaol/PATCHES.md`) builds its jail from
//! unprivileged user namespaces. Distributions and container runtimes can turn those off
//! (Ubuntu 23.10+ `kernel.apparmor_restrict_unprivileged_userns`, Debian
//! `kernel.unprivileged_userns_clone=0`, many containers, locked-down CI runners), and a kernel or
//! libc newer than the seccomp allowlist would kill every content process. In both cases the
//! browser must start unsandboxed instead of showing pages that never load.

/// Whether a sandboxed content process can start here. Runs the real check once per process, in a
/// short-lived forked child, and returns the cached answer afterwards; the error says why not.
///
/// Call it only from the browser process and only when the sandbox would otherwise be on.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub fn probe() -> Result<(), String> {
    use std::sync::LazyLock;

    static RESULT: LazyLock<Result<(), String>> = LazyLock::new(run);
    RESULT.clone()
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn run() -> Result<(), String> {
    use std::path::PathBuf;
    use std::time::Instant;

    use gaol::profile::{Operation, PathPattern, Profile};

    // Servo's `content_process_sandbox_profile` for the default resource reader, which is the one
    // Friebrogz uses: `/dev/urandom` and no resource files.
    let profile = Profile::new(vec![Operation::FileReadAll(PathPattern::Literal(PathBuf::from("/dev/urandom")))])
        .map_err(|()| "gaol rejected the content process profile".to_string())?;

    let started = Instant::now();
    let result = gaol::platform::linux::namespace::probe(&profile);
    log::info!(
        "sandbox probe took {:.1} ms: {}",
        started.elapsed().as_secs_f64() * 1000.0,
        result.as_ref().map_or_else(String::as_str, |()| "ok"),
    );
    result
}

/// There is nothing to probe: Servo only has the gaol sandbox on Linux x86_64 and macOS, and macOS
/// is never on by default.
#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
pub fn probe() -> Result<(), String> {
    Err("the sandbox probe only exists on Linux x86_64".to_string())
}
