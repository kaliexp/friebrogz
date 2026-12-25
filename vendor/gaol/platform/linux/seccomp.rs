// Copyright 2015 The Rust Project Developers. See the COPYRIGHT
// file at the top-level directory of this distribution and at
// http://rust-lang.org/COPYRIGHT.
//
// Licensed under the Apache License, Version 2.0 <LICENSE-APACHE or
// http://www.apache.org/licenses/LICENSE-2.0> or the MIT license
// <LICENSE-MIT or http://opensource.org/licenses/MIT>, at your
// option. This file may not be copied, modified, or distributed
// except according to those terms.

//! `seccomp-bpf` support on recent Linux kernels.
//!
//! This works in tandem with `namespace` in order to implement sandbox profiles. It is generally
//! the weaker of the two approaches, because BPF is limited, but it's useful for reducing kernel
//! attack surface area and implementing coarse-grained policies.

#![allow(non_upper_case_globals, unused_imports)]

use profile::{Operation, Profile};

use libc::{self, CLONE_CHILD_CLEARTID, CLONE_FILES, CLONE_FS,
           CLONE_PARENT_SETTID, CLONE_SETTLS, CLONE_SIGHAND, CLONE_SYSVSEM,
           CLONE_THREAD, CLONE_VM};
use libc::{AF_INET, AF_INET6, AF_UNIX, AF_NETLINK};
use libc::{c_char, c_int, c_ulong, c_ushort, c_void};
use libc::{O_NONBLOCK, O_RDONLY, O_NOCTTY, O_CLOEXEC, O_DIRECTORY, O_NOFOLLOW, O_LARGEFILE,
           FIONREAD, FIOCLEX};
use libc::{MADV_NORMAL, MADV_RANDOM, MADV_SEQUENTIAL, MADV_WILLNEED, MADV_DONTNEED, MADV_FREE};
use libc::{F_DUPFD_CLOEXEC, F_GETFD, F_GETFL, F_SETFD, F_SETFL, SOL_SOCKET};
use std::ffi::CString;
use std::mem;

/// The architecture number for x86.
#[cfg(target_arch="x86")]
const ARCH_NR: u32 = AUDIT_ARCH_X86;
/// The architecture number for x86-64.
#[cfg(target_arch="x86_64")]
const ARCH_NR: u32 = AUDIT_ARCH_X86_64;
/// The architecture number for ARM.
#[cfg(target_arch="arm")]
const ARCH_NR: u32 = AUDIT_ARCH_ARM;
/// The architecture number for ARM 64-bit.
#[cfg(target_arch="aarch64")]
const ARCH_NR: u32 = AUDIT_ARCH_AARCH64;
#[cfg(target_arch="powerpc")]
const ARCH_NR: u32 = AUDIT_ARCH_PPC;
#[cfg(all(target_arch="powerpc64", target_endian="big"))]
const ARCH_NR: u32 = AUDIT_ARCH_PPC64;
#[cfg(all(target_arch="powerpc64", target_endian="little"))]
const ARCH_NR: u32 = AUDIT_ARCH_PPC64LE;

const SECCOMP_RET_KILL: u32 = 0;
const SECCOMP_RET_ALLOW: u32 = 0x7fff_0000;
/// Fails the syscall with the errno in the low 16 bits instead of killing the process.
const SECCOMP_RET_ERRNO: u32 = 0x0005_0000;

/// The `open`/`openat` flag bits a sandboxed process may use. `O_RDONLY` is zero, so any write
/// access mode, `O_CREAT`, `O_TRUNC`, `O_APPEND`, `O_TMPFILE` (which needs `__O_TMPFILE`) and
/// `O_PATH` all fall outside this set. `O_DIRECTORY` lets Rust's `read_dir` work and
/// `O_NOFOLLOW`/`O_LARGEFILE` only restrict or are ABI noise.
const OPEN_FLAGS_ALLOWED: c_int = O_RDONLY | O_CLOEXEC | O_NOCTTY | O_NONBLOCK | O_DIRECTORY |
                                  O_NOFOLLOW | O_LARGEFILE;

/// `PR_SET_VMA` (0x53564d41): glibc >= 2.35 names anonymous mappings with it.
const PR_SET_VMA: u32 = 0x5356_4d41;

