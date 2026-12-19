//! Contiguous OS virtual address reservation (`PROT_NONE` until committed)
//! with lazy page commit and physical-page release (`madvise` / `VirtualAlloc`),
//! plus zero-cost platform backing abstractions ([`HeapVaLayout`],
//! [`OldGenBacking`], [`LosBacking`]) so the rest of `bex2_heap` has no
//! `#[cfg(target_family = "wasm")]` branching.
//!
//! - On native targets, Nursery, Old-Gen Immix, and LOS live inside one
//!   contiguous virtual range aligned to 64 KiB, with region boundaries aligned
//!   to 8 MiB (`16 KiB_page * 512`) so they never share a card-table OS page.
//! - On wasm32 there is no virtual memory (`PROT_NONE`). Rather than eagerly
//!   calling `memory.grow` for the entire 256 MiB maximum budget at startup,
//!   wasm starts with a small Nursery (2–4 MiB) and grows Old-Gen Immix chunks
//!   (1 MiB) and LOS extents on demand up to [`max_heap_bytes`], reusing
//!   released regions through [`GrowOnlyRegions`].

use std::sync::atomic::{AtomicUsize, Ordering};

use crate::{
    addr::{AddrRange, HeapAddr, HeapRegion},
    space::os_page_size,
};

/// Alignment of the heap base address (64 KiB: multiple of 32 KiB Immix block
/// size and all host OS page sizes up to 64 KiB).
pub const HEAP_BASE_ALIGN: usize = 64 * 1024;

/// Region boundary alignment (8 MiB = 16 KiB macOS page × 512B card size) so
/// Nursery, Old-Gen, and LOS never share a card-table OS page.
pub const REGION_ALIGN: usize = 8 * 1024 * 1024;

/// Byte size of a wasm linear-memory page.
pub const WASM_PAGE_SIZE: usize = 64 * 1024;

/// Default maximum heap budget on wasm32 (64 MiB). Sized to fit comfortably
/// inside the smallest Cloudflare Workers isolate (128 MiB total, shared with
/// V8, compiled Wasm code, Rust stack/dlmalloc, and request buffers). Memory
/// starts with a 1 MiB Nursery and grows Old-Gen Immix chunks (512 KiB–1 MiB)
/// and LOS extents on demand up to [`max_heap_bytes`], reusing released regions
/// through [`GrowOnlyRegions`]. Callers needing more can pass `maxHeapBytes`.
pub const DEFAULT_WASM_MAX_HEAP_BYTES: usize = 64 * 1024 * 1024;

/// Smallest accepted heap budget for native region-aligned splits (32 MiB).
pub const MIN_MAX_HEAP_BYTES: usize = 4 * REGION_ALIGN;

/// Smallest accepted heap budget on wasm32 (4 MiB).
///
/// On wasm32 the Nursery starts at 2 MiB and Old-Gen / LOS grow on demand,
/// so budgets as small as 4 MiB are enforced directly without clamping to 32 MiB.
pub const WASM_MIN_MAX_HEAP_BYTES: usize = 4 * 1024 * 1024;

static MAX_HEAP_BYTES: AtomicUsize = AtomicUsize::new(DEFAULT_WASM_MAX_HEAP_BYTES);

/// Sets the maximum heap budget on wasm32 for heaps created afterwards.
/// Native heaps ignore it.
pub fn set_max_heap_bytes(bytes: usize) {
    MAX_HEAP_BYTES.store(bytes, Ordering::Relaxed);
}

/// The bound set by [`set_max_heap_bytes`], or [`DEFAULT_WASM_MAX_HEAP_BYTES`].
pub fn max_heap_bytes() -> usize {
    MAX_HEAP_BYTES.load(Ordering::Relaxed)
}

/// Panics because `space` cannot hold another allocation. The message starts
/// with `out of memory:`, which embeddings match on to report the failure as
/// an exhausted heap rather than a runtime bug.
#[cold]
#[inline(never)]
pub fn heap_exhausted(space: &str, detail: core::fmt::Arguments<'_>) -> ! {
    heap_exhausted_with_limit(space, detail, platform::default_limit_bytes())
}

/// Like [`heap_exhausted`], reporting the explicit `limit_bytes` enforced by
/// the heap that rejected the allocation (if any).
#[cold]
#[inline(never)]
pub fn heap_exhausted_with_limit(
    space: &str,
    detail: core::fmt::Arguments<'_>,
    limit_bytes: Option<usize>,
) -> ! {
    match limit_bytes {
        Some(limit) => {
            panic!("out of memory: the {space} is full ({detail}); the heap limit is {limit} bytes")
        }
        None => panic!("out of memory: the {space} is full ({detail})"),
    }
}

/// Splits a total heap budget into `(nursery, old, large_object)` region sizes
/// (used for sizing policies and tests).
pub const fn split_heap_budget(max_total: usize) -> (usize, usize, usize) {
    let total = if max_total < 4 * REGION_ALIGN {
        4 * REGION_ALIGN
    } else {
        max_total & !(REGION_ALIGN - 1)
    };
    let pair = 2 * REGION_ALIGN;
    let mut nursery = (total / 8) & !(pair - 1);
    if nursery < pair {
        nursery = pair;
    }
    if nursery > 8 * REGION_ALIGN {
        nursery = 8 * REGION_ALIGN;
    }
    let mut large_object = (total / 4) & !(REGION_ALIGN - 1);
    if large_object < REGION_ALIGN {
        large_object = REGION_ALIGN;
    }
    (nursery, total - nursery - large_object, large_object)
}

// ============================================================================
// GrowOnlyRegions (target-independent free list for wasm linear memory)
// ============================================================================

/// Regions of linear memory that have been grown and later released. Wasm
/// memory never shrinks, so released regions are kept here, coalesced, and
/// split on reuse so callers own only the exact bytes they requested.
#[derive(Default)]
pub struct GrowOnlyRegions {
    /// Sorted, non-overlapping `(start, len)` of released regions.
    free: Vec<(usize, usize)>,
}

impl GrowOnlyRegions {
    pub const fn new() -> Self {
        Self { free: Vec::new() }
    }

