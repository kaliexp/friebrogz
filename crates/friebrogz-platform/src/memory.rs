//! Allocator tuning, heap trimming and the memory monitor thread.

use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use friebrogz_core::sysmem::{self, Pressure, SystemMemory};

#[cfg(not(windows))]
mod jemalloc {
    use std::ffi::{CStr, c_char, c_void};
    use std::ptr;

    /// Options read by jemalloc at its first allocation, in every process built from this
    /// binary (content processes included). The symbol carries the `_rjem_` prefix that
    /// tikv-jemalloc-sys builds jemalloc with.
    #[repr(transparent)]
    pub struct ConfPtr(*const c_char);
    // SAFETY: the pointer refers to an immutable 'static string.
    unsafe impl Sync for ConfPtr {}

    #[unsafe(export_name = "_rjem_malloc_conf")]
    pub static MALLOC_CONF: ConfPtr =
        ConfPtr(c"background_thread:true,dirty_decay_ms:1000,muzzy_decay_ms:0,narenas:4".as_ptr());

    pub fn write<T>(name: &CStr, mut value: T) -> i32 {
        // SAFETY: `name` is NUL-terminated and `value` is a live T of the size passed.
        unsafe {
            tikv_jemalloc_sys::mallctl(
                name.as_ptr(),
                ptr::null_mut(),
                ptr::null_mut(),
                (&raw mut value).cast::<c_void>(),
                size_of::<T>(),
            )
        }
    }

    pub fn read<T: Default>(name: &CStr) -> Result<T, i32> {
        let mut value = T::default();
        let mut len = size_of::<T>();
        // SAFETY: `value` is a live T and `len` holds its size.
        let rc = unsafe {
            tikv_jemalloc_sys::mallctl(
                name.as_ptr(),
                (&raw mut value).cast::<c_void>(),
                &mut len,
                ptr::null_mut(),
                0,
            )
        };
        if rc == 0 { Ok(value) } else { Err(rc) }
    }

    pub fn call(name: &CStr) -> i32 {
        // SAFETY: a control without input or output.
        unsafe { tikv_jemalloc_sys::mallctl(name.as_ptr(), ptr::null_mut(), ptr::null_mut(), ptr::null_mut(), 0) }
    }
}

#[cfg(not(windows))]
pub use jemalloc::MALLOC_CONF;

#[cfg(not(windows))]
const DIRTY_DECAY_MS: isize = 1000;
#[cfg(not(windows))]
const MUZZY_DECAY_MS: isize = 0;

/// First call in main() (browser and content processes): jemalloc background_thread on,
/// dirty/muzzy decay short, via mallctl. No-op on Windows.
pub fn configure_allocator() {
    #[cfg(not(windows))]
    {
        use std::ffi::CString;

        fn check(what: &str, rc: i32) {
            if rc != 0 {
                log::warn!("jemalloc: setting {what} failed (error {rc})");
            }
        }

        check("background_thread", jemalloc::write(c"background_thread", true));
        check("arenas.dirty_decay_ms", jemalloc::write(c"arenas.dirty_decay_ms", DIRTY_DECAY_MS));
        check("arenas.muzzy_decay_ms", jemalloc::write(c"arenas.muzzy_decay_ms", MUZZY_DECAY_MS));
        match jemalloc::read::<u32>(c"arenas.narenas") {
            Ok(count) => {
                for i in 0..count {
                    for (key, value) in [("dirty", DIRTY_DECAY_MS), ("muzzy", MUZZY_DECAY_MS)] {
                        let name = CString::new(format!("arena.{i}.{key}_decay_ms")).expect("no NUL in name");
                        check(name.to_str().unwrap_or("arena decay"), jemalloc::write(&name, value));
                    }
                }
            }
            Err(rc) => log::warn!("jemalloc: reading arenas.narenas failed (error {rc})"),
        }
    }
}

