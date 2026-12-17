//! Contiguous semi-space allocation with OS physical-page release on flip
//! (`madvise(MADV_DONTNEED)` on Unix, `VirtualAlloc(..., MEM_RESET)` on Windows)
//! and bounded 1 MiB sizing above 32 MiB.

use std::{
    alloc::{Layout, alloc, dealloc, handle_alloc_error},
    sync::OnceLock,
};

use crate::layout::{VALUE_ALIGN, checked_align_up_16};

/// Threshold (32 MiB) above which semi-space sizing switches from power-of-two
/// geometric steps to 1 MiB linear increments.
pub const LINEAR_GROWTH_THRESHOLD: usize = 32 * 1024 * 1024;

/// 1 MiB increment used for semi-space sizing above [`LINEAR_GROWTH_THRESHOLD`].
pub const ONE_MIB: usize = 1024 * 1024;

/// Returns the host OS virtual memory page size in bytes (cached once).
#[inline]
pub fn os_page_size() -> usize {
    static PAGE_SIZE: OnceLock<usize> = OnceLock::new();
    *PAGE_SIZE.get_or_init(detect_os_page_size)
}

#[cfg(unix)]
fn detect_os_page_size() -> usize {
    let raw = crate::os_vm::page_size();
    if raw.is_power_of_two() && raw >= 4096 {
        raw
    } else {
        4096
    }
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

/// Computes the next target semi-space size:
/// - Below 32 MiB: power-of-two geometric steps (at least [`VALUE_ALIGN`]).
/// - Above 32 MiB: rounded up to 1 MiB increments to avoid multi-hundred-MiB jumps.
#[inline]
pub fn next_space_size_for(target: usize) -> usize {
    let clamped = target.max(VALUE_ALIGN);
    if clamped <= LINEAR_GROWTH_THRESHOLD {
        clamped
            .checked_next_power_of_two()
            .unwrap_or(usize::MAX & !(VALUE_ALIGN - 1))
    } else {
        clamped
            .checked_add(ONE_MIB - 1)
            .map_or(usize::MAX & !(ONE_MIB - 1), |sum| sum & !(ONE_MIB - 1))
    }
}

/// A contiguous semi-space backed directly by OS virtual memory (`mmap`/`munmap`
/// on Unix for spaces >= 1 OS page) so retired spaces return physical RAM to the
/// OS immediately instead of lingering in `malloc`'s large-block cache.
pub struct Space {
    pub start: *mut u8,
    pub size: usize,
    align: usize,
    #[cfg(unix)]
    mapped_len: usize,
}

unsafe impl Send for Space {}
unsafe impl Sync for Space {}

impl Space {
    /// Allocates a new semi-space of at least `size` bytes (rounded up to 16).
    pub fn new(size: usize) -> Self {
        let aligned =
            checked_align_up_16(size.max(VALUE_ALIGN)).expect("semi-space allocation overflow");
        let page = os_page_size();
        #[cfg(unix)]
        if aligned >= page && page.is_power_of_two() {
            let mapped_len = aligned
                .checked_add(page - 1)
                .map(|v| v & !(page - 1))
                .expect("semi-space mmap size overflow");

            let Ok(ptr) = crate::os_vm::map_rw(mapped_len, false) else {
                let layout = Layout::from_size_align(mapped_len, page.max(VALUE_ALIGN))
                    .expect("valid space layout");
                handle_alloc_error(layout);
            };
            return Self {
                start: ptr,
                size: aligned,
                align: page.max(VALUE_ALIGN),
                mapped_len,
            };
        }

        let align = if aligned >= page && page.is_power_of_two() {
            page.max(VALUE_ALIGN)
        } else {
            VALUE_ALIGN
        };
        let layout = Layout::from_size_align(aligned, align).expect("valid space layout");
        let start = unsafe { alloc(layout) };
        if start.is_null() {
            handle_alloc_error(layout);
        }
        Self {
            start,
            size: aligned,
            align,
            #[cfg(unix)]
            mapped_len: 0,
        }
    }

    /// Exclusive end address of this space.
    #[inline]
    pub fn limit(&self) -> *mut u8 {
        unsafe { self.start.add(self.size) }
    }

    /// Returns `true` if `addr` lies within `[start, start + size)`.
    #[inline]
    pub fn contains(&self, addr: usize) -> bool {
        let start = self.start as usize;
        addr >= start && addr < start + self.size
    }

    /// Advises the OS that physical RAM backing this inactive (`spare`) semi-space
    /// is no longer needed, releasing resident pages without unmapping virtual address
    /// space (`madvise(MADV_DONTNEED)` on Unix; `VirtualAlloc(..., MEM_RESET)` on Windows).
    ///
    /// Only advises the page-aligned interior subrange strictly contained within
    /// `[self.start, self.start + self.size)`.
    pub fn release_physical_pages(&self) {
        if self.start.is_null() || self.size == 0 {
            return;
        }
        let page = os_page_size();
        let start_addr = self.start as usize;
        let end_addr = start_addr + self.size;
        let aligned_start = (start_addr + (page - 1)) & !(page - 1);
        let aligned_end = end_addr & !(page - 1);
        if aligned_start >= aligned_end {
            return;
        }
        let len = aligned_end - aligned_start;
        #[cfg(not(any(unix, windows)))]
        let _ = len;

        #[cfg(unix)]
        // SAFETY: the page-aligned interior of this spare space, which holds no live objects.
        unsafe {
            crate::os_vm::release_pages(aligned_start, len);
        }

        #[cfg(windows)]
        {
            unsafe extern "system" {
                fn VirtualAlloc(
                    lp_address: *mut std::ffi::c_void,
                    dw_size: usize,
                    fl_allocation_type: u32,
                    fl_protect: u32,
                ) -> *mut std::ffi::c_void;
            }
            const MEM_RESET: u32 = 0x0008_0000;
            const PAGE_READWRITE: u32 = 0x04;
            unsafe {
                let _ = VirtualAlloc(
                    aligned_start as *mut std::ffi::c_void,
                    len,
                    MEM_RESET,
                    PAGE_READWRITE,
                );
            }
        }
    }

    /// Reclaims a previously released (`MADV_FREE_REUSABLE`) spare space before
    /// writing into it again so Darwin's physical-footprint ledger stays accurate.
    pub fn reclaim_for_reuse(&self) {
        #[cfg(unix)]
        {
            if self.start.is_null() || self.size == 0 {
                return;
            }
            let page = os_page_size();
            let start_addr = self.start as usize;
            let end_addr = start_addr + self.size;
            let aligned_start = (start_addr + (page - 1)) & !(page - 1);
            let aligned_end = end_addr & !(page - 1);
            if aligned_start >= aligned_end {
                return;
            }
            // SAFETY: the page-aligned interior of this space, which it owns.
            unsafe { crate::os_vm::reclaim_pages(aligned_start, aligned_end - aligned_start) };
        }
    }
}

impl Drop for Space {
    fn drop(&mut self) {
        if !self.start.is_null() && self.size > 0 {
            #[cfg(unix)]
            if self.mapped_len > 0 {
                // SAFETY: `start[..mapped_len]` is this space's own mapping.
                unsafe { crate::os_vm::unmap(self.start, self.mapped_len) };
                return;
            }
            let layout =
                Layout::from_size_align(self.size, self.align).expect("valid space layout");
            unsafe { dealloc(self.start, layout) };
        }
    }
}
