// Copyright 2015 The Rust Project Developers. See the COPYRIGHT
// file at the top-level directory of this distribution and at
// http://rust-lang.org/COPYRIGHT.
//
// Licensed under the Apache License, Version 2.0 <LICENSE-APACHE or
// http://www.apache.org/licenses/LICENSE-2.0> or the MIT license
// <LICENSE-MIT or http://opensource.org/licenses/MIT>, at your
// option. This file may not be copied, modified, or distributed
// except according to those terms.

//! Sandboxing on Linux via namespaces.

use platform::linux::{misc, seccomp};
use platform::unix::process::Process;
use platform::unix;
use profile::{Operation, PathPattern, Profile};
use sandbox::Command;

use libc::{self, c_char, c_int, c_ulong, c_void, gid_t, pid_t, size_t, ssize_t, uid_t};
use std::env;
use std::ffi::{CString, OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Write};
use std::iter;
use std::mem;
use std::os::unix::prelude::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr;

/// Creates a namespace and sets up a chroot jail.
pub fn activate(profile: &Profile) -> Result<(),c_int> {
    activate_in_jail(profile).map(|_| ())
}

/// Like `activate`, and returns the directory the jail was built in. That directory stays behind
/// on the real filesystem, empty, once the process exits; `probe` removes its own.
pub fn activate_in_jail(profile: &Profile) -> Result<PathBuf,c_int> {
    let jail = try!(ChrootJail::new(profile));
    try!(jail.enter());
    try!(drop_capabilities());
    Ok(jail.directory)
}

/// A `chroot` jail with a restricted view of the filesystem inside it.
struct ChrootJail {
    directory: PathBuf,
}

impl ChrootJail {
    /// Creates a new `chroot` jail.
    fn new(profile: &Profile) -> Result<ChrootJail,c_int> {
        let prefix = CString::new("/tmp/gaol.XXXXXX").unwrap();
        let mut prefix: Vec<u8> = prefix.as_bytes_with_nul().iter().map(|x| *x).collect();
        unsafe {
            if libc::mkdtemp(prefix.as_mut_ptr() as *mut c_char).is_null() {
                return Err(-1)
            }
        }
        let jail_dir = PathBuf::from(OsStr::from_bytes(&prefix[..prefix.len() - 1]));
        let jail = ChrootJail {
            directory: jail_dir,
        };

        let dest = CString::new(jail.directory
                                    .as_os_str()
                                    .to_str()
                                    .unwrap()
                                    .as_bytes()).unwrap();
        let tmpfs = CString::new("tmpfs").unwrap();
        let result = unsafe {
            libc::mount(tmpfs.as_ptr(),
                        dest.as_ptr(),
                        tmpfs.as_ptr(),
                        libc::MS_NOATIME | libc::MS_NODEV | libc::MS_NOEXEC | libc::MS_NOSUID,
                        ptr::null())
        };
        if result != 0 {
            return Err(result)
        }

        for operation in profile.allowed_operations().iter() {
            match *operation {
                Operation::FileReadAll(PathPattern::Literal(ref path)) |
                Operation::FileReadAll(PathPattern::Subpath(ref path)) => {
                    try!(jail.bind_mount(path));
                }
                _ => {}
            }
        }

        Ok(jail)
    }

    /// Enters the `chroot` jail.
    fn enter(&self) -> Result<(),c_int> {
        let directory = CString::new(self.directory
                                         .as_os_str()
                                         .to_str()
                                         .unwrap()
                                         .as_bytes()).unwrap();
        let result = unsafe {
            libc::chroot(directory.as_ptr())
        };
        if result != 0 {
            return Err(result)
        }

        match env::set_current_dir(&Path::new(".")) {
            Ok(_) => Ok(()),
            Err(_) => Err(-1),
        }
    }