const LD: u16 = 0x00;
const JMP: u16 = 0x05;
const RET: u16 = 0x06;

const W: u16 = 0;
const ABS: u16 = 0x20;

const JEQ: u16 = 0x10;
const JSET: u16 = 0x40;

const K: u16 = 0x00;

const SYSCALL_NR_OFFSET: u32 = 0;
const ARCH_NR_OFFSET: u32 = 4;
const ARG_0_OFFSET: u32 = 16;
const ARG_1_OFFSET: u32 = 24;
const ARG_2_OFFSET: u32 = 32;

const NETLINK_ROUTE: c_int = 0;

const EM_386: u32 = 3;
const EM_PPC: u32 = 20;
const EM_PPC64: u32 = 21;
const EM_ARM: u32 = 40;
const EM_X86_64: u32 = 62;
const EM_AARCH64: u32 = 183;

/// A flag set in the architecture number for all 64-bit architectures.
const __AUDIT_ARCH_64BIT: u32 = 0x8000_0000;
/// A flag set in the architecture number for all little-endian architectures.
const __AUDIT_ARCH_LE: u32 = 0x4000_0000;
/// The architecture number for x86.
const AUDIT_ARCH_X86: u32 = EM_386 | __AUDIT_ARCH_LE;
/// The architecture number for x86-64.
const AUDIT_ARCH_X86_64: u32 = EM_X86_64 | __AUDIT_ARCH_64BIT | __AUDIT_ARCH_LE;
/// The architecture number for ARM.
const AUDIT_ARCH_ARM: u32 = EM_ARM | __AUDIT_ARCH_LE;
/// The architecture number for ARM 64-bit.
const AUDIT_ARCH_AARCH64: u32 = EM_AARCH64 | __AUDIT_ARCH_64BIT | __AUDIT_ARCH_LE;
/// The architecture number for ppc.
const AUDIT_ARCH_PPC: u32 = EM_PPC;
/// The architecture number for ppc64.
const AUDIT_ARCH_PPC64: u32 = EM_PPC64 | __AUDIT_ARCH_64BIT;
/// The architecture number for ppc64le.
const AUDIT_ARCH_PPC64LE: u32 = EM_PPC64 | __AUDIT_ARCH_64BIT | __AUDIT_ARCH_LE;

const PR_SET_SECCOMP: c_int = 22;
const PR_SET_NO_NEW_PRIVS: c_int = 38;

const SECCOMP_MODE_FILTER: c_ulong = 2;

static FILTER_PROLOGUE: [sock_filter; 3] = [
    VALIDATE_ARCHITECTURE_0,
    VALIDATE_ARCHITECTURE_1,
    VALIDATE_ARCHITECTURE_2,
];

// A most untimely end...
static FILTER_EPILOGUE: [sock_filter; 1] = [
    KILL_PROCESS,
];

/// Syscalls that are always allowed.
///
/// The first block is gaol's original list. The rest was found by tracing a Servo content
/// process (`strace -f`) after the point where it enters the sandbox, loading real sites;
/// every entry has a reason and none can reach another process or the filesystem.
pub static ALLOWED_SYSCALLS: &[u32] = &[
    libc::SYS_brk as u32,
    libc::SYS_close as u32,
    libc::SYS_exit as u32,
    libc::SYS_exit_group as u32,
    libc::SYS_futex as u32,
    libc::SYS_getrandom as u32,
    libc::SYS_getuid as u32,
    libc::SYS_mmap as u32,
    libc::SYS_mprotect as u32,
    libc::SYS_munmap as u32,
    libc::SYS_poll as u32,
    libc::SYS_read as u32,
    libc::SYS_recvfrom as u32,
    libc::SYS_recvmsg as u32,
    libc::SYS_rt_sigreturn as u32,
    libc::SYS_sched_getaffinity as u32,
    libc::SYS_sendmmsg as u32,
    libc::SYS_sendto as u32,
    libc::SYS_set_robust_list as u32,
    libc::SYS_sigaltstack as u32,
    libc::SYS_write as u32,
    // Added for Friebrogz:
    // Spin/back-off loops in SpiderMonkey, rayon and crossbeam.
    libc::SYS_sched_yield as u32,
    // glibc and Rust install and mask signal handlers around thread start and in SpiderMonkey.
    libc::SYS_rt_sigaction as u32,
    libc::SYS_rt_sigprocmask as u32,
    // glibc >= 2.35 registers restartable sequences in every new thread.
    libc::SYS_rseq as u32,
    // Thread ids and pids for logging, parking and ipc-channel bookkeeping.
    libc::SYS_gettid as u32,
    libc::SYS_getpid as u32,
    // ipc-channel sends over its already-open AF_UNIX sockets with sendmsg (recvmsg was already
    // allowed); it cannot name a new peer on a connected socket.
    libc::SYS_sendmsg as u32,
    // ipc-channel's router and mio poll its sockets with epoll and wake with an eventfd.
    libc::SYS_epoll_create1 as u32,
    libc::SYS_epoll_ctl as u32,
    libc::SYS_epoll_wait as u32,
    libc::SYS_eventfd2 as u32,
    // ipc-channel duplicates descriptors it owns (`OsIpcSender::clone`). Same descriptor table,
    // nothing new is opened.
    libc::SYS_dup as u32,
    // jemalloc/realloc shrink or move large blocks of the process's own memory, like mmap.
    libc::SYS_mremap as u32,
];