    /// Returns `(raw_start, raw_len, base, reused)` for a region holding `len`
    /// bytes at `base`, which is aligned to `align`. Reuses a released region if
    /// one fits (returning any unused prefix/tail to the free list), otherwise
    /// calls `grow(pages)`.
    pub fn take(
        &mut self,
        len: usize,
        align: usize,
        grow: impl FnOnce(usize) -> Option<usize>,
    ) -> Option<(usize, usize, usize, bool)> {
        debug_assert!(align.is_power_of_two());
        let fits = |&(start, raw_len): &(usize, usize)| {
            let base = start.checked_add(align - 1)? & !(align - 1);
            (base.checked_add(len)? <= start.checked_add(raw_len)?).then_some(base)
        };
        if let Some(i) = self.free.iter().position(|r| fits(r).is_some()) {
            let (start, raw_len) = self.free.remove(i);
            let base = fits(&(start, raw_len))?;
            let end = base + len;
            let raw_end = start + raw_len;
            if base > start {
                self.give_back(start, base - start);
            }
            if raw_end > end {
                self.give_back(end, raw_end - end);
            }
            return Some((base, len, base, true));
        }
        let slack = if align > WASM_PAGE_SIZE { align } else { 0 };
        let bytes =
            len.checked_add(slack)?.checked_add(WASM_PAGE_SIZE - 1)? & !(WASM_PAGE_SIZE - 1);
        let start = grow(bytes / WASM_PAGE_SIZE)?;
        let base = start.checked_add(align - 1)? & !(align - 1);
        let end = base.checked_add(len)?;
        let raw_end = start.checked_add(bytes)?;
        if end > raw_end {
            return None;
        }
        if base > start {
            self.give_back(start, base - start);
        }
        if raw_end > end {
            self.give_back(end, raw_end - end);
        }
        Some((base, len, base, false))
    }

    /// Returns a region obtained from [`Self::take`] for reuse, coalescing
    /// adjacent free regions.
    pub fn give_back(&mut self, start: usize, raw_len: usize) {
        if raw_len == 0 {
            return;
        }
        let idx = self.free.partition_point(|&(s, _)| s < start);
        self.free.insert(idx, (start, raw_len));
        if idx + 1 < self.free.len() {
            let (s, l) = self.free[idx];
            let (ns, nl) = self.free[idx + 1];
            if s.checked_add(l) == Some(ns) {
                self.free[idx].1 += nl;
                self.free.remove(idx + 1);
            }
        }
        if idx > 0 {
            let (ps, pl) = self.free[idx - 1];
            let (s, l) = self.free[idx];
            if ps.checked_add(pl) == Some(s) {
                self.free[idx - 1].1 += l;
                self.free.remove(idx);
            }
        }
    }
}

// ============================================================================
// OS Virtual Memory / Linear Memory Syscall Isolation
// ============================================================================

#[cfg(unix)]
mod os {
    pub(super) fn try_reserve(
        aligned_len: usize,
        align: usize,
        _page: usize,
    ) -> Option<(*mut u8, usize, usize, usize)> {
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

        let raw_len = aligned_len.checked_add(align)?;
        let ptr = unsafe { mmap(std::ptr::null_mut(), raw_len, PROT_NONE, FLAGS, -1, 0) };
        if ptr == usize::MAX as *mut std::ffi::c_void || ptr.is_null() {
            return None;
        }
        let raw_addr = ptr as usize;
        let base = (raw_addr + align - 1) & !(align - 1);
        debug_assert!(base + aligned_len <= raw_addr + raw_len);
        Some((ptr.cast::<u8>(), raw_len, base, aligned_len))
    }

    pub(super) fn commit(start: usize, commit_len: usize) {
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

    pub(super) fn release_physical_pages(start: usize, rel_len: usize) {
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

    pub(super) fn reclaim_physical_pages(start: usize, len: usize) {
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
            unsafe {
                let _ = madvise(start as *mut std::ffi::c_void, len, MADV_FREE_REUSE);
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "ios")))]
        let _ = (start, len);
    }

    pub(super) fn drop_reservation(raw_ptr: *mut u8, raw_len: usize) {
        unsafe extern "C" {
            fn munmap(addr: *mut std::ffi::c_void, len: usize) -> std::ffi::c_int;
        }
        unsafe {
            let _ = munmap(raw_ptr.cast::<std::ffi::c_void>(), raw_len);
        }
    }

    pub(super) const ASSERT_RELEASE_IN_RANGE: bool = true;
}

#[cfg(windows)]
mod os {
    pub(super) fn try_reserve(
        aligned_len: usize,
        align: usize,
        _page: usize,
    ) -> Option<(*mut u8, usize, usize, usize)> {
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
        let raw_len = aligned_len.checked_add(align)?;
        let ptr =
            unsafe { VirtualAlloc(std::ptr::null_mut(), raw_len, MEM_RESERVE, PAGE_NOACCESS) };
        if ptr.is_null() {
            return None;
        }
        let raw_addr = ptr as usize;
        let base = (raw_addr + align - 1) & !(align - 1);
        Some((ptr.cast::<u8>(), raw_len, base, aligned_len))
    }