    /// Bind mounts a path into our chroot jail.
    fn bind_mount(&self, source_path: &Path) -> Result<(),c_int> {
        // Create all intermediate directories.
        let mut destination_path = self.directory.clone();
        let mut components: Vec<OsString> =
            source_path.components().skip(1)
                                    .map(|component| component.as_os_str().to_os_string())
                                    .collect();
        let last_component = components.pop();
        for component in components.into_iter() {
            destination_path.push(component);
            if fs::create_dir(&destination_path).is_err() {
                return Err(-1)
            }
        }

        // Create the mount file or directory.
        if let Some(last_component) = last_component {
            destination_path.push(last_component);
            match fs::metadata(source_path) {
                Ok(ref metadata) if metadata.is_dir() => {
                    if fs::create_dir(&destination_path).is_err() {
                        return Err(-1)
                    }
                }
                Ok(_) => {
                    if File::create(&destination_path).is_err() {
                        return Err(-1)
                    }
                }
                Err(_) => {
                    // The source directory didn't exist. Just don't create the bind mount.
                    return Ok(())
                }
            }
        }

        // Create the bind mount.
        let source_path = CString::new(source_path.as_os_str()
                                                  .to_str()
                                                  .unwrap()
                                                  .as_bytes()).unwrap();
        let destination_path = CString::new(destination_path.as_os_str()
                                                            .to_str()
                                                            .unwrap()
                                                            .as_bytes()).unwrap();
        let bind = CString::new("bind").unwrap();
        let result = unsafe {
            libc::mount(source_path.as_ptr(),
                  destination_path.as_ptr(),
                  bind.as_ptr(),
                  libc::MS_MGC_VAL | libc::MS_BIND | libc::MS_REC,
                  ptr::null_mut())
        };
        if result == 0 {
            Ok(())
        } else {
            Err(result)
        }
    }
}

/// Removes fake-superuser capabilities. This removes our ability to mess with the filesystem view
/// we've set up.
fn drop_capabilities() -> Result<(),c_int> {
    let capability_data: Vec<_> = iter::repeat(__user_cap_data_struct {
        effective: 0,
        permitted: 0,
        inheritable: 0,
    }).take(_LINUX_CAPABILITY_U32S_3 as usize).collect();
    let result = unsafe {
        capset(&__user_cap_header_struct {
            version: _LINUX_CAPABILITY_VERSION_3,
            pid: 0,
        }, capability_data.as_ptr())
    };
    if result == 0 {
        Ok(())
    } else {
        Err(result)
    }
}

/// Sets up the user namespace.
///
/// There is deliberately no PID namespace. Servo registers a memory reporter named after
/// `std::process::id()`, and inside a PID namespace every content process is PID 1: the second
/// registration panics the browser's memory profiler thread. The seccomp filter has no `kill`,
/// `tgkill`, `ptrace` or `pidfd_open`, and `/proc` is not mounted in the jail, so the namespace
/// protected little.
unsafe fn prepare_user_namespace(parent_uid: uid_t, parent_gid: gid_t) -> io::Result<()> {
    if libc::unshare(libc::CLONE_NEWUSER) != 0 {
        return Err(io::Error::last_os_error())
    }

    // See http://crbug.com/457362 for more information on this.
    try!(try!(File::create(&Path::new("/proc/self/setgroups"))).write_all(b"deny"));

    let gid_contents = format!("0 {} 1", parent_gid);
    try!(try!(File::create(&Path::new("/proc/self/gid_map"))).write_all(gid_contents.as_bytes()));
    let uid_contents = format!("0 {} 1", parent_uid);
    try!(try!(File::create(&Path::new("/proc/self/uid_map"))).write_all(uid_contents.as_bytes()));
    Ok(())
}

/// The namespaces besides the user namespace: always an IPC namespace, a mount namespace and a
/// UTS namespace. Additionally, if we aren't allowing network operations, a network namespace.
fn auxiliary_namespace_flags(profile: &Profile) -> c_int {
    let mut unshare_flags = libc::CLONE_NEWIPC | libc::CLONE_NEWNS | libc::CLONE_NEWUTS;
    if !profile.allowed_operations().iter().any(|operation| {
        match *operation {
            Operation::NetworkOutbound(_) => true,
            _ => false,
        }
    }) {
        unshare_flags |= libc::CLONE_NEWNET
    }
    unshare_flags
}

