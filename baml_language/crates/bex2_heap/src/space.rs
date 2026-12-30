//! The host OS virtual memory page size.

use std::sync::OnceLock;

/// Returns the host OS virtual memory page size in bytes (cached once).
#[inline]
pub fn os_page_size() -> usize {
    static PAGE_SIZE: OnceLock<usize> = OnceLock::new();
    *PAGE_SIZE.get_or_init(detect_os_page_size)
}

#[cfg(unix)]
fn detect_os_page_size() -> usize {
    unsafe extern "C" {
        fn sysconf(name: std::ffi::c_int) -> std::ffi::c_long;
    }
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly"
    ))]
    const SC_PAGESIZE: std::ffi::c_int = 29;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    const SC_PAGESIZE: std::ffi::c_int = 30;

    let raw = unsafe { sysconf(SC_PAGESIZE) };
    usize::try_from(raw)
        .ok()
        .filter(|&v| v.is_power_of_two() && v >= 4096)
        .unwrap_or(4096)
}

#[cfg(windows)]
fn detect_os_page_size() -> usize {
    #[repr(C)]
    struct SystemInfo {
        oem_id: u32,
        page_size: u32,
        min_app_addr: *mut std::ffi::c_void,
        max_app_addr: *mut std::ffi::c_void,
        active_proc_mask: usize,
        num_processors: u32,
        processor_type: u32,
        alloc_granularity: u32,
        processor_level: u16,
        processor_revision: u16,
    }
    unsafe extern "system" {
        fn GetSystemInfo(lp_system_info: *mut SystemInfo);
    }
    let mut info = std::mem::MaybeUninit::<SystemInfo>::zeroed();
    unsafe { GetSystemInfo(info.as_mut_ptr()) };
    let size = unsafe { info.assume_init().page_size as usize };
    if size.is_power_of_two() && size >= 4096 {
        size
    } else {
        4096
    }
}

#[cfg(not(any(unix, windows)))]
fn detect_os_page_size() -> usize {
    4096
}