    pub(super) fn commit(start: usize, commit_len: usize) {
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

    pub(super) fn release_physical_pages(start: usize, rel_len: usize) {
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

    pub(super) fn reclaim_physical_pages(_start: usize, _len: usize) {}

    pub(super) fn drop_reservation(raw_ptr: *mut u8, _raw_len: usize) {
        unsafe extern "system" {
            fn VirtualFree(
                lp_address: *mut std::ffi::c_void,
                dw_size: usize,
                dw_free_type: u32,
            ) -> std::ffi::c_int;
        }
        const MEM_RELEASE: u32 = 0x0000_8000;
        unsafe {
            let _ = VirtualFree(raw_ptr.cast::<std::ffi::c_void>(), 0, MEM_RELEASE);
        }
    }

    pub(super) const ASSERT_RELEASE_IN_RANGE: bool = true;
}

#[cfg(target_family = "wasm")]
mod os {
    use std::sync::Mutex;

    use super::{GrowOnlyRegions, WASM_PAGE_SIZE};

    static REGIONS: Mutex<GrowOnlyRegions> = Mutex::new(GrowOnlyRegions::new());

    fn grow(pages: usize) -> Option<usize> {
        let previous = core::arch::wasm32::memory_grow(0, pages);
        if previous == usize::MAX {
            return None;
        }
        previous.checked_mul(WASM_PAGE_SIZE)
    }

    pub(super) fn try_reserve(
        aligned_len: usize,
        align: usize,
        _page: usize,
    ) -> Option<(*mut u8, usize, usize, usize)> {
        let mut regions = REGIONS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (raw_addr, raw_len, base, reused) = regions.take(aligned_len, align, grow)?;
        drop(regions);
        if reused {
            // SAFETY: `[base, base + aligned_len)` is inside a region of linear
            // memory that this module grew and that no reservation owns.
            unsafe { std::ptr::write_bytes(base as *mut u8, 0, aligned_len) };
        }
        let usable_len = aligned_len;
        Some((raw_addr as *mut u8, raw_len, base, usable_len))
    }

    pub(super) fn commit(_start: usize, _commit_len: usize) {}

    pub(super) fn release_physical_pages(_start: usize, _rel_len: usize) {}

    pub(super) fn reclaim_physical_pages(_start: usize, _len: usize) {}

    pub(super) fn drop_reservation(raw_ptr: *mut u8, raw_len: usize) {
        REGIONS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .give_back(raw_ptr as usize, raw_len);
    }

    pub(super) const ASSERT_RELEASE_IN_RANGE: bool = false;
}

#[cfg(not(any(unix, windows, target_family = "wasm")))]
mod os {
    use std::alloc::Layout;

    use super::HEAP_BASE_ALIGN;

    pub(super) fn try_reserve(
        aligned_len: usize,
        align: usize,
        _page: usize,
    ) -> Option<(*mut u8, usize, usize, usize)> {
        let layout = Layout::from_size_align(aligned_len, align).ok()?;
        let ptr = unsafe { std::alloc::alloc_zeroed(layout) };
        if ptr.is_null() {
            return None;
        }
        Some((ptr, aligned_len, ptr as usize, aligned_len))
    }

    pub(super) fn commit(_start: usize, _commit_len: usize) {}

    pub(super) fn release_physical_pages(_start: usize, _rel_len: usize) {}

    pub(super) fn reclaim_physical_pages(_start: usize, _len: usize) {}

    pub(super) fn drop_reservation(raw_ptr: *mut u8, raw_len: usize) {
        let layout = Layout::from_size_align(raw_len, HEAP_BASE_ALIGN).unwrap();
        unsafe { std::alloc::dealloc(raw_ptr, layout) };
    }

    pub(super) const ASSERT_RELEASE_IN_RANGE: bool = true;
}

/// A contiguous virtual address reservation backed by `mmap(PROT_NONE)` on Unix
/// (or `VirtualAlloc(MEM_RESERVE)` on Windows) — 0 bytes of physical RSS until
/// subranges are committed via [`Self::commit`]. On wasm32, backed by linear
/// memory grown via `memory.grow` and recycled on drop.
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
    /// to `align` (power of two >= OS page size). Zero physical RAM is committed
    /// on native OSes; on wasm32 grows linear memory (or reuses a released region).
    pub fn reserve(len: usize, align: usize) -> Self {
        Self::try_reserve(len, align).unwrap_or_else(|| {
            heap_exhausted(
                "heap",
                format_args!("could not reserve {len} bytes (align {align})"),
            )
        })
    }

    /// Fallible variant of [`Self::reserve`] returning `None` if linear memory
    /// or OS virtual address reservation fails.
    pub fn try_reserve(len: usize, align: usize) -> Option<Self> {
        let page = os_page_size();
        let align = align.max(page);
        debug_assert!(align.is_power_of_two());
        let aligned_len = len.checked_add(page - 1)? & !(page - 1);
        let (raw_ptr, raw_len, base, usable_len) = os::try_reserve(aligned_len, align, page)?;
        Some(Self {
            raw_ptr,
            raw_len,
            base,
            len: usable_len,
        })
    }

    /// Usable half-open [`AddrRange`] covered by this reservation.
    #[inline]
    pub const fn range(&self) -> AddrRange {
        AddrRange::from_len(HeapAddr::new(self.base), self.len)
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
        os::commit(start, end - start);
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
        if os::ASSERT_RELEASE_IN_RANGE {
            debug_assert!(start >= self.base && end <= self.base + self.len);
        }
        os::release_physical_pages(start, end - start);
    }

    /// Reclaims previously released (`MADV_FREE_REUSABLE`) pages on Darwin
    /// before writing to them again so `phys_footprint` stays accurate.
    pub fn reclaim_physical_pages(&self, addr: usize, len: usize) {
        if len == 0 {
            return;
        }
        let page = os_page_size();
        let start = (addr + page - 1) & !(page - 1);
        let end = (addr + len) & !(page - 1);
        if start >= end {
            return;
        }
        os::reclaim_physical_pages(start, end - start);
    }
}

impl Drop for VaReservation {
    fn drop(&mut self) {
        if self.raw_ptr.is_null() || self.raw_len == 0 {
            return;
        }
        os::drop_reservation(self.raw_ptr, self.raw_len);
    }
}

// ============================================================================
// Zero-Cost Platform Backing Abstractions (Native Contiguous VA vs Wasm Demand-Grown)
// ============================================================================

#[cfg(not(target_family = "wasm"))]
mod platform {
    use std::collections::BTreeMap;

    use super::{HEAP_BASE_ALIGN, HeapVaLayout, VaReservation};
    use crate::{
        addr::{AddrRange, HeapAddr},
        card_table::{CARD_CLEAN, CardTable},
        heap::{EXTERNAL_BYTES_GC_THRESHOLD, OWNED_GC_THRESHOLD},
        immix::{IMMIX_BLOCK_SHIFT, IMMIX_BLOCK_SIZE},
    };

    pub(super) struct HeapBacking {
        pub(super) old: AddrRange,
        pub(super) los: AddrRange,
    }

    impl HeapBacking {
        pub(super) fn reserve(initial_size: usize) -> (VaReservation, AddrRange, Self) {
            let (nursery_va, old_va, los_va) = if initial_size < 1024 * 1024 {
                (16 * 1024 * 1024, 64 * 1024 * 1024, 48 * 1024 * 1024)
            } else {
                (
                    128 * 1024 * 1024,
                    12usize * 1024 * 1024 * 1024,
                    4usize * 1024 * 1024 * 1024,
                )
            };
            let va = VaReservation::reserve(nursery_va + old_va + los_va, HEAP_BASE_ALIGN);
            let nursery = AddrRange::from_len(HeapAddr::new(va.base), nursery_va);
            let old = AddrRange::from_len(nursery.end, old_va);
            let los = AddrRange::from_len(old.end, los_va);
            (va, nursery, Self { old, los })
        }