/// Spawns a child process in a new namespace.
///
/// This function is quite tricky. Hic sunt dracones!
pub fn start(profile: &Profile, command: &mut Command) -> io::Result<Process> {
    // Store our root namespace UID and GID because they're going to change once we enter a user
    // namespace.
    let (parent_uid, parent_gid) = unsafe {
        (libc::getuid(), libc::getgid())
    };

    let unshare_flags = auxiliary_namespace_flags(profile);

    unsafe {
        // Create a pipe so we can communicate the PID of our grandchild back.
        let mut pipe_fds = [0, 0];
        assert!(libc::pipe(&mut pipe_fds[0]) == 0);

        // Set this `prctl` flag so that we can wait on our grandchild. (Otherwise it'll be
        // reparented to init.)
        assert!(libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) == 0);

        // Fork so that we can unshare without removing our ability to create threads.
        let child = libc::fork();
        if child == 0 {
            // Close the reading end of the pipe.
            libc::close(pipe_fds[0]);

            // Set up our user namespace.
            prepare_user_namespace(parent_uid, parent_gid).unwrap();

            // Fork again, so that the process we start is reparented to our subreaper parent
            // when this intermediate child exits.
            match libc::fork() {
                0 => {
                    // Enter the auxiliary namespaces.
                    assert!(libc::unshare(unshare_flags) == 0);

                    // Go ahead and start the command.
                    drop(unix::process::exec(command));
                    libc::abort()
                }
                grandchild_pid => {
                    // Send the PID of our child up to our parent and exit.
                    assert!(libc::write(pipe_fds[1],
                                        &grandchild_pid as *const pid_t as *const c_void,
                                        mem::size_of::<pid_t>() as size_t) ==
                                            mem::size_of::<pid_t>() as ssize_t);
                    libc::exit(0);
                }
            }
        }

        // Grandparent execution continues here. First, close the writing end of the pipe.
        libc::close(pipe_fds[1]);

        // Retrieve our grandchild's PID. If the intermediate child could not set up its
        // namespaces (user namespaces disabled, for one) it exits without sending one.
        let mut grandchild_pid: pid_t = 0;
        let read = libc::read(pipe_fds[0],
                              &mut grandchild_pid as *mut i32 as *mut c_void,
                              mem::size_of::<pid_t>() as size_t);
        libc::close(pipe_fds[0]);

        // Reap the intermediate child; nothing else waits for it.
        let mut status = 0;
        libc::waitpid(child, &mut status, 0);

        if read != mem::size_of::<pid_t>() as ssize_t {
            return Err(io::Error::new(io::ErrorKind::Other,
                                      "the sandbox set-up process exited before starting the \
                                       command (are unprivileged user namespaces disabled?)"))
        }
        Ok(Process {
            pid: grandchild_pid,
        })
    }
}

/// What `probe` found out in the child: the stage that failed.
const PROBE_OK: u8 = 0xff;
const PROBE_STAGES: [&'static str; 6] = [
    "creating the user namespace",
    "creating the IPC, mount, UTS and network namespaces",
    "building the chroot jail",
    "restricting the process",
    "loading the seccomp filter",
    "running inside the sandbox",
];
const PROBE_TIMEOUT_MS: c_int = 5000;