/// Return freed pages to the OS now (jemalloc arena purge; Windows: HeapCompact on the process heap).
pub fn trim() {
    #[cfg(not(windows))]
    {
        // `MALLCTL_ARENAS_ALL`
        let rc = jemalloc::call(c"arena.4096.purge");
        if rc != 0 {
            log::warn!("jemalloc: arena purge failed (error {rc})");
        }
    }
    #[cfg(windows)]
    // SAFETY: the process heap handle is always valid; HeapCompact has no other preconditions.
    unsafe {
        use windows_sys::Win32::System::Memory::{GetProcessHeap, HeapCompact};
        HeapCompact(GetProcessHeap(), 0);
    }
}

#[derive(Clone, Copy, Debug)]
pub struct MemorySample {
    pub footprint: Option<u64>,
    pub system: Option<SystemMemory>,
    pub pressure: Pressure,
}

/// True when pressure differs or the footprint moved by more than 5 %.
fn should_wake(prev: &MemorySample, next: &MemorySample) -> bool {
    if prev.pressure != next.pressure {
        return true;
    }
    match (prev.footprint, next.footprint) {
        (Some(a), Some(b)) => a.abs_diff(b).saturating_mul(20) > a,
        (None, None) => false,
        _ => true,
    }
}

fn take_sample() -> MemorySample {
    let system = sysmem::system_memory();
    MemorySample {
        footprint: sysmem::process_tree_footprint(std::process::id()),
        system,
        pressure: system.as_ref().map_or(Pressure::Normal, sysmem::pressure),
    }
}

/// Samples every `interval` on a thread (process_tree_footprint of this pid + system memory);
/// calls `wake` when pressure changes or footprint moves by > 5 %. Stops when dropped.
pub struct Monitor {
    latest: Arc<Mutex<MemorySample>>,
    stop: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Monitor {
    pub fn start(interval: Duration, wake: Box<dyn Fn() + Send>) -> Monitor {
        let first = take_sample();
        let latest = Arc::new(Mutex::new(first));
        let (stop, stopped) = mpsc::channel::<()>();
        let shared = Arc::clone(&latest);
        let thread = std::thread::Builder::new()
            .name("friebrogz-memory".into())
            .spawn(move || {
                let mut prev = first;
                // Timeout = next tick; a message or a closed channel = stop.
                while let Err(RecvTimeoutError::Timeout) = stopped.recv_timeout(interval) {
                    let next = take_sample();
                    *shared.lock().unwrap_or_else(|e| e.into_inner()) = next;
                    if should_wake(&prev, &next) {
                        prev = next;
                        wake();
                    }
                }
            })
            .map_err(|e| log::warn!("cannot start memory monitor: {e}"))
            .ok();
        Monitor { latest, stop: Some(stop), thread }
    }

    pub fn latest(&self) -> MemorySample {
        *self.latest.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(footprint: Option<u64>, pressure: Pressure) -> MemorySample {
        MemorySample { footprint, system: None, pressure }
    }

    #[test]
    fn wakes_on_pressure_change() {
        assert!(should_wake(&sample(Some(100), Pressure::Normal), &sample(Some(100), Pressure::Moderate)));
    }

    #[test]
    fn wakes_only_beyond_five_percent() {
        let base = sample(Some(1000), Pressure::Normal);
        assert!(!should_wake(&base, &sample(Some(1050), Pressure::Normal)));
        assert!(should_wake(&base, &sample(Some(1051), Pressure::Normal)));
        assert!(should_wake(&base, &sample(Some(949), Pressure::Normal)));
        assert!(!should_wake(&base, &sample(Some(951), Pressure::Normal)));
    }

    #[test]
    fn wakes_when_footprint_appears_or_vanishes() {
        assert!(should_wake(&sample(None, Pressure::Normal), &sample(Some(1), Pressure::Normal)));
        assert!(!should_wake(&sample(None, Pressure::Normal), &sample(None, Pressure::Normal)));
    }

    #[test]
    fn monitor_samples_and_stops_on_drop() {
        let monitor = Monitor::start(Duration::from_millis(10), Box::new(|| {}));
        std::thread::sleep(Duration::from_millis(50));
        assert!(monitor.latest().footprint.is_some() || cfg!(not(any(target_os = "linux", windows, target_os = "macos"))));
        drop(monitor);
    }
}