        #[inline]
        pub(super) const fn heap_end(&self, _nursery: AddrRange) -> HeapAddr {
            self.los.end
        }

        #[inline]
        pub(super) const fn total_len(&self, va: &VaReservation) -> usize {
            self.los.end.as_usize() - va.base
        }

        #[inline]
        pub(super) const fn contains(&self, va: &VaReservation, addr: HeapAddr) -> bool {
            addr.as_usize() >= va.base && addr.as_usize() < self.los.end.as_usize()
        }

        #[inline]
        pub(super) const fn in_old(&self, addr: HeapAddr) -> bool {
            self.old.contains(addr)
        }

        #[inline]
        pub(super) const fn in_large_object_space(&self, addr: HeapAddr) -> bool {
            self.los.contains(addr)
        }

        #[inline]
        #[allow(clippy::unused_self)]
        pub(super) const fn min_major_trigger(
            &self,
            compact: bool,
            aligned_initial: usize,
        ) -> usize {
            if compact {
                let scaled = aligned_initial * 4;
                if scaled > 64 * 1024 {
                    scaled
                } else {
                    64 * 1024
                }
            } else {
                32 * 1024 * 1024
            }
        }

        #[inline]
        pub(super) const fn owned_gc_threshold() -> usize {
            OWNED_GC_THRESHOLD
        }

        #[inline]
        #[allow(clippy::unused_self)]
        pub(super) const fn external_bytes_gc_threshold(&self) -> usize {
            EXTERNAL_BYTES_GC_THRESHOLD
        }

        #[inline]
        #[allow(clippy::unused_self)]
        pub(super) const fn external_bytes_hard_limit(&self) -> Option<usize> {
            None
        }

        #[inline]
        #[allow(clippy::unused_self)]
        pub(super) const fn has_old_gen_budget(&self) -> bool {
            true
        }

        #[inline]
        #[allow(clippy::unused_self)]
        pub(super) const fn begin_major_gc_budget(&self) -> MajorGcBudgetGuard<'_> {
            MajorGcBudgetGuard(std::marker::PhantomData)
        }
    }

    pub struct MajorGcBudgetGuard<'a>(std::marker::PhantomData<&'a ()>);

    impl MajorGcBudgetGuard<'_> {
        /// Ends the Major GC temporary budget window and enforces the strict
        /// heap cap (zero-cost no-op on native targets).
        #[inline]
        pub const fn finish(self, _cur_blocks: usize) {}
    }

    /// Zero-cost native Old-Gen Immix backing: one contiguous `[base, end)` VA slice.
    pub struct OldGenBacking {
        range: AddrRange,
    }

    impl OldGenBacking {
        pub fn new(va: &HeapVaLayout) -> Self {
            let range = va.backing.old;
            debug_assert!(range.base.is_aligned_to(IMMIX_BLOCK_SIZE));
            debug_assert!(range.end.is_aligned_to(IMMIX_BLOCK_SIZE));
            Self { range }
        }

        #[inline]
        pub const fn default_chunk_blocks(compact: bool) -> usize {
            if compact { 8 } else { 64 }
        }

        #[inline]
        pub const fn contains(&self, addr: HeapAddr) -> bool {
            self.range.contains(addr)
        }

        #[inline]
        pub const fn committed_end(&self, committed_blocks: usize) -> HeapAddr {
            self.range.base.add(committed_blocks * IMMIX_BLOCK_SIZE)
        }

        pub fn committed_ranges(&self, committed_blocks: usize) -> Vec<AddrRange> {
            let end = self.committed_end(committed_blocks);
            if end > self.range.base {
                vec![AddrRange::new(self.range.base, end)]
            } else {
                Vec::new()
            }
        }

        #[inline]
        pub const fn max_blocks(&self) -> usize {
            self.range.len() >> IMMIX_BLOCK_SHIFT
        }

        #[inline]
        pub const fn available_uncommitted_blocks(
            &self,
            _va: &HeapVaLayout,
            committed_blocks: usize,
        ) -> usize {
            self.max_blocks().saturating_sub(committed_blocks)
        }

        #[inline]
        pub fn block_index(&self, addr: HeapAddr, committed_blocks: usize) -> usize {
            debug_assert!(addr >= self.range.base && addr < self.committed_end(committed_blocks));
            addr.offset_from(self.range.base) >> IMMIX_BLOCK_SHIFT
        }

        /// Committed ranges with the index of each one's first block.
        pub fn index_ranges(&self, committed_blocks: usize) -> Vec<(AddrRange, usize)> {
            vec![(
                AddrRange::new(self.range.base, self.committed_end(committed_blocks)),
                0,
            )]
        }

        pub fn commit_chunk(
            &mut self,
            va: &HeapVaLayout,
            cards: &CardTable,
            cur_blocks: usize,
            chunk_blocks: usize,
        ) -> (HeapAddr, usize) {
            let max_blocks = self.max_blocks();
            if cur_blocks >= max_blocks {
                va.exhausted("old generation", format_args!("{max_blocks} blocks in use"));
            }
            let add = chunk_blocks.min(max_blocks - cur_blocks);
            let chunk_start = self.range.base.add(cur_blocks * IMMIX_BLOCK_SIZE);
            let chunk_len = add * IMMIX_BLOCK_SIZE;
            va.va.commit(chunk_start.as_usize(), chunk_len);
            cards.commit_for_heap_range(chunk_start.as_usize(), chunk_len, CARD_CLEAN);
            (chunk_start, add)
        }
    }

    /// Zero-cost native Large Object Space backing: bump-committed VA slice.
    pub struct LosBacking {
        range: AddrRange,
        watermark: HeapAddr,
    }

    impl LosBacking {
        pub fn new(va: &HeapVaLayout) -> Self {
            let range = va.backing.los;
            Self {
                range,
                watermark: range.base,
            }
        }

        #[inline]
        pub fn contains(
            &self,
            addr: HeapAddr,
            _has_live_entry: impl FnOnce(HeapAddr) -> bool,
        ) -> bool {
            self.range.contains(addr)
        }

        pub fn try_grow_extent(
            &mut self,
            mapped_len: usize,
            _page: usize,
            va: &HeapVaLayout,
            _free_extents: &mut BTreeMap<usize, usize>,
        ) -> Option<HeapAddr> {
            let next = self.watermark.checked_add(mapped_len)?;
            if next > self.range.end {
                return None;
            }
            let start = self.watermark;
            self.watermark = next;
            va.va.commit(start.as_usize(), mapped_len);
            Some(start)
        }

        #[inline]
        #[allow(clippy::unused_self)]
        pub fn reclaim_empty_chunks(
            &mut self,
            _va: &HeapVaLayout,
            _free_extents: &mut BTreeMap<usize, usize>,
        ) {
        }
    }

    pub(super) const fn default_limit_bytes() -> Option<usize> {
        None
    }
}