fn last_errno() -> c_int {
    io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

fn probe_report(stage: u8, errno: c_int, jail: &[u8]) -> Vec<u8> {
    let mut report = vec![stage];
    report.extend_from_slice(&[errno as u8, (errno >> 8) as u8, (errno >> 16) as u8,
                               (errno >> 24) as u8]);
    report.extend_from_slice(jail);
    report
}

/// Enters the sandbox for `profile` in a throw-away child process, the same way a sandboxed
/// process does (`start` for the namespaces, then `ChildSandbox::activate`), and then does the
/// handful of things every Servo content process needs right away: read resource limits, start a
/// thread, open the profile's files, pass a message over a socket pair.
///
/// Returns why not if the sandbox cannot be used on this machine (user namespaces disabled by
/// sysctl or AppArmor, no permission to mount in them, a kernel or libc that needs a system call
/// the filter lacks, ...). Call it from a process that is about to start sandboxed children.
pub fn probe(profile: &Profile) -> Result<(), String> {
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    let flags = auxiliary_namespace_flags(profile);
    unsafe {
        let mut fds = [0 as c_int; 2];
        if libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) != 0 {
            return Err(format!("pipe2 failed: {}", io::Error::last_os_error()))
        }
        let child = libc::fork();
        if child < 0 {
            let error = io::Error::last_os_error();
            libc::close(fds[0]);
            libc::close(fds[1]);
            return Err(format!("fork failed: {}", error))
        }
        if child == 0 {
            libc::close(fds[0]);
            let report = probe_child(profile, uid, gid, flags);
            libc::write(fds[1], report.as_ptr() as *const c_void, report.len() as size_t);
            libc::_exit(0);
        }
        libc::close(fds[1]);

        let mut report: Vec<u8> = Vec::new();
        let mut timed_out = false;
        loop {
            let mut pollfd = libc::pollfd { fd: fds[0], events: libc::POLLIN, revents: 0 };
            let ready = libc::poll(&mut pollfd, 1, PROBE_TIMEOUT_MS);
            if ready == 0 {
                timed_out = true;
                break
            }
            if ready < 0 {
                if last_errno() == libc::EINTR {
                    continue
                }
                break
            }
            let mut chunk = [0u8; 512];
            let count = libc::read(fds[0], chunk.as_mut_ptr() as *mut c_void,
                                   chunk.len() as size_t);
            if count <= 0 {
                break
            }
            report.extend_from_slice(&chunk[..count as usize]);
        }
        libc::close(fds[0]);
        if timed_out {
            libc::kill(child, libc::SIGKILL);
        }
        let mut status = 0;
        while libc::waitpid(child, &mut status, 0) < 0 && last_errno() == libc::EINTR {}

        // The jail directory was created on the real filesystem; its contents lived in the
        // child's mount namespace, so it is empty now.
        if report.len() > 5 {
            if let Ok(path) = CString::new(&report[5..]) {
                libc::rmdir(path.as_ptr());
            }
        }

        if timed_out {
            return Err(format!("the probe process did not finish within {} ms", PROBE_TIMEOUT_MS))
        }
        if report.len() < 5 {
            return Err(if libc::WIFSIGNALED(status) {
                format!("the probe process was killed by signal {} (31 is a seccomp violation)",
                        libc::WTERMSIG(status))
            } else {
                format!("the probe process exited with status {} without a result",
                        libc::WEXITSTATUS(status))
            })
        }
        if report[0] == PROBE_OK {
            if libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0 {
                return Ok(())
            }
            return Err("the probe process passed but did not exit cleanly".to_string())
        }
        let errno = report[1] as c_int | (report[2] as c_int) << 8 | (report[3] as c_int) << 16 |
                    (report[4] as c_int) << 24;
        let stage = PROBE_STAGES.get(report[0] as usize).map(|stage| *stage).unwrap_or("probing");
        Err(format!("failed while {}: {}", stage, io::Error::from_raw_os_error(errno)))
    }
}

