//! System memory availability and per-process-tree memory footprint.

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Pressure {
    Normal,
    Moderate,
    Critical,
}

/// Bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SystemMemory {
    pub total: u64,
    pub available: u64,
}

/// Available below 8% of total is Critical, below 15% is Moderate.
pub fn pressure(mem: &SystemMemory) -> Pressure {
    if mem.total == 0 {
        return Pressure::Normal;
    }
    let available = u128::from(mem.available) * 100;
    let total = u128::from(mem.total);
    if available < total * 8 {
        Pressure::Critical
    } else if available < total * 15 {
        Pressure::Moderate
    } else {
        Pressure::Normal
    }
}

pub fn system_memory() -> Option<SystemMemory> {
    imp::system_memory()
}

/// Bytes used by `root_pid` and all its descendants; `None` if the root process is gone.
/// Descendants that vanish while measuring are skipped.
pub fn process_tree_footprint(root_pid: u32) -> Option<u64> {
    imp::process_tree_footprint(root_pid)
}

#[cfg(target_os = "linux")]
mod imp {
    use super::SystemMemory;
    use std::collections::HashMap;
    use std::fs;

    pub fn system_memory() -> Option<SystemMemory> {
        parse_meminfo(&fs::read_to_string("/proc/meminfo").ok()?)
    }

    pub(super) fn parse_meminfo(text: &str) -> Option<SystemMemory> {
        let field = |name: &str| -> Option<u64> {
            let line = text.lines().find(|l| l.starts_with(name))?;
            let kb: u64 = line[name.len()..].trim().trim_end_matches("kB").trim().parse().ok()?;
            Some(kb * 1024)
        };
        Some(SystemMemory { total: field("MemTotal:")?, available: field("MemAvailable:")? })
    }

    /// Parent pid from `/proc/<pid>/stat`. The comm field may contain spaces and
    /// parentheses, so parsing starts after the last `)`.
    pub(super) fn parse_ppid(stat: &str) -> Option<u32> {
        let rest = &stat[stat.rfind(')')? + 1..];
        rest.split_whitespace().nth(1)?.parse().ok()
    }