static ALLOWED_SYSCALLS_FOR_FILE_READ: &[u32] = &[
    libc::SYS_access as u32,
    libc::SYS_fstat as u32,
    libc::SYS_lseek as u32,
    libc::SYS_readlink as u32,
    libc::SYS_stat as u32,
    // glibc >= 2.33 implements stat/fstat with `newfstatat`, and Rust's std uses `statx`.
    // Same information as the stat calls above.
    libc::SYS_newfstatat as u32,
    libc::SYS_statx as u32,
    // Positioned read of an already-open file.
    libc::SYS_pread64 as u32,
];

static ALLOWED_SYSCALLS_FOR_NETWORK_OUTBOUND: [u32; 3] = [
    libc::SYS_bind as u32,
    libc::SYS_connect as u32,
    libc::SYS_getsockname as u32,
];

const ALLOW_SYSCALL: sock_filter = sock_filter {
    code: RET + K,
    k: SECCOMP_RET_ALLOW,
    jt: 0,
    jf: 0,
};

const KILL_PROCESS: sock_filter = sock_filter {
    code: RET + K,
    k: SECCOMP_RET_KILL,
    jt: 0,
    jf: 0,
};

const EXAMINE_SYSCALL: sock_filter = sock_filter {
    code: LD + W + ABS,
    k: SYSCALL_NR_OFFSET,
    jt: 0,
    jf: 0,
};

const EXAMINE_ARG_0: sock_filter = sock_filter {
    code: LD + W + ABS,
    k: ARG_0_OFFSET,
    jt: 0,
    jf: 0,
};

const EXAMINE_ARG_1: sock_filter = sock_filter {
    code: LD + W + ABS,
    k: ARG_1_OFFSET,
    jt: 0,
    jf: 0,
};

const EXAMINE_ARG_2: sock_filter = sock_filter {
    code: LD + W + ABS,
    k: ARG_2_OFFSET,
    jt: 0,
    jf: 0,
};

const VALIDATE_ARCHITECTURE_0: sock_filter = sock_filter {
    code: LD + W + ABS,
    k: ARCH_NR_OFFSET,
    jt: 0,
    jf: 0,
};

const VALIDATE_ARCHITECTURE_1: sock_filter = sock_filter {
    code: JMP + JEQ + K,
    k: ARCH_NR,
    jt: 1,
    jf: 0,
};

const VALIDATE_ARCHITECTURE_2: sock_filter = KILL_PROCESS;

pub struct Filter {
    program: Vec<sock_filter>,
}