/// Computes the initial wasm32 Nursery VA reservation (2 equal semi-space
/// slots), honoring an explicit `initial_size` (per semi-space) when provided
/// and otherwise defaulting to 1 MiB (2 × 512 KiB) — or 512 KiB (2 × 256 KiB)
/// when `max_total <= 8 MiB` — so fresh isolates stay lightweight even on a
/// 128 MiB Cloudflare Workers isolate.
#[cfg(any(test, target_family = "wasm"))]
pub(crate) const fn wasm_initial_nursery_bytes(initial_size: usize, max_total: usize) -> usize {
    const MIN_NURSERY: usize = 256 * 1024; // 2 × 128 KiB
    const MAX_NURSERY: usize = 4 * 1024 * 1024; // 2 × 2 MiB
    const PAIR_PAGE: usize = 2 * WASM_PAGE_SIZE; // 128 KiB so each semi-space is 64 KiB page-aligned
    let cap = {
        let half = (max_total / 2) & !(PAIR_PAGE - 1);
        if half < MAX_NURSERY {
            half
        } else {
            MAX_NURSERY
        }
    };
    let cap = if cap < MIN_NURSERY { MIN_NURSERY } else { cap };
    let desired = if initial_size == 0 || initial_size == crate::heap::INITIAL_SPACE_SIZE {
        if max_total <= 8 * 1024 * 1024 {
            512 * 1024
        } else {
            1024 * 1024
        }
    } else {
        let doubled = initial_size.saturating_mul(2);
        let rounded = doubled.saturating_add(PAIR_PAGE - 1) & !(PAIR_PAGE - 1);
        if rounded < MIN_NURSERY {
            MIN_NURSERY
        } else {
            rounded
        }
    };
    if desired > cap { cap } else { desired }
}

#[cfg(target_family = "wasm")]
mod platform {
    use std::{
        collections::BTreeMap,
        sync::{
            Mutex,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        },
    };

    use super::{
        HEAP_BASE_ALIGN, HeapVaLayout, VaReservation, WASM_MIN_MAX_HEAP_BYTES, WASM_PAGE_SIZE,
        heap_exhausted_with_limit, max_heap_bytes, wasm_initial_nursery_bytes,
    };
    use crate::{
        addr::{AddrRange, HeapAddr},
        card_table::{CARD_CLEAN, CardTable},
        immix::{IMMIX_BLOCK_SHIFT, IMMIX_BLOCK_SIZE},
    };

    #[derive(Clone, Copy)]
    enum ChunkSpace {
        OldGen,
        Los,
    }

    pub(super) struct HeapBacking {
        max_bytes: usize,
        used_bytes: AtomicUsize,
        los_bytes: AtomicUsize,
        major_gc_active: AtomicBool,
        old_ranges: Mutex<Vec<AddrRange>>,
        los_ranges: Mutex<Vec<AddrRange>>,
    }