    fn children_map() -> HashMap<u32, Vec<u32>> {
        let mut map: HashMap<u32, Vec<u32>> = HashMap::new();
        let Ok(dir) = fs::read_dir("/proc") else { return map };
        for entry in dir.flatten() {
            let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else {
                continue;
            };
            let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) else { continue };
            if let Some(ppid) = parse_ppid(&stat) {
                map.entry(ppid).or_default().push(pid);
            }
        }
        map
    }

    /// `root` followed by all of its descendants.
    pub(super) fn tree(root: u32) -> Vec<u32> {
        let children = children_map();
        let mut out = vec![root];
        let mut i = 0;
        while i < out.len() {
            if let Some(kids) = children.get(&out[i]) {
                for &k in kids {
                    if !out.contains(&k) {
                        out.push(k);
                    }
                }
            }
            i += 1;
        }
        out
    }

    pub(super) fn pss_bytes(pid: u32) -> Option<u64> {
        let text = fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).ok()?;
        let line = text.lines().find(|l| l.starts_with("Pss:"))?;
        let kb: u64 = line["Pss:".len()..].trim().trim_end_matches("kB").trim().parse().ok()?;
        Some(kb * 1024)
    }

    pub fn process_tree_footprint(root: u32) -> Option<u64> {
        fs::metadata(format!("/proc/{root}")).ok()?;
        let mut total = 0;
        let mut measured = false;
        for pid in tree(root) {
            if let Some(b) = pss_bytes(pid) {
                total += b;
                measured = true;
            }
        }
        measured.then_some(total)
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::SystemMemory;
    use std::ffi::{c_int, c_void};

    const HOST_VM_INFO64: c_int = 4;
    const RUSAGE_INFO_V2: c_int = 2;

    #[repr(C)]
    #[derive(Default)]
    struct VmStatistics64 {
        free_count: u32,
        active_count: u32,
        inactive_count: u32,
        wire_count: u32,
        zero_fill_count: u64,
        reactivations: u64,
        pageins: u64,
        pageouts: u64,
        faults: u64,
        cow_faults: u64,
        lookups: u64,
        hits: u64,
        purges: u64,
        purgeable_count: u32,
        speculative_count: u32,
        decompressions: u64,
        compressions: u64,
        swapins: u64,
        swapouts: u64,
        compressor_page_count: u32,
        throttled_count: u32,
        external_page_count: u32,
        internal_page_count: u32,
        total_uncompressed_pages_in_compressor: u64,
    }

    #[repr(C)]
    #[derive(Default)]
    struct RusageInfoV2 {
        ri_uuid: [u8; 16],
        ri_user_time: u64,
        ri_system_time: u64,
        ri_pkg_idle_wkups: u64,
        ri_interrupt_wkups: u64,
        ri_pageins: u64,
        ri_wired_size: u64,
        ri_resident_size: u64,
        ri_phys_footprint: u64,
        ri_proc_start_abstime: u64,
        ri_proc_exit_abstime: u64,
        ri_child_user_time: u64,
        ri_child_system_time: u64,
        ri_child_pkg_idle_wkups: u64,
        ri_child_interrupt_wkups: u64,
        ri_child_pageins: u64,
        ri_child_elapsed_abstime: u64,
        ri_diskio_bytesread: u64,
        ri_diskio_byteswritten: u64,
    }

    unsafe extern "C" {
        fn mach_host_self() -> u32;
        fn host_statistics64(host: u32, flavor: c_int, info: *mut c_int, count: *mut u32) -> c_int;
        fn proc_pid_rusage(pid: c_int, flavor: c_int, buffer: *mut c_void) -> c_int;
        fn proc_listchildpids(ppid: c_int, buffer: *mut c_void, buffersize: c_int) -> c_int;
    }

    pub fn system_memory() -> Option<SystemMemory> {
        let mut total: u64 = 0;
        let mut len = std::mem::size_of::<u64>();
        // SAFETY: `total` and `len` match the 8-byte hw.memsize value; the name is NUL-terminated.
        let rc = unsafe {
            libc::sysctlbyname(
                c"hw.memsize".as_ptr(),
                (&mut total as *mut u64).cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc != 0 || total == 0 {
            return None;
        }

        let mut stats = VmStatistics64::default();
        let mut count = (std::mem::size_of::<VmStatistics64>() / std::mem::size_of::<c_int>()) as u32;
        // SAFETY: `stats` is a repr(C) vm_statistics64 and `count` is its size in 32-bit words.
        let rc = unsafe {
            host_statistics64(mach_host_self(), HOST_VM_INFO64, (&mut stats as *mut VmStatistics64).cast(), &mut count)
        };
        if rc != 0 {
            return None;
        }
        // SAFETY: sysconf has no preconditions.
        let page = u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).ok().filter(|p| *p > 0)?;
        let pages = u64::from(stats.free_count) + u64::from(stats.inactive_count) + u64::from(stats.purgeable_count);
        Some(SystemMemory { total, available: (pages * page).min(total) })
    }

    fn footprint(pid: u32) -> Option<u64> {
        let mut info = RusageInfoV2::default();
        // SAFETY: `info` is a repr(C) rusage_info_v2, the layout RUSAGE_INFO_V2 fills.
        let rc = unsafe { proc_pid_rusage(pid as c_int, RUSAGE_INFO_V2, (&mut info as *mut RusageInfoV2).cast()) };
        (rc == 0).then_some(info.ri_phys_footprint)
    }

    fn children(pid: u32) -> Vec<u32> {
        const CAP: usize = 4096;
        let mut buf = vec![0 as c_int; CAP];
        // SAFETY: the buffer holds CAP ints and the size passed is its byte length.
        let rc = unsafe {
            proc_listchildpids(pid as c_int, buf.as_mut_ptr().cast(), (CAP * std::mem::size_of::<c_int>()) as c_int)
        };
        if rc <= 0 {
            return Vec::new();
        }
        // The return value is a count or a byte length depending on the OS release;
        // the buffer is zero-initialised so non-zero entries are the children.
        buf.into_iter().filter(|p| *p > 0).map(|p| p as u32).collect()
    }

    pub fn process_tree_footprint(root: u32) -> Option<u64> {
        let mut pids = vec![root];
        let mut i = 0;
        while i < pids.len() {
            for k in children(pids[i]) {
                if !pids.contains(&k) {
                    pids.push(k);
                }
            }
            i += 1;
        }
        let mut total = 0;
        let mut measured = false;
        for pid in pids {
            if let Some(b) = footprint(pid) {
                total += b;
                measured = true;
            }
        }
        measured.then_some(total)
    }
}

#[cfg(windows)]
mod imp {
    use super::SystemMemory;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    pub fn system_memory() -> Option<SystemMemory> {
        // SAFETY: zeroed MEMORYSTATUSEX is valid; dwLength is set before the call.
        unsafe {
            let mut status: MEMORYSTATUSEX = std::mem::zeroed();
            status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
            if GlobalMemoryStatusEx(&mut status) == 0 {
                return None;
            }
            Some(SystemMemory { total: status.ullTotalPhys, available: status.ullAvailPhys })
        }
    }

    /// (pid, parent pid) for every process in a snapshot.
    fn process_list() -> Vec<(u32, u32)> {
        let mut out = Vec::new();
        // SAFETY: the snapshot handle is closed before returning; the entry struct has dwSize set.
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE {
                return out;
            }
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut ok = Process32FirstW(snap, &mut entry) != 0;
            while ok {
                out.push((entry.th32ProcessID, entry.th32ParentProcessID));
                ok = Process32NextW(snap, &mut entry) != 0;
            }
            CloseHandle(snap);
        }
        out
    }

    fn private_usage(pid: u32) -> Option<u64> {
        // SAFETY: the process handle is closed before returning; the counters struct has cb set.
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return None;
            }
            let mut counters: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
            let cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
            counters.cb = cb;
            let ok = K32GetProcessMemoryInfo(handle, (&mut counters as *mut PROCESS_MEMORY_COUNTERS_EX).cast(), cb);
            CloseHandle(handle);
            (ok != 0).then_some(counters.PrivateUsage as u64)
        }
    }

    pub fn process_tree_footprint(root: u32) -> Option<u64> {
        let list = process_list();
        let mut pids = vec![root];
        let mut i = 0;
        while i < pids.len() {
            let parent = pids[i];
            for &(pid, ppid) in &list {
                if ppid == parent && pid != parent && !pids.contains(&pid) {
                    pids.push(pid);
                }
            }
            i += 1;
        }
        let mut total = 0;
        let mut measured = false;
        for pid in pids {
            if let Some(b) = private_usage(pid) {
                total += b;
                measured = true;
            }
        }
        measured.then_some(total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem(total: u64, available: u64) -> SystemMemory {
        SystemMemory { total, available }
    }

    #[test]
    fn pressure_thresholds() {
        assert_eq!(pressure(&mem(1000, 1000)), Pressure::Normal);
        assert_eq!(pressure(&mem(1000, 150)), Pressure::Normal);
        assert_eq!(pressure(&mem(1000, 149)), Pressure::Moderate);
        assert_eq!(pressure(&mem(1000, 80)), Pressure::Moderate);
        assert_eq!(pressure(&mem(1000, 79)), Pressure::Critical);
        assert_eq!(pressure(&mem(1000, 0)), Pressure::Critical);
        assert_eq!(pressure(&mem(0, 0)), Pressure::Normal);
        assert!(Pressure::Normal < Pressure::Moderate && Pressure::Moderate < Pressure::Critical);
        // no overflow with huge values
        assert_eq!(pressure(&mem(u64::MAX, u64::MAX)), Pressure::Normal);
    }

    #[test]
    fn system_memory_is_sane() {
        let m = system_memory().expect("system memory");
        assert!(m.total > 0 && m.available > 0 && m.available <= m.total);
    }

    #[cfg(target_os = "linux")]
    mod linux {
        use super::super::imp;
        use super::super::*;

        #[test]
        fn meminfo_parsing() {
            let text = "MemTotal:       16000000 kB\nMemFree:  100 kB\nMemAvailable:    4000000 kB\n";
            let m = imp::parse_meminfo(text).unwrap();
            assert_eq!(m.total, 16_000_000 * 1024);
            assert_eq!(m.available, 4_000_000 * 1024);
            assert!(imp::parse_meminfo("MemTotal: 5 kB\n").is_none());
        }

        #[test]
        fn stat_parsing_handles_odd_comm() {
            assert_eq!(imp::parse_ppid("123 (bash) S 77 123 123 0 -1"), Some(77));
            assert_eq!(imp::parse_ppid("123 (my (weird) name) R 42 1 1 0"), Some(42));
            assert_eq!(imp::parse_ppid("123 (a b c) S 9 1"), Some(9));
            assert_eq!(imp::parse_ppid("garbage"), None);
        }

        #[test]
        fn own_footprint_is_positive() {
            assert!(process_tree_footprint(std::process::id()).unwrap() > 0);
        }

        #[test]
        fn tree_includes_spawned_child() {
            let mut child = std::process::Command::new("sleep").arg("5").spawn().expect("spawn sleep");
            let child_pid = child.id();
            let own = std::process::id();
            let members = imp::tree(own);
            let tree_total = process_tree_footprint(own);
            let child_alone = process_tree_footprint(child_pid);
            child.kill().ok();
            child.wait().ok();
            assert!(members.contains(&child_pid));
            let child_alone = child_alone.expect("child footprint");
            assert!(child_alone > 0);
            assert!(tree_total.unwrap() >= child_alone);
        }

        #[test]
        fn vanished_process_is_none() {
            let mut child = std::process::Command::new("true").spawn().expect("spawn true");
            let pid = child.id();
            child.wait().unwrap();
            assert_eq!(process_tree_footprint(pid), None);
        }
    }
}