impl Filter {
    pub fn new(profile: &Profile) -> Filter {
        let mut filter = Filter {
            program: FILTER_PROLOGUE.iter().map(|x| *x).collect(),
        };
        filter.allow_syscalls(&ALLOWED_SYSCALLS);

        if profile.allowed_operations().iter().any(|operation| {
            match *operation {
                Operation::FileReadAll(_) | Operation::FileReadMetadata(_) => true,
                _ => false,
            }
        }) {
            filter.allow_syscalls(&ALLOWED_SYSCALLS_FOR_FILE_READ);

            // Only allow file reading.
            filter.if_syscall_is(libc::SYS_open as u32, |filter| {
                filter.if_arg1_hasnt_set(!OPEN_FLAGS_ALLOWED as u32,
                                         |filter| filter.allow_this_syscall())
            });

            // Only allow the `FIONREAD` or `FIOCLEX` `ioctl`s to be performed.
            filter.if_syscall_is(libc::SYS_ioctl as u32, |filter| {
                filter.if_arg1_is(FIONREAD as u32, |filter| filter.allow_this_syscall());
                filter.if_arg1_is(FIOCLEX as u32, |filter| filter.allow_this_syscall());
                // `isatty(2)` from glib's log writer (GStreamer init) and env_logger: answer
                // "not a terminal" instead of killing the process.
                filter.if_arg1_is(libc::TCGETS as u32, |filter| {
                    filter.deny_with_errno(libc::ENOTTY)
                })
            });

            // glibc implements `open` with `openat`, so the same read-only flag check applies
            // (the flags are argument 2 here).
            filter.if_syscall_is(libc::SYS_openat as u32, |filter| {
                filter.if_arg2_hasnt_set(!OPEN_FLAGS_ALLOWED as u32,
                                         |filter| filter.allow_this_syscall())
            });
        }

        if profile.allowed_operations().iter().any(|operation| {
            match *operation {
                Operation::NetworkOutbound(_) => true,
                _ => false,
            }
        }) {
            filter.allow_syscalls(&ALLOWED_SYSCALLS_FOR_NETWORK_OUTBOUND);

            // Only allow Unix, IPv4, IPv6, and netlink route sockets to be created.
            filter.if_syscall_is(libc::SYS_socket as u32, |filter| {
                filter.if_arg0_is(AF_UNIX as u32, |filter| filter.allow_this_syscall());
                filter.if_arg0_is(AF_INET as u32, |filter| filter.allow_this_syscall());
                filter.if_arg0_is(AF_INET6 as u32, |filter| filter.allow_this_syscall());
                filter.if_arg0_is(AF_NETLINK as u32, |filter| {
                    filter.if_arg2_is(NETLINK_ROUTE as u32, |filter| filter.allow_this_syscall())
                })
            })
        }

        // Only allow normal threads to be created.
        filter.if_syscall_is(libc::SYS_clone as u32, |filter| {
            filter.if_arg0_is((CLONE_VM |
                               CLONE_FS |
                               CLONE_FILES |
                               CLONE_SIGHAND |
                               CLONE_THREAD |
                               CLONE_SYSVSEM |
                               CLONE_SETTLS |
                               CLONE_PARENT_SETTID |
                               CLONE_CHILD_CLEARTID) as u32,
                              |filter| filter.allow_this_syscall())
        });

        // glibc >= 2.34 tries `clone3` first. Its flags sit in a struct that BPF cannot read, so
        // fail it with ENOSYS and glibc falls back to the `clone` rule above, which checks them.
        filter.if_syscall_is(libc::SYS_clone3 as u32, |filter| {
            filter.deny_with_errno(libc::ENOSYS)
        });

        // Only the fcntl commands ipc-channel and std need: flag and O_NONBLOCK toggling,
        // close-on-exec, and duplicating a descriptor.
        filter.if_syscall_is(libc::SYS_fcntl as u32, |filter| {
            for command in [F_GETFD, F_SETFD, F_GETFL, F_SETFL, F_DUPFD_CLOEXEC].iter() {
                filter.if_arg1_is(*command as u32, |filter| filter.allow_this_syscall())
            }
        });

        // glibc and SpiderMonkey read resource limits with `prlimit64(0, resource, NULL, &old)`.
        // Only that form: pid 0, this process (without a PID namespace any other pid is a real
        // process of the same user, the browser included), and no new limit. Both 32-bit halves of
        // each 64-bit argument are checked: a `new_limit` pointer whose low word is zero would
        // otherwise pass as NULL.
        filter.if_syscall_is(libc::SYS_prlimit64 as u32, |filter| {
            filter.if_arg_is_zero(ARG_0_OFFSET, |filter| {
                filter.if_arg_is_zero(ARG_2_OFFSET, |filter| filter.allow_this_syscall())
            })
        });

        // Thread names for debuggers and glibc's anonymous-mapping names. Nothing else in prctl.
        filter.if_syscall_is(libc::SYS_prctl as u32, |filter| {
            for option in [libc::PR_SET_NAME as u32, libc::PR_GET_NAME as u32, PR_SET_VMA].iter() {
                filter.if_arg0_is(*option, |filter| filter.allow_this_syscall())
            }
        });

        // ipc-channel makes a new AF_UNIX socket pair for every channel it creates. No other
        // address family.
        filter.if_syscall_is(libc::SYS_socketpair as u32, |filter| {
            filter.if_arg0_is(AF_UNIX as u32, |filter| filter.allow_this_syscall())
        });

        // ipc-channel sizes its socket buffers. Socket-level options only.
        filter.if_syscall_is(libc::SYS_setsockopt as u32, |filter| {
            filter.if_arg1_is(SOL_SOCKET as u32, |filter| filter.allow_this_syscall())
        });
        filter.if_syscall_is(libc::SYS_getsockopt as u32, |filter| {
            filter.if_arg1_is(SOL_SOCKET as u32, |filter| filter.allow_this_syscall())
        });

        // GStreamer and PulseAudio initialization (media_platform::init) tries to reach a sound
        // server. There is none inside the jail, so fail the attempt instead of killing the
        // process; no new socket can be created or connected.
        filter.if_syscall_is(libc::SYS_socket as u32, |filter| {
            filter.deny_with_errno(libc::EPERM)
        });
        filter.if_syscall_is(libc::SYS_connect as u32, |filter| {
            filter.deny_with_errno(libc::EPERM)
        });

        // glib's log writer (GStreamer init) asks whether stderr is a journald socket and for the
        // kernel name. "Not a socket" and "not permitted" are handled gracefully by both.
        filter.if_syscall_is(libc::SYS_getpeername as u32, |filter| {
            filter.deny_with_errno(libc::ENOTSOCK)
        });
        filter.if_syscall_is(libc::SYS_uname as u32, |filter| {
            filter.deny_with_errno(libc::EPERM)
        });

        // ipc-channel's shared memory (`IpcSharedMemory`, large messages, `IpcBytesSender`) is an
        // anonymous `memfd_create` file sized with `ftruncate` and mapped with `mmap`. Only
        // close-on-exec and sealing flags: no `MFD_EXEC` or huge pages.
        filter.if_syscall_is(libc::SYS_memfd_create as u32, |filter| {
            filter.if_arg1_hasnt_set(!(libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING) as u32,
                                     |filter| filter.allow_this_syscall())
        });
        // Sizes that memfd. Descriptors that were opened for writing before the sandbox started
        // (stderr) are the only other files it could reach.
        filter.if_syscall_is(libc::SYS_ftruncate as u32, |filter| filter.allow_this_syscall());

        // Servo's memory reporting reads this process's own resource usage.
        filter.if_syscall_is(libc::SYS_getrusage as u32, |filter| {
            filter.if_arg0_is(libc::RUSAGE_SELF as u32, |filter| filter.allow_this_syscall())
        });

        // Only allow the POSIX values for `madvise`.
        filter.if_syscall_is(libc::SYS_madvise as u32, |filter| {
            for mode in [
                MADV_NORMAL,
                MADV_RANDOM,
                MADV_SEQUENTIAL,
                MADV_WILLNEED,
                MADV_DONTNEED,
                // jemalloc returns freed pages lazily with MADV_FREE.
                MADV_FREE
            ].iter() {
                filter.if_arg2_is(*mode as u32, |filter| filter.allow_this_syscall())
            }
        });

        filter.program.extend_from_slice(&FILTER_EPILOGUE);
        filter
    }

