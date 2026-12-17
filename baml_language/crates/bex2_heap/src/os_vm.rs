//! Unix virtual-memory primitives shared by the heap ([`crate::space`],
//! [`crate::va_arena`]) and `bex2_scheduler`'s task stacks.
//!
//! Goes through `rustix`: raw syscalls on Linux (no libc on the call path) and
//! libSystem on Darwin, where the syscall ABI is not stable.

use std::{ffi::c_void, io};

use rustix::mm::{self, MapFlags, MprotectFlags, ProtFlags};

/// OS page size. On Linux this reads the aux vector; no syscall.
#[inline]
pub fn page_size() -> usize {
    rustix::param::page_size()
}

/// Maps `len` bytes of private, anonymous, read-write memory. With
/// `noreserve`, Linux does not charge the mapping to overcommit up front.
pub fn map_rw(len: usize, noreserve: bool) -> io::Result<*mut u8> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let flags = if noreserve {
        MapFlags::PRIVATE | MapFlags::NORESERVE
    } else {
        MapFlags::PRIVATE
    };
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let flags = {
        let _ = noreserve;
        MapFlags::PRIVATE
    };
    // SAFETY: anonymous mapping at a kernel-chosen address aliases nothing.
    unsafe {
        mm::mmap_anonymous(
            std::ptr::null_mut(),
            len,
            ProtFlags::READ | ProtFlags::WRITE,
            flags,
        )
    }
    .map(<*mut c_void>::cast)
    .map_err(io::Error::from)
}

/// Reserves `len` bytes of inaccessible address space (`PROT_NONE`, and
/// `MAP_NORESERVE` on Linux so the reservation is not charged to overcommit).
pub fn reserve(len: usize) -> Option<*mut u8> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let flags = MapFlags::PRIVATE | MapFlags::NORESERVE;
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let flags = MapFlags::PRIVATE;
    // SAFETY: anonymous mapping at a kernel-chosen address aliases nothing.
    unsafe { mm::mmap_anonymous(std::ptr::null_mut(), len, ProtFlags::empty(), flags) }
        .ok()
        .map(<*mut c_void>::cast)
}

/// Makes `[start, start + len)` read-write.
///
/// # Safety
/// The range must lie inside a [`reserve`]d region the caller owns.
pub unsafe fn commit(start: usize, len: usize) {
    // SAFETY: forwarded to the caller.
    let rc = unsafe {
        mm::mprotect(
            start as *mut c_void,
            len,
            MprotectFlags::READ | MprotectFlags::WRITE,
        )
    };
    assert!(
        rc.is_ok(),
        "mprotect(PROT_READ|PROT_WRITE) failed for VA commit"
    );
}

/// Makes `[start, start + len)` inaccessible (stack guard pages).
///
/// # Safety
/// The caller must own the range, and nothing may access it afterwards.
pub unsafe fn protect_none(start: *mut u8, len: usize) -> io::Result<()> {
    // SAFETY: forwarded to the caller.
    unsafe { mm::mprotect(start.cast::<c_void>(), len, MprotectFlags::empty()) }
        .map_err(io::Error::from)
}

/// Lets the OS reclaim the pages behind `[start, start + len)` lazily, keeping
/// the mapping. Unlike [`release_pages`] this needs no [`reclaim_pages`] before
/// reuse: Darwin uses `MADV_FREE`, Linux `MADV_DONTNEED`.
///
/// # Safety
/// The caller must own the mapped range and no longer need its contents: it
/// may read back as zeroes.
pub unsafe fn scavenge_pages(start: *mut u8, len: usize) {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    // SAFETY: forwarded to the caller.
    let _ = unsafe { mm::madvise(start.cast::<c_void>(), len, mm::Advice::LinuxDontNeed) };
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    // SAFETY: forwarded to the caller.
    let _ = unsafe { darwin::madvise(start.cast::<c_void>(), len, darwin::MADV_FREE) };
    #[cfg(not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios"
    )))]
    let _ = (start, len);
}

/// Returns the physical pages behind `[start, start + len)` to the OS while
/// keeping the mapping. Linux zero-fills them on next touch (`MADV_DONTNEED`);
/// Darwin uses `MADV_FREE_REUSABLE`, because its `MADV_DONTNEED` leaves pages
/// in `phys_footprint`. Call [`reclaim_pages`] before writing the range again.
///
/// # Safety
/// The caller must own the mapped range and no longer need its contents.
pub unsafe fn release_pages(start: usize, len: usize) {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let advice = mm::Advice::LinuxDontNeed;
    #[cfg(not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios"
    )))]
    let advice = mm::Advice::DontNeed;
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    // SAFETY: forwarded to the caller.
    let _ = unsafe { mm::madvise(start as *mut c_void, len, advice) };
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    // SAFETY: forwarded to the caller.
    let _ = unsafe { darwin::madvise(start as *mut c_void, len, darwin::MADV_FREE_REUSABLE) };
}

/// Undoes [`release_pages`] before the range is written again, so Darwin's
/// physical-footprint ledger stays accurate. No-op elsewhere.
///
/// # Safety
/// The caller must own the mapped range.
pub unsafe fn reclaim_pages(start: usize, len: usize) {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    // SAFETY: forwarded to the caller.
    let _ = unsafe { darwin::madvise(start as *mut c_void, len, darwin::MADV_FREE_REUSE) };
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    let _ = (start, len);
}

/// Unmaps a region returned by [`map_rw`] or [`reserve`].
///
/// # Safety
/// `ptr[..len]` must be a whole mapping this module returned, with no live references into it.
pub unsafe fn unmap(ptr: *mut u8, len: usize) {
    // SAFETY: forwarded to the caller.
    let _ = unsafe { mm::munmap(ptr.cast::<c_void>(), len) };
}

/// The Darwin-only advice values `rustix` does not model.
#[cfg(any(target_os = "macos", target_os = "ios"))]
mod darwin {
    use std::ffi::{c_int, c_void};

    pub(super) const MADV_FREE: c_int = 5;
    pub(super) const MADV_FREE_REUSABLE: c_int = 7;
    pub(super) const MADV_FREE_REUSE: c_int = 8;

    unsafe extern "C" {
        pub(super) fn madvise(addr: *mut c_void, len: usize, advice: c_int) -> c_int;
    }
}