    pub struct MajorGcBudgetGuard<'a>(&'a HeapBacking);

    impl MajorGcBudgetGuard<'_> {
        /// Ends the Major GC temporary budget window and enforces the strict
        /// `max_bytes` heap cap after dead LOS chunks have been swept.
        #[inline]
        pub fn finish(self, cur_blocks: usize) {
            let backing = self.0;
            drop(self);
            if backing.used_bytes.load(Ordering::Relaxed) > backing.max_bytes {
                heap_exhausted_with_limit(
                    "old generation",
                    format_args!("{cur_blocks} blocks in use"),
                    Some(backing.max_bytes),
                );
            }
        }
    }

    impl Drop for MajorGcBudgetGuard<'_> {
        fn drop(&mut self) {
            self.0.major_gc_active.store(false, Ordering::Relaxed);
        }
    }

    impl HeapBacking {
        pub(super) fn reserve(initial_size: usize) -> (VaReservation, AddrRange, Self) {
            let max_bytes = max_heap_bytes().max(WASM_MIN_MAX_HEAP_BYTES);
            let nursery_va = wasm_initial_nursery_bytes(initial_size, max_bytes);
            let va = VaReservation::try_reserve(nursery_va, HEAP_BASE_ALIGN).unwrap_or_else(|| {
                heap_exhausted_with_limit(
                    "heap",
                    format_args!("could not reserve {nursery_va} bytes (align {HEAP_BASE_ALIGN})"),
                    Some(max_bytes),
                )
            });
            let nursery = AddrRange::from_len(HeapAddr::new(va.base), nursery_va);
            (
                va,
                nursery,
                Self {
                    max_bytes,
                    used_bytes: AtomicUsize::new(nursery_va),
                    los_bytes: AtomicUsize::new(0),
                    major_gc_active: AtomicBool::new(false),
                    old_ranges: Mutex::new(Vec::new()),
                    los_ranges: Mutex::new(Vec::new()),
                },
            )
        }

        #[inline]
        #[allow(clippy::unused_self)]
        pub(super) const fn heap_end(&self, nursery: AddrRange) -> HeapAddr {
            nursery.end
        }

        #[inline]
        pub(super) const fn total_len(&self, _va: &VaReservation) -> usize {
            self.max_bytes
        }

        #[inline]
        pub(super) fn remaining_bytes(&self) -> usize {
            self.max_bytes
                .saturating_sub(self.used_bytes.load(Ordering::Relaxed))
        }

        /// Budget available to Old-Gen chunk growth. During Major GC marking,
        /// promotion runs before dead LOS chunks are swept, so Old-Gen may
        /// temporarily borrow up to currently reserved `los_bytes`; the strict
        /// `max_bytes` cap is enforced immediately after `sweep_unmarked`.
        #[inline]
        pub(super) fn old_gen_remaining_bytes(&self) -> usize {
            let limit = if self.major_gc_active.load(Ordering::Relaxed) {
                self.max_bytes
                    .saturating_add(self.los_bytes.load(Ordering::Relaxed))
            } else {
                self.max_bytes
            };
            limit.saturating_sub(self.used_bytes.load(Ordering::Relaxed))
        }

        #[inline]
        pub(super) fn has_old_gen_budget(&self) -> bool {
            self.old_gen_remaining_bytes() >= WASM_PAGE_SIZE
        }

        #[inline]
        pub(super) fn begin_major_gc_budget(&self) -> MajorGcBudgetGuard<'_> {
            self.major_gc_active.store(true, Ordering::Relaxed);
            MajorGcBudgetGuard(self)
        }

        fn try_reserve_chunk(
            &self,
            space: ChunkSpace,
            bytes: usize,
            align: usize,
        ) -> Option<VaReservation> {
            let rounded = bytes.checked_add(WASM_PAGE_SIZE - 1)? & !(WASM_PAGE_SIZE - 1);
            let used = self.used_bytes.load(Ordering::Relaxed);
            let limit = if matches!(space, ChunkSpace::OldGen)
                && self.major_gc_active.load(Ordering::Relaxed)
            {
                self.max_bytes
                    .saturating_add(self.los_bytes.load(Ordering::Relaxed))
            } else {
                self.max_bytes
            };
            if used.checked_add(rounded)? > limit {
                return None;
            }
            let res = VaReservation::try_reserve(bytes, align)?;
            if used.checked_add(res.len)? > limit {
                drop(res);
                return None;
            }
            self.used_bytes.fetch_add(res.len, Ordering::Relaxed);
            if matches!(space, ChunkSpace::Los) {
                self.los_bytes.fetch_add(res.len, Ordering::Relaxed);
            }
            let ranges = match space {
                ChunkSpace::OldGen => &self.old_ranges,
                ChunkSpace::Los => &self.los_ranges,
            };
            ranges
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(res.range());
            Some(res)
        }

        fn release_chunk(&self, space: ChunkSpace, res: VaReservation) {
            let range = res.range();
            let len = res.len;
            let ranges = match space {
                ChunkSpace::OldGen => &self.old_ranges,
                ChunkSpace::Los => &self.los_ranges,
            };
            let mut guard = ranges
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(pos) = guard.iter().position(|&r| r == range) {
                guard.swap_remove(pos);
            }
            drop(guard);
            self.used_bytes.fetch_sub(len, Ordering::Relaxed);
            if matches!(space, ChunkSpace::Los) {
                self.los_bytes.fetch_sub(len, Ordering::Relaxed);
            }
            drop(res);
        }

        #[inline]
        pub(super) fn contains(&self, va: &VaReservation, addr: HeapAddr) -> bool {
            va.range().contains(addr) || self.in_old(addr) || self.in_large_object_space(addr)
        }

        #[inline]
        pub(super) fn in_old(&self, addr: HeapAddr) -> bool {
            self.old_ranges
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .iter()
                .any(|r| r.contains(addr))
        }

        #[inline]
        pub(super) fn in_large_object_space(&self, addr: HeapAddr) -> bool {
            self.los_ranges
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .iter()
                .any(|r| r.contains(addr))
        }

        #[inline]
        pub(super) fn min_major_trigger(&self, compact: bool, aligned_initial: usize) -> usize {
            if compact {
                (aligned_initial * 4).max(64 * 1024)
            } else {
                (self.max_bytes / 8).clamp(2 * 1024 * 1024, 4 * 1024 * 1024)
            }
        }

        /// Kept below Cloudflare Workers' 6-simultaneous-outbound-connection
        /// cap so a loop (or concurrent requests) that drops unread HTTP
        /// `Response` objects triggers minor GC and aborts dead host streams
        /// before exhausting the isolate's connection pool.
        #[inline]
        pub(super) const fn owned_gc_threshold() -> usize {
            4
        }

        #[inline]
        pub(super) fn external_bytes_gc_threshold(&self) -> usize {
            (self.max_bytes / 8).clamp(1024 * 1024, 4 * 1024 * 1024)
        }

        #[inline]
        #[allow(clippy::unnecessary_wraps)]
        pub(super) const fn external_bytes_hard_limit(&self) -> Option<usize> {
            Some(self.max_bytes)
        }
    }

    /// Demand-grown wasm32 Old-Gen Immix backing: list of 1 MiB `memory.grow` chunks.
    pub struct OldGenBacking {
        chunks: Vec<(VaReservation, usize)>,
        max_blocks: usize,
    }

    impl OldGenBacking {
        pub fn new(va: &HeapVaLayout) -> Self {
            Self {
                chunks: Vec::new(),
                max_blocks: va.backing.max_bytes >> IMMIX_BLOCK_SHIFT,
            }
        }

        #[inline]
        pub const fn default_chunk_blocks(compact: bool) -> usize {
            if compact { 8 } else { 32 } // 1 MiB per demand-grown wasm chunk
        }

        #[inline]
        pub fn contains(&self, addr: HeapAddr) -> bool {
            self.chunks.iter().any(|(r, _)| r.range().contains(addr))
        }

        pub fn committed_ranges(&self, _committed_blocks: usize) -> Vec<AddrRange> {
            self.chunks.iter().map(|(r, _)| r.range()).collect()
        }

        #[inline]
        pub const fn max_blocks(&self) -> usize {
            self.max_blocks
        }

        #[inline]
        #[allow(clippy::unused_self)]
        pub fn available_uncommitted_blocks(
            &self,
            va: &HeapVaLayout,
            _committed_blocks: usize,
        ) -> usize {
            let avail_pages = va.backing.old_gen_remaining_bytes() & !(WASM_PAGE_SIZE - 1);
            avail_pages >> IMMIX_BLOCK_SHIFT
        }

        #[inline]
        pub fn block_index(&self, addr: HeapAddr, _committed_blocks: usize) -> usize {
            let (r, first_idx) = self
                .chunks
                .iter()
                .find(|(r, _)| r.range().contains(addr))
                .expect("Old-Gen address outside any wasm Immix chunk");
            first_idx + (addr.offset_from(HeapAddr::new(r.base)) >> IMMIX_BLOCK_SHIFT)
        }

        /// Committed ranges with the index of each one's first block.
        pub fn index_ranges(&self, _committed_blocks: usize) -> Vec<(AddrRange, usize)> {
            self.chunks.iter().map(|(r, i)| (r.range(), *i)).collect()
        }

        pub fn commit_chunk(
            &mut self,
            va: &HeapVaLayout,
            cards: &CardTable,
            cur_blocks: usize,
            chunk_blocks: usize,
        ) -> (HeapAddr, usize) {
            let avail_pages = va.backing.old_gen_remaining_bytes() & !(WASM_PAGE_SIZE - 1);
            let avail_blocks = avail_pages >> IMMIX_BLOCK_SHIFT;
            let desired = if va.backing.major_gc_active.load(Ordering::Relaxed) {
                let normal_blocks =
                    (va.backing.remaining_bytes() & !(WASM_PAGE_SIZE - 1)) >> IMMIX_BLOCK_SHIFT;
                if normal_blocks > 0 {
                    chunk_blocks.min(normal_blocks)
                } else {
                    // Borrowing against unswept LOS during Major GC: commit one
                    // 64 KiB wasm page (2 Immix blocks) at a time so we never
                    // over-commit past what LOS sweeping will actually reclaim.
                    WASM_PAGE_SIZE >> IMMIX_BLOCK_SHIFT
                }
            } else {
                chunk_blocks
            };
            let add = desired.min(avail_blocks);
            if add == 0 {
                va.exhausted("old generation", format_args!("{cur_blocks} blocks in use"));
            }
            let chunk_len = add * IMMIX_BLOCK_SIZE;
            let Some(res) =
                va.backing
                    .try_reserve_chunk(ChunkSpace::OldGen, chunk_len, IMMIX_BLOCK_SIZE)
            else {
                va.exhausted(
                    "old generation",
                    format_args!("{cur_blocks} blocks in use; linear memory growth failed"),
                );
            };
            let base = HeapAddr::new(res.base);
            cards.commit_for_heap_range(base.as_usize(), chunk_len, CARD_CLEAN);
            self.chunks.push((res, cur_blocks));
            (base, add)
        }
    }

    /// Demand-grown wasm32 Large Object Space backing.
    pub struct LosBacking {
        chunks: Vec<VaReservation>,
    }

    impl LosBacking {
        pub fn new(_va: &HeapVaLayout) -> Self {
            Self { chunks: Vec::new() }
        }

        #[inline]
        #[allow(clippy::unused_self)]
        pub fn contains(
            &self,
            addr: HeapAddr,
            has_live_entry: impl FnOnce(HeapAddr) -> bool,
        ) -> bool {
            has_live_entry(addr)
        }

        pub fn try_grow_extent(
            &mut self,
            mapped_len: usize,
            page: usize,
            va: &HeapVaLayout,
            free_extents: &mut BTreeMap<usize, usize>,
        ) -> Option<HeapAddr> {
            let rounded = mapped_len.checked_add(WASM_PAGE_SIZE - 1)? & !(WASM_PAGE_SIZE - 1);
            let res = va
                .backing
                .try_reserve_chunk(ChunkSpace::Los, rounded, WASM_PAGE_SIZE)?;
            let start = HeapAddr::new(res.base);
            let extra = res.len.saturating_sub(mapped_len);
            if extra >= page {
                free_extents.insert(start.add(mapped_len).as_usize(), extra);
            }
            self.chunks.push(res);
            Some(start)
        }

        /// Returns any completely free LOS chunks back to the shared wasm
        /// region pool and credits the heap budget so Immix can reuse them.
        pub fn reclaim_empty_chunks(
            &mut self,
            va: &HeapVaLayout,
            free_extents: &mut BTreeMap<usize, usize>,
        ) {
            let mut i = 0;
            while i < self.chunks.len() {
                let base = self.chunks[i].base;
                let len = self.chunks[i].len;
                let fully_free = free_extents
                    .range(..=base)
                    .next_back()
                    .is_some_and(|(&f_start, &f_len)| f_start + f_len >= base + len);
                if fully_free {
                    // Carve `[base, base + len)` out of the covering free extent
                    // (which may have coalesced with adjacent LOS chunks).
                    let (&f_start, &f_len) = free_extents.range(..=base).next_back().unwrap();
                    free_extents.remove(&f_start);
                    let f_end = f_start + f_len;
                    if base > f_start {
                        free_extents.insert(f_start, base - f_start);
                    }
                    let chunk_end = base + len;
                    if f_end > chunk_end {
                        free_extents.insert(chunk_end, f_end - chunk_end);
                    }
                    let chunk = self.chunks.swap_remove(i);
                    va.backing.release_chunk(ChunkSpace::Los, chunk);
                } else {
                    i += 1;
                }
            }
        }
    }

    #[allow(clippy::unnecessary_wraps)]
    pub(super) fn default_limit_bytes() -> Option<usize> {
        Some(max_heap_bytes().max(WASM_MIN_MAX_HEAP_BYTES))
    }
}