    /// Dumps this filter to a temporary file.
    #[cfg(dump_bpf_sockets)]
    pub fn dump(&self) {
        let path = CString::from_slice(b"/tmp/gaol-bpf.XXXXXX");
        let mut path = path.as_bytes_with_nul().to_vec();
        let fd = unsafe {
            libc::mkstemp(path.as_mut_ptr() as *mut c_char)
        };
        let nbytes = self.program.len() * mem::size_of::<sock_filter>();
        unsafe {
            assert!(libc::write(fd, self.program.as_ptr() as *const c_void, nbytes as u64) ==
                    nbytes as i64);
            libc::close(fd);
        }
    }

    #[cfg(not(dump_bpf_sockets))]
    pub fn dump(&self) {}

    /// Activates this filter, applying all of its restrictions forevermore. This can only be done
    /// once.
    pub fn activate(&self) -> Result<(),c_int> {
        unsafe {
            let result = libc::prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0);
            if result != 0 {
                return Err(result)
            }

            let program = sock_fprog {
                len: self.program.len() as c_ushort,
                filter: self.program.as_ptr(),
            };
            let result = libc::prctl(PR_SET_SECCOMP,
                                     SECCOMP_MODE_FILTER,
                                     &program as *const sock_fprog as usize as c_ulong,
                                     !0,
                                     0);
            if result == 0 {
                Ok(())
            } else {
                Err(result)
            }
        }
    }

    fn allow_this_syscall(&mut self) {
        self.program.push(ALLOW_SYSCALL)
    }

    fn deny_with_errno(&mut self, errno: c_int) {
        self.program.push(sock_filter {
            code: RET + K,
            k: SECCOMP_RET_ERRNO | (errno as u32 & 0xffff),
            jt: 0,
            jf: 0,
        })
    }

    fn allow_syscalls(&mut self, syscalls: &[u32]) {
        for &syscall in syscalls.iter() {
            self.if_syscall_is(syscall, |filter| filter.allow_this_syscall())
        }
    }

    fn if_syscall_is<F>(&mut self, number: u32, then: F) where F: FnMut(&mut Filter) {
        self.program.push(EXAMINE_SYSCALL);
        self.if_k_is(number, then)
    }

    fn if_arg0_is<F>(&mut self, value: u32, then: F) where F: FnMut(&mut Filter) {
        self.program.push(EXAMINE_ARG_0);
        self.if_k_is(value, then)
    }

    fn if_arg1_is<F>(&mut self, value: u32, then: F) where F: FnMut(&mut Filter) {
        self.program.push(EXAMINE_ARG_1);
        self.if_k_is(value, then)
    }

    fn if_arg1_hasnt_set<F>(&mut self, value: u32, then: F) where F: FnMut(&mut Filter) {
        self.program.push(EXAMINE_ARG_1);
        self.if_k_hasnt_set(value, then)
    }

    fn if_arg2_hasnt_set<F>(&mut self, value: u32, then: F) where F: FnMut(&mut Filter) {
        self.program.push(EXAMINE_ARG_2);
        self.if_k_hasnt_set(value, then)
    }

    fn if_arg2_is<F>(&mut self, value: u32, then: F) where F: FnMut(&mut Filter) {
        self.program.push(EXAMINE_ARG_2);
        self.if_k_is(value, then)
    }

    /// Runs `then` when the whole 64-bit argument at `offset` (an `ARG_n_OFFSET`) is zero. BPF
    /// loads 32-bit words, so the low and the high word are checked separately (x86_64 is
    /// little-endian: the high word follows the low one).
    fn if_arg_is_zero<F>(&mut self, offset: u32, mut then: F) where F: FnMut(&mut Filter) {
        self.examine_word(offset);
        self.if_k_is(0, |filter| {
            filter.examine_word(offset + 4);
            filter.if_k_is(0, &mut then)
        })
    }

    fn examine_word(&mut self, offset: u32) {
        self.program.push(sock_filter { code: LD + W + ABS, k: offset, jt: 0, jf: 0 })
    }

    fn if_k_is<F>(&mut self, value: u32, mut then: F) where F: FnMut(&mut Filter) {
        let index = self.program.len();
        self.program.push(sock_filter {
            code: JMP + JEQ + K,
            k: value,
            jt: 0,
            jf: 0,
        });
        then(self);
        self.program[index].jf = (self.program.len() - index - 1) as u8;
    }

    fn if_k_hasnt_set<F>(&mut self, value: u32, mut then: F) where F: FnMut(&mut Filter) {
        let index = self.program.len();
        self.program.push(sock_filter {
            code: JMP + JSET + K,
            k: value,
            jt: 0,
            jf: 0,
        });
        then(self);
        self.program[index].jt = (self.program.len() - index - 1) as u8;
    }
}

#[repr(C)]
#[derive(Copy, Clone)]
struct sock_filter {
    code: u16,
    jt: u8,
    jf: u8,
    k: u32,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct sock_fprog {
    len: c_ushort,
    filter: *const sock_filter,
}
