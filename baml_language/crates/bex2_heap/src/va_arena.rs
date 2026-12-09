//! Contiguous OS virtual address reservation (`PROT_NONE` until committed)
//! with lazy page commit and physical-page release (`madvise` / `VirtualAlloc`).
//!
//! All three regions of the `GenImmix` heap (Nursery, Old-Gen Immix, LOS) live
//! inside one contiguous virtual range aligned to 64 KiB, with region boundaries
//! aligned to `8 MiB` (`16 KiB_page * 512`) so Nursery, Old-Gen, and LOS never
//! share a card-table OS page.

use std::alloc::{Layout, handle_alloc_error};

use crate::space::os_page_size;

/// Alignment of the heap base address (64 KiB: multiple of 32 KiB Immix block
/// size and all host OS page sizes up to 64 KiB).
pub const HEAP_BASE_ALIGN: usize = 64 * 1024;

/// Region boundary alignment (8 MiB = 16 KiB macOS page × 512B card size) so
/// Nursery, Old-Gen, and LOS never share a card-table OS page.
pub const REGION_ALIGN: usize = 8 * 1024 * 1024;

/// A contiguous virtual address reservation backed by `mmap(PROT_NONE)` on Unix
/// (or `VirtualAlloc(MEM_RESERVE)` on Windows) — 0 bytes of physical RSS until
/// subranges are committed via [`Self::commit`].
pub struct VaReservation {
    /// Raw pointer returned by OS reservation (passed to `munmap`/`VirtualFree`).
    raw_ptr: *mut u8,
    /// Total reserved length passed to OS.
    raw_len: usize,
    /// Aligned usable start address within `[raw_ptr, raw_ptr + raw_len)`.
    pub base: usize,
    /// Usable byte length from `base`.
    pub len: usize,
}

unsafe impl Send for VaReservation {}
unsafe impl Sync for VaReservation {}