pub use platform::{LosBacking, MajorGcBudgetGuard, OldGenBacking};

// ============================================================================
// HeapVaLayout (unified zero-cfg API over `platform::HeapBacking`)
// ============================================================================

/// Partitioned virtual memory layout for a `GenImmix` [`crate::Heap`].
///
/// - On native targets: one contiguous `[nursery | old | large_object]` VA
///   reservation with lazy page commit.
/// - On wasm32: `va` holds only the small Nursery (2–4 MiB), while Old-Gen
///   Immix chunks and LOS extents grow on demand up to [`max_heap_bytes`].
pub struct HeapVaLayout {
    pub va: VaReservation,
    pub nursery: AddrRange,
    pub nursery_base: usize,
    pub nursery_end: usize,
    backing: platform::HeapBacking,
}

impl HeapVaLayout {
    /// Reserves the initial VA layout for `initial_size`.
    pub fn new(initial_size: usize) -> Self {
        let (va, nursery, backing) = platform::HeapBacking::reserve(initial_size);
        Self {
            va,
            nursery,
            nursery_base: nursery.base.as_usize(),
            nursery_end: nursery.end.as_usize(),
            backing,
        }
    }

    #[inline]
    pub fn heap_base(&self) -> usize {
        self.va.base
    }

    #[inline]
    pub fn heap_end(&self) -> usize {
        self.backing.heap_end(self.nursery).as_usize()
    }

    #[inline]
    pub fn total_len(&self) -> usize {
        self.backing.total_len(&self.va)
    }

    /// Identifies which generational space owns `addr`, if any.
    #[inline]
    pub fn region_of(&self, addr: HeapAddr) -> Option<HeapRegion> {
        if self.nursery.contains(addr) {
            Some(HeapRegion::Nursery)
        } else if self.backing.in_old(addr) {
            Some(HeapRegion::OldGen)
        } else if self.backing.in_large_object_space(addr) {
            Some(HeapRegion::LargeObject)
        } else {
            None
        }
    }

