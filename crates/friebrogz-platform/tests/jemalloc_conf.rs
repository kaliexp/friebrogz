//! Proves the exported `malloc_conf` reaches jemalloc: servo-allocator installs jemalloc as the
//! global allocator, and the options below come only from our `_rjem_malloc_conf` symbol.
#![cfg(not(windows))]

use std::ffi::{CStr, c_void};

use servo_allocator as _;

fn read<T: Default>(name: &CStr) -> T {
    let mut value = T::default();
    let mut len = size_of::<T>();
    // SAFETY: `value` is a live T and `len` is its size.
    let rc = unsafe {
        tikv_jemalloc_sys::mallctl(name.as_ptr(), (&raw mut value).cast::<c_void>(), &mut len, std::ptr::null_mut(), 0)
    };
    assert_eq!(rc, 0, "mallctl {name:?}");
    value
}

#[test]
fn exported_malloc_conf_is_applied() {
    // Referencing the static keeps the object file (and its exported symbol) linked.
    let _ = &friebrogz_platform::memory::MALLOC_CONF;
    let _boxed = Box::new(0u8);
    assert!(read::<bool>(c"opt.background_thread"));
    assert_eq!(read::<u32>(c"opt.narenas"), 4);
}

#[test]
fn configure_allocator_changes_decay() {
    friebrogz_platform::memory::configure_allocator();
    assert_eq!(read::<isize>(c"arenas.dirty_decay_ms"), 1000);
    assert_eq!(read::<isize>(c"arenas.muzzy_decay_ms"), 0);
    friebrogz_platform::memory::trim();
}
