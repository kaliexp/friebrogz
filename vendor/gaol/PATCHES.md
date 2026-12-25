# Changes to gaol 0.2.1

This is `gaol` 0.2.1 from crates.io (MIT OR Apache-2.0, see `LICENSE-MIT` and `LICENSE-APACHE`),
used through `[patch.crates-io]` in the workspace `Cargo.toml`. Servo 0.9.0 uses it for the
content-process sandbox. Only the Linux files changed. `.cargo_vcs_info.json` was dropped.

Upstream's Linux sandbox does not work on current systems: glibc >= 2.33 reads resource limits
with `prlimit64`, which its seccomp allowlist lacks, so a sandboxed content process is killed right
after it enters the sandbox. Servo's CI never runs with `--sandbox`.

## `platform/linux/seccomp.rs`

The syscall list was found by tracing a Servo content process with `strace -f` after the point
where it enters the sandbox, then loading real sites (see the comments next to each entry for the
reason). Kill-on-violation is still the default action.

- `ALLOWED_SYSCALLS`, `ALLOWED_SYSCALLS_FOR_FILE_READ` are slices instead of fixed-size arrays.
- Always allowed, added: `sched_yield`, `rt_sigaction`, `rt_sigprocmask`, `rseq`, `gettid`,
  `getpid`, `sendmsg`, `epoll_create1`, `epoll_ctl`, `epoll_wait`, `eventfd2`, `dup`, `mremap`,
  `ftruncate` (sizes ipc-channel's memfd shared memory).
- Allowed with a file-read operation, added: `newfstatat`, `statx`, `pread64`, and `openat`
  (read-only flags, same check as `open`; `O_DIRECTORY`, `O_NOFOLLOW` and `O_LARGEFILE` are now
  accepted in that flag set).
- Allowed with argument checks, added:
  - `fcntl`: only `F_GETFD`, `F_SETFD`, `F_GETFL`, `F_SETFL`, `F_DUPFD_CLOEXEC`.
  - `prlimit64`: only `prlimit64(0, resource, NULL, old)`, which is how glibc reads limits: pid 0
    (this process; there is no PID namespace, so another pid would reach a real process of the
    same user) and no new limit. Both 32-bit words of each argument are checked, since BPF loads
    words and a pointer whose low word is zero would otherwise pass as NULL.
  - `prctl`: only `PR_SET_NAME`, `PR_GET_NAME` and `PR_SET_VMA` (glibc names anonymous mappings).
  - `socketpair`: only `AF_UNIX`.
  - `setsockopt`, `getsockopt`: only `SOL_SOCKET`.
  - `madvise`: `MADV_FREE` added to the POSIX values (jemalloc).
  - `memfd_create`: only `MFD_CLOEXEC` and `MFD_ALLOW_SEALING` (ipc-channel shared memory).
  - `getrusage`: only `RUSAGE_SELF` (Servo's memory reporting).
- Failed with an errno instead of killing the process, because the caller handles the error:
  - `clone3` with `ENOSYS`: glibc >= 2.34 then falls back to `clone`, whose flags the existing
    rule checks (a `clone3` argument struct cannot be inspected by BPF).
  - `socket`, `connect` with `EPERM`: GStreamer/PulseAudio initialization tries to reach a sound
    server. No new sockets are possible.
  - `ioctl(TCGETS)` with `ENOTTY`, `getpeername` with `ENOTSOCK`, `uname` with `EPERM`: glib's
    log writer probes stderr (isatty, journald socket) and the kernel name.
- Not allowed: `ptrace`, `execve`/`execveat`, `mount`, `process_vm_*`, `bpf`, `perf_event_open`,
  `keyctl`/`add_key`, `kill`/`tgkill`, other socket families, other `ioctl`s.

## `platform/linux/namespace.rs`

- No PID namespace. Inside one every content process is PID 1, and Servo registers a memory
  reporter named `system-content-<pid>`: the second registration panics the browser's memory
  profiler thread. The seccomp filter has no `kill`, `tgkill`, `ptrace` or `pidfd_open`, and `/proc`
  is not mounted in the jail, so the namespace protected little. User, IPC, mount, UTS and (without
  `NetworkOutbound`) network namespaces, the chroot jail and seccomp are unchanged.
- `Sandbox::start` returns an `io::Error` instead of panicking in the caller when the child could
  not set up its namespaces (for example user namespaces are disabled), and reaps its intermediate
  child (upstream left a zombie per content process).
- `activate_in_jail`: `activate` that also returns the jail directory.
- `probe(&Profile) -> Result<(), String>` (new): forks a throw-away child that enters the sandbox
  like a content process (user namespace, other namespaces, jail, rlimits, seccomp) and then
  does what a content process does first (reads limits, starts a thread, opens the profile's
  files, passes a message over a socket pair). The result names the failed stage and the OS error,
  or the signal that killed the child. It times out after 5 s and removes its jail directory.

## `platform/linux/misc.rs`

- `RLIMIT_FSIZE` is no longer set to 0. Seccomp already refuses to open anything for writing, and
  the limit made `write` to an inherited regular-file stderr (a launcher's log file, `2>log`)
  fail with EFBIG and kill the process with SIGXFSZ on its first log line. It would also break
  `ftruncate` on shared memory.

## Known limits (unchanged from upstream)

- Each sandboxed process leaves an empty `/tmp/gaol.XXXXXX` directory behind.
- `tests/forbidden-syscalls.rs` expects every syscall outside `ALLOWED_SYSCALLS` to kill the
  process; the syscalls that now fail with an errno or pass an argument check break that
  assumption. The workspace does not run gaol's tests.
