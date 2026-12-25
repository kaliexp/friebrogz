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

/// Servo's `content_process_sandbox_profile` for the default resource reader, which is the one
/// Friebrogz uses: `/dev/urandom` and no resource files.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn content_profile() -> Result<gaol::profile::Profile, String> {
    use std::path::PathBuf;

    use gaol::profile::{Operation, PathPattern, Profile};

    Profile::new(vec![Operation::FileReadAll(PathPattern::Literal(PathBuf::from("/dev/urandom")))])
        .map_err(|()| "gaol rejected the content process profile".to_string())
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn run() -> Result<(), String> {
    use std::time::Instant;

    let profile = content_profile()?;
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

/// The content-process seccomp filter itself, run in forked children. A compromised content
/// process must not reach other processes: there is no PID namespace, and the browser runs with
/// the same kernel uid.
#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
mod tests {
    use gaol::platform::linux::seccomp::Filter;

    #[derive(Debug, PartialEq)]
    enum Outcome {
        /// The syscall ran and returned 0.
        Allowed,
        /// The syscall ran and failed.
        Failed,
        /// Seccomp killed the process.
        Killed,
    }

    /// Runs `call` in a forked child under the content-process filter.
    fn filtered(call: impl FnOnce() -> libc::c_long) -> Outcome {
        let filter = Filter::new(&super::content_profile().unwrap());
        // SAFETY: between fork and `_exit` the child only makes syscalls: no allocation, no locks.
        unsafe {
            let pid = libc::fork();
            assert!(pid >= 0, "fork failed");
            if pid == 0 {
                if filter.activate().is_err() {
                    libc::_exit(100);
                }
                libc::_exit(if call() == 0 { 0 } else { 101 });
            }
            let mut status = 0;
            assert_eq!(libc::waitpid(pid, &mut status, 0), pid);
            if libc::WIFSIGNALED(status) && libc::WTERMSIG(status) == libc::SIGSYS {
                return Outcome::Killed;
            }
            match libc::WEXITSTATUS(status) {
                0 => Outcome::Allowed,
                101 => Outcome::Failed,
                code => panic!("child exited with {code} (100: the filter did not activate)"),
            }
        }
    }

    fn prlimit(pid: libc::pid_t, new: *const libc::rlimit, old: *mut libc::rlimit) -> libc::c_long {
        // SAFETY: `new` and `old` are null or point to a valid `rlimit`.
        unsafe { libc::syscall(libc::SYS_prlimit64, pid, libc::RLIMIT_NOFILE, new, old) }
    }

    #[test]
    fn reading_own_limits_is_allowed() {
        let mut old = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        assert_eq!(filtered(|| prlimit(0, std::ptr::null(), &mut old)), Outcome::Allowed);
    }

    #[test]
    fn other_processes_limits_are_out_of_reach() {
        // SAFETY: getpid has no preconditions.
        let parent = unsafe { libc::getpid() };
        let mut old = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        assert_eq!(filtered(|| prlimit(parent, std::ptr::null(), &mut old)), Outcome::Killed);
    }

    /// BPF reads 32-bit words: a `new_limit` pointer whose low word is zero must not pass the
    /// "no new limit" check. The only syscalls in the child are `mmap` and the `prlimit64` under
    /// test, so `Killed` can only come from that `prlimit64` (glibc's `getrlimit` is itself a
    /// `prlimit64`, which is why the current limit is read in the parent).
    #[test]
    fn setting_limits_through_a_pointer_with_a_zero_low_word_is_refused() {
        let mut current = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        // SAFETY: `current` is a valid `rlimit`.
        assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut current) }, 0);
        let outcome = filtered(move || {
            let at = 0x7f00_0000_0000_usize as *mut libc::c_void;
            // SAFETY: an anonymous private mapping at a fixed, unused address in the child.
            let page = unsafe {
                libc::mmap(
                    at,
                    4096,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_FIXED_NOREPLACE,
                    -1,
                    0,
                )
            };
            if page != at {
                return -1;
            }
            let limit = page.cast::<libc::rlimit>();
            // SAFETY: `limit` points into the page mapped above; the write makes no syscall.
            unsafe { limit.write(current) };
            prlimit(0, limit, std::ptr::null_mut())
        });
        assert_eq!(outcome, Outcome::Killed);
    }
}