    #[inline]
    pub fn contains(&self, addr: usize) -> bool {
        self.backing.contains(&self.va, HeapAddr::new(addr))
    }

    #[inline]
    pub fn in_nursery(&self, addr: usize) -> bool {
        self.nursery.contains(HeapAddr::new(addr))
    }

    #[inline]
    pub fn in_old(&self, addr: usize) -> bool {
        self.backing.in_old(HeapAddr::new(addr))
    }

    #[inline]
    pub fn in_large_object_space(&self, addr: usize) -> bool {
        self.backing.in_large_object_space(HeapAddr::new(addr))
    }

    #[inline]
    pub fn min_major_trigger(&self, compact: bool, aligned_initial: usize) -> usize {
        self.backing.min_major_trigger(compact, aligned_initial)
    }

    #[inline]
    pub const fn owned_gc_threshold() -> usize {
        platform::HeapBacking::owned_gc_threshold()
    }

    #[inline]
    pub fn external_bytes_gc_threshold(&self) -> usize {
        self.backing.external_bytes_gc_threshold()
    }

    /// Optional hard cap on total external-byte allocations (enforced on wasm32;
    /// `None` on native so the check constant-folds away).
    #[inline]
    pub const fn external_bytes_hard_limit(&self) -> Option<usize> {
        self.backing.external_bytes_hard_limit()
    }

    /// Panics with an `out of memory:` message reporting this heap's stored limit.
    #[cold]
    #[inline(never)]
    pub fn exhausted(&self, space: &str, detail: core::fmt::Arguments<'_>) -> ! {
        heap_exhausted_with_limit(space, detail, self.external_bytes_hard_limit())
    }

    /// Returns `true` if Old-Gen can reserve at least one new page without
    /// exceeding the heap budget (always `true` on native targets).
    #[inline]
    pub fn has_old_gen_budget(&self) -> bool {
        self.backing.has_old_gen_budget()
    }

    /// Enables temporary borrowing against unswept LOS chunks during a Major GC
    /// mark/promote phase (zero-cost no-op on native targets).
    #[inline]
    pub fn begin_major_gc_budget(&self) -> MajorGcBudgetGuard<'_> {
        self.backing.begin_major_gc_budget()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: usize = 1024 * 1024;

    #[test]
    fn default_budget_split() {
        assert_eq!(
            split_heap_budget(DEFAULT_WASM_MAX_HEAP_BYTES),
            (16 * MIB, 32 * MIB, 16 * MIB)
        );
    }

    #[test]
    fn wasm_initial_nursery_sizing_fits_small_isolates() {
        // Default (native 16 MiB sentinel or 0) starts at 1 MiB for 64 MiB max heap
        // and 512 KiB for tiny <= 8 MiB budgets.
        assert_eq!(
            wasm_initial_nursery_bytes(crate::heap::INITIAL_SPACE_SIZE, 64 * MIB),
            MIB
        );
        assert_eq!(wasm_initial_nursery_bytes(0, 64 * MIB), MIB);
        assert_eq!(wasm_initial_nursery_bytes(0, 8 * MIB), 512 * 1024);
        assert_eq!(wasm_initial_nursery_bytes(0, 4 * MIB), 512 * 1024);
        // Explicit `initialHeapBytes` (per semi-space) is honored, page-aligned, and clamped.
        assert_eq!(wasm_initial_nursery_bytes(128 * 1024, 64 * MIB), 256 * 1024);
        assert_eq!(wasm_initial_nursery_bytes(256 * 1024, 64 * MIB), 512 * 1024);
        assert_eq!(wasm_initial_nursery_bytes(512 * 1024, 64 * MIB), MIB);
        assert_eq!(wasm_initial_nursery_bytes(2 * MIB, 64 * MIB), 4 * MIB);
        assert_eq!(wasm_initial_nursery_bytes(16 * MIB, 64 * MIB), MIB);
        assert_eq!(wasm_initial_nursery_bytes(3 * MIB, 4 * MIB), 2 * MIB);
        // Non-page-aligned max budgets must still produce a `2 * WASM_PAGE_SIZE`-aligned
        // nursery reservation so both semi-space slots stay 64 KiB / 16-byte aligned.
        let unaligned_cap = wasm_initial_nursery_bytes(2 * MIB, 5_000_010);
        assert_eq!(unaligned_cap % (2 * WASM_PAGE_SIZE), 0);
        assert!(unaligned_cap <= 5_000_010 / 2);
        assert_eq!(unaligned_cap, 19 * 2 * WASM_PAGE_SIZE);
    }

    #[test]
    fn grow_only_regions_grow_then_reuse() {
        let mut regions = GrowOnlyRegions::new();
        let mut next_page = 3usize;
        let mut grow = |pages: usize| {
            let start = next_page * WASM_PAGE_SIZE;
            next_page += pages;
            Some(start)
        };

        let (start, raw_len, base, reused) =
            regions.take(100_000, HEAP_BASE_ALIGN, &mut grow).unwrap();
        assert!(!reused);
        assert_eq!(start, 3 * WASM_PAGE_SIZE);
        assert_eq!(base, start);
        assert_eq!(raw_len, 100_000);

        let align = 4 * WASM_PAGE_SIZE;
        let (start2, raw_len2, base2, _) = regions.take(WASM_PAGE_SIZE, align, &mut grow).unwrap();
        assert_eq!(base2 % align, 0);
        assert_eq!(start2, base2);
        assert_eq!(raw_len2, WASM_PAGE_SIZE);

        // Returning `start` coalesces with the leftover tail of the initial 2-page growth.
        regions.give_back(start, raw_len);
        let (s3, l3, b3, reused3) = regions.take(50_000, 16, &mut grow).unwrap();
        assert!(reused3);
        assert_eq!((s3, l3, b3), (start, 50_000, start));
        // Second 50_000 take reuses the split tail without calling `grow`.
        let (s4, l4, b4, reused4) = regions.take(50_000, 16, &mut grow).unwrap();
        assert!(reused4);
        assert_eq!((s4, l4, b4), (start + 50_000, 50_000, start + 50_000));
        // A request larger than any remaining free region grows fresh pages.
        let (_, _, _, reused5) = regions.take(6 * WASM_PAGE_SIZE, 16, &mut grow).unwrap();
        assert!(!reused5);

        assert!(regions.take(6 * WASM_PAGE_SIZE, 16, |_| None).is_none());
    }
}