impl VaReservation {
    /// Reserves `len` bytes of virtual address space with usable `base` aligned
    /// to `align` (power of two >= OS page size). Zero physical RAM is committed.
    pub fn reserve(len: usize, align: usize) -> Self {
        let page = os_page_size();
        let align = align.max(page);
        debug_assert!(align.is_power_of_two());
        let aligned_len = (len + page - 1) & !(page - 1);
        // Over-reserve by `align` so we can always align `base` inside the mapping.
        let raw_len = aligned_len
            .checked_add(align)
            .expect("VA reservation size overflow");

        #[cfg(unix)]
        {
            unsafe extern "C" {
                fn mmap(
                    addr: *mut std::ffi::c_void,
                    len: usize,
                    prot: std::ffi::c_int,
                    flags: std::ffi::c_int,
                    fd: std::ffi::c_int,
                    offset: i64,
                ) -> *mut std::ffi::c_void;
            }
            const PROT_NONE: std::ffi::c_int = 0x00;
            #[cfg(any(
                target_os = "macos",
                target_os = "ios",
                target_os = "freebsd",
                target_os = "netbsd",
                target_os = "openbsd",
                target_os = "dragonfly"
            ))]
            const FLAGS: std::ffi::c_int = 0x0002 | 0x1000; // MAP_PRIVATE | MAP_ANON
            #[cfg(any(target_os = "linux", target_os = "android"))]
            const FLAGS: std::ffi::c_int = 0x0002 | 0x0020 | 0x4000; // MAP_PRIVATE | MAP_ANON | MAP_NORESERVE

            let ptr = unsafe { mmap(std::ptr::null_mut(), raw_len, PROT_NONE, FLAGS, -1, 0) };
            if ptr == usize::MAX as *mut std::ffi::c_void || ptr.is_null() {
                let layout =
                    Layout::from_size_align(raw_len.min(isize::MAX as usize), page).unwrap();
                handle_alloc_error(layout);
            }
            let raw_addr = ptr as usize;
            let base = (raw_addr + align - 1) & !(align - 1);
            debug_assert!(base + aligned_len <= raw_addr + raw_len);
            Self {
                raw_ptr: ptr.cast::<u8>(),
                raw_len,
                base,
                len: aligned_len,
            }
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
            const MEM_RESERVE: u32 = 0x0000_2000;
            const PAGE_NOACCESS: u32 = 0x01;
            let ptr =
                unsafe { VirtualAlloc(std::ptr::null_mut(), raw_len, MEM_RESERVE, PAGE_NOACCESS) };
            if ptr.is_null() {
                let layout =
                    Layout::from_size_align(raw_len.min(isize::MAX as usize), page).unwrap();
                handle_alloc_error(layout);
            }
            let raw_addr = ptr as usize;
            let base = (raw_addr + align - 1) & !(align - 1);
            Self {
                raw_ptr: ptr.cast::<u8>(),
                raw_len,
                base,
                len: aligned_len,
            }
        }

        #[cfg(not(any(unix, windows)))]
        {
            let layout = Layout::from_size_align(aligned_len, align).expect("valid VA layout");
            let ptr = unsafe { std::alloc::alloc_zeroed(layout) };
            if ptr.is_null() {
                handle_alloc_error(layout);
            }
            Self {
                raw_ptr: ptr,
                raw_len: aligned_len,
                base: ptr as usize,
                len: aligned_len,
            }
        }
    }

    /// Commits read/write physical backing for `[addr, addr + len)` (expanded
    /// to OS page boundaries within this reservation).
    pub fn commit(&self, addr: usize, len: usize) {
        if len == 0 {
            return;
        }
        let page = os_page_size();
        let start = addr & !(page - 1);
        let end = (addr + len + page - 1) & !(page - 1);
        debug_assert!(start >= self.base && end <= self.base + self.len);
        let commit_len = end - start;

        #[cfg(unix)]
        {
            unsafe extern "C" {
                fn mprotect(
                    addr: *mut std::ffi::c_void,
                    len: usize,
                    prot: std::ffi::c_int,
                ) -> std::ffi::c_int;
            }
            const PROT_RW: std::ffi::c_int = 0x01 | 0x02;
            let rc = unsafe { mprotect(start as *mut std::ffi::c_void, commit_len, PROT_RW) };
            assert_eq!(rc, 0, "mprotect(PROT_READ|PROT_WRITE) failed for VA commit");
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
            const MEM_COMMIT: u32 = 0x0000_1000;
            const PAGE_READWRITE: u32 = 0x04;
            let ptr = unsafe {
                VirtualAlloc(
                    start as *mut std::ffi::c_void,
                    commit_len,
                    MEM_COMMIT,
                    PAGE_READWRITE,
                )
            };
            assert!(!ptr.is_null(), "VirtualAlloc(MEM_COMMIT) failed");
        }
    }

    /// Releases physical RAM backing `[addr, addr + len)` back to the OS while
    /// keeping the virtual address range reserved and mapped.
    pub fn release_physical_pages(&self, addr: usize, len: usize) {
        if len == 0 {
            return;
        }
        let page = os_page_size();
        let start = (addr + page - 1) & !(page - 1);
        let end = (addr + len) & !(page - 1);
        if start >= end {
            return;
        }
        let rel_len = end - start;
        debug_assert!(start >= self.base && end <= self.base + self.len);

        #[cfg(unix)]
        {
            unsafe extern "C" {
                fn madvise(
                    addr: *mut std::ffi::c_void,
                    len: usize,
                    advice: std::ffi::c_int,
                ) -> std::ffi::c_int;
            }
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            const RELEASE_ADVICE: std::ffi::c_int = 7; // MADV_FREE_REUSABLE
            #[cfg(not(any(target_os = "macos", target_os = "ios")))]
            const RELEASE_ADVICE: std::ffi::c_int = 4; // MADV_DONTNEED
            unsafe {
                let _ = madvise(start as *mut std::ffi::c_void, rel_len, RELEASE_ADVICE);
            }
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
                    start as *mut std::ffi::c_void,
                    rel_len,
                    MEM_RESET,
                    PAGE_READWRITE,
                );
            }
        }
    }

    /// Reclaims previously released (`MADV_FREE_REUSABLE`) pages on Darwin
    /// before writing to them again so `phys_footprint` stays accurate.
    pub fn reclaim_physical_pages(&self, addr: usize, len: usize) {
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        {
            unsafe extern "C" {
                fn madvise(
                    addr: *mut std::ffi::c_void,
                    len: usize,
                    advice: std::ffi::c_int,
                ) -> std::ffi::c_int;
            }
            const MADV_FREE_REUSE: std::ffi::c_int = 8;
            if len == 0 {
                return;
            }
            let page = os_page_size();
            let start = (addr + page - 1) & !(page - 1);
            let end = (addr + len) & !(page - 1);
            if start >= end {
                return;
            }
            unsafe {
                let _ = madvise(start as *mut std::ffi::c_void, end - start, MADV_FREE_REUSE);
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "ios")))]
        {
            let _ = (addr, len);
        }
    }
}