/// The part of `probe` that runs in the forked child. Returns the report for the parent.
unsafe fn probe_child(profile: &Profile, uid: uid_t, gid: gid_t, flags: c_int) -> Vec<u8> {
    if let Err(error) = prepare_user_namespace(uid, gid) {
        return probe_report(0, error.raw_os_error().unwrap_or(0), b"")
    }
    if libc::unshare(flags) != 0 {
        return probe_report(1, last_errno(), b"")
    }
    // The same three steps as `ChildSandbox::activate`.
    let jail = match activate_in_jail(profile) {
        Ok(jail) => jail.as_os_str().as_bytes().to_vec(),
        Err(_) => return probe_report(2, last_errno(), b""),
    };
    if misc::activate().is_err() {
        return probe_report(3, last_errno(), &jail)
    }
    if seccomp::Filter::new(profile).activate().is_err() {
        return probe_report(4, last_errno(), &jail)
    }
    match probe_workload(profile) {
        Ok(()) => probe_report(PROBE_OK, 0, &jail),
        Err(errno) => probe_report(5, errno, &jail),
    }
}

/// What a content process does right after entering the sandbox.
unsafe fn probe_workload(profile: &Profile) -> Result<(), c_int> {
    // glibc >= 2.33 reads limits with `prlimit64`.
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    if libc::getrlimit(libc::RLIMIT_STACK, &mut limit) != 0 {
        return Err(last_errno())
    }

    // Worker threads: `clone3` falls back to `clone`, with futex-based joining and allocation.
    match std::thread::Builder::new().spawn(|| vec![1u8; 1 << 20].iter().count()) {
        Ok(handle) => {
            if handle.join().is_err() {
                return Err(libc::EAGAIN)
            }
        }
        Err(error) => return Err(error.raw_os_error().unwrap_or(libc::EAGAIN)),
    }

    // Files the profile grants.
    for operation in profile.allowed_operations().iter() {
        if let Operation::FileReadAll(PathPattern::Literal(path)) = operation {
            let mut buffer = [0u8; 1];
            let result = File::open(path).and_then(|mut file| io::Read::read(&mut file, &mut buffer));
            if let Err(error) = result {
                return Err(error.raw_os_error().unwrap_or(libc::EIO))
            }
        }
    }

    // A message over a socket pair with `sendmsg`/`recvmsg`, and toggling O_NONBLOCK, the way
    // ipc-channel does for every channel.
    let mut pair = [0 as c_int; 2];
    if libc::socketpair(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0,
                        pair.as_mut_ptr()) != 0 {
        return Err(last_errno())
    }
    let byte = [42u8];
    let mut iov = libc::iovec { iov_base: byte.as_ptr() as *mut c_void, iov_len: 1 };
    let mut message: libc::msghdr = mem::zeroed();
    message.msg_iov = &mut iov;
    message.msg_iovlen = 1;
    if libc::sendmsg(pair[0], &message, 0) != 1 {
        return Err(last_errno())
    }
    let mut received = [0u8; 1];
    iov.iov_base = received.as_mut_ptr() as *mut c_void;
    if libc::recvmsg(pair[1], &mut message, 0) != 1 {
        return Err(last_errno())
    }
    let status_flags = libc::fcntl(pair[1], libc::F_GETFL);
    if status_flags < 0 ||
            libc::fcntl(pair[1], libc::F_SETFL, status_flags | libc::O_NONBLOCK) != 0 {
        return Err(last_errno())
    }
    Ok(())
}

#[repr(C)]
#[allow(non_camel_case_types)]
struct __user_cap_header_struct {
    version: u32,
    pid: c_int,
}

#[repr(C)]
#[allow(non_camel_case_types)]
#[derive(Copy, Clone)]
struct __user_cap_data_struct {
    effective: u32,
    permitted: u32,
    inheritable: u32,
}

#[allow(non_camel_case_types)]
type cap_user_header_t = *const __user_cap_header_struct;

#[allow(non_camel_case_types)]
type const_cap_user_data_t = *const __user_cap_data_struct;

const _LINUX_CAPABILITY_VERSION_3: u32 = 0x20080522;
const _LINUX_CAPABILITY_U32S_3: u32 = 2;
extern {
    fn capset(hdrp: cap_user_header_t, datap: const_cap_user_data_t) -> c_int;
}