impl Drop for VaReservation {
    fn drop(&mut self) {
        if self.raw_ptr.is_null() || self.raw_len == 0 {
            return;
        }
        #[cfg(unix)]
        {
            unsafe extern "C" {
                fn munmap(addr: *mut std::ffi::c_void, len: usize) -> std::ffi::c_int;
            }
            unsafe {
                let _ = munmap(self.raw_ptr.cast::<std::ffi::c_void>(), self.raw_len);
            }
        }
        #[cfg(windows)]
        {
            unsafe extern "system" {
                fn VirtualFree(
                    lp_address: *mut std::ffi::c_void,
                    dw_size: usize,
                    dw_free_type: u32,
                ) -> std::ffi::c_int;
            }
            const MEM_RELEASE: u32 = 0x0000_8000;
            unsafe {
                let _ = VirtualFree(self.raw_ptr.cast::<std::ffi::c_void>(), 0, MEM_RELEASE);
            }
        }
        #[cfg(not(any(unix, windows)))]
        {
            let layout = Layout::from_size_align(self.raw_len, HEAP_BASE_ALIGN).unwrap();
            unsafe { std::alloc::dealloc(self.raw_ptr, layout) };
        }
    }
}

/// Partitioned contiguous virtual memory layout for a `GenImmix` [`crate::Heap`].
///
/// Layout: `[nursery_base .. old_base | old_base .. large_object_base | large_object_base .. end]`.
/// All boundaries are multiples of [`REGION_ALIGN`] (8 MiB).
pub struct HeapVaLayout {
    pub va: VaReservation,
    pub nursery_base: usize,
    pub nursery_end: usize,
    pub old_base: usize,
    pub old_end: usize,
    pub large_object_base: usize,
    pub large_object_end: usize,
}

impl HeapVaLayout {
    /// Reserves a contiguous VA arena sized appropriately for `initial_size`:
    /// - Compact test heaps (`initial_size < 1 MiB`): `128 MiB` total VA
    ///   (`16 MiB` Nursery + `64 MiB` Old-Gen + `48 MiB` LOS).
    /// - Standard production heaps (`initial_size >= 1 MiB`): `16 GiB + 128 MiB`
    ///   (`128 MiB` Nursery + `12 GiB` Old-Gen + `4 GiB` LOS).
    pub fn new(initial_size: usize) -> Self {
        let (nursery_va, old_va, large_object_va) = if initial_size < 1024 * 1024 {
            (16 * 1024 * 1024, 64 * 1024 * 1024, 48 * 1024 * 1024)
        } else {
            (
                128 * 1024 * 1024,
                12usize * 1024 * 1024 * 1024,
                4usize * 1024 * 1024 * 1024,
            )
        };
        let total = nursery_va + old_va + large_object_va;
        let va = VaReservation::reserve(total, HEAP_BASE_ALIGN);
        let nursery_base = va.base;
        let nursery_end = nursery_base + nursery_va;
        let old_base = nursery_end;
        let old_end = old_base + old_va;
        let large_object_base = old_end;
        let large_object_end = large_object_base + large_object_va;
        Self {
            va,
            nursery_base,
            nursery_end,
            old_base,
            old_end,
            large_object_base,
            large_object_end,
        }
    }

    #[inline]
    pub fn heap_base(&self) -> usize {
        self.va.base
    }

    #[inline]
    pub fn heap_end(&self) -> usize {
        self.large_object_end
    }

    #[inline]
    pub fn total_len(&self) -> usize {
        self.large_object_end - self.va.base
    }

    #[inline]
    pub fn contains(&self, addr: usize) -> bool {
        addr >= self.va.base && addr < self.large_object_end
    }

    #[inline]
    pub fn in_nursery(&self, addr: usize) -> bool {
        addr >= self.nursery_base && addr < self.nursery_end
    }

    #[inline]
    pub fn in_old(&self, addr: usize) -> bool {
        addr >= self.old_base && addr < self.old_end
    }

    #[inline]
    pub fn in_large_object_space(&self, addr: usize) -> bool {
        addr >= self.large_object_base && addr < self.large_object_end
    }
}
