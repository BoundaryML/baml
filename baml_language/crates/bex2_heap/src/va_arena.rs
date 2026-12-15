//! Contiguous OS virtual address reservation (`PROT_NONE` until committed)
//! with lazy page commit and physical-page release (`madvise` / `VirtualAlloc`).
//!
//! On native targets, all three regions of the `GenImmix` heap (Nursery,
//! Old-Gen Immix, LOS) live inside one contiguous virtual range aligned to
//! 64 KiB, with region boundaries aligned to `8 MiB` (`16 KiB_page * 512`) so
//! Nursery, Old-Gen, and LOS never share a card-table OS page.
//!
//! On wasm32 there is no virtual memory (`PROT_NONE`). Rather than eagerly
//! calling `memory.grow` for the entire 256 MiB maximum budget at startup,
//! wasm starts with only a small Nursery (2–4 MiB) and grows Old-Gen Immix
//! chunks (1 MiB) and LOS extents on demand up to [`max_heap_bytes`], reusing
//! released regions through [`GrowOnlyRegions`].

#[cfg(not(target_family = "wasm"))]
use std::alloc::{Layout, handle_alloc_error};
#[cfg(target_family = "wasm")]
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::space::os_page_size;

/// Alignment of the heap base address (64 KiB: multiple of 32 KiB Immix block
/// size and all host OS page sizes up to 64 KiB).
pub const HEAP_BASE_ALIGN: usize = 64 * 1024;

/// Region boundary alignment (8 MiB = 16 KiB macOS page × 512B card size) so
/// Nursery, Old-Gen, and LOS never share a card-table OS page.
pub const REGION_ALIGN: usize = 8 * 1024 * 1024;

/// Byte size of a wasm linear-memory page.
pub const WASM_PAGE_SIZE: usize = 64 * 1024;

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
        #[cfg(any(unix, windows))]
        let raw_len = aligned_len.checked_add(align)?;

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
            Some(Self {
                raw_ptr: ptr.cast::<u8>(),
                raw_len,
                base,
                len: aligned_len,
            })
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
            Some(Self {
                raw_ptr: ptr.cast::<u8>(),
                raw_len,
                base,
                len: aligned_len,
            })
        }

        #[cfg(target_family = "wasm")]
        {
            let (raw_addr, raw_len, base) = wasm::try_reserve(aligned_len, align)?;
            let usable_len = (raw_addr + raw_len).saturating_sub(base);
            Some(Self {
                raw_ptr: raw_addr as *mut u8,
                raw_len,
                base,
                len: usable_len,
            })
        }

        #[cfg(not(any(unix, windows, target_family = "wasm")))]
        {
            let layout = Layout::from_size_align(aligned_len, align).ok()?;
            let ptr = unsafe { std::alloc::alloc_zeroed(layout) };
            if ptr.is_null() {
                return None;
            }
            Some(Self {
                raw_ptr: ptr,
                raw_len: aligned_len,
                base: ptr as usize,
                len: aligned_len,
            })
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
        #[cfg(not(any(unix, windows)))]
        let _ = commit_len;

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
        #[cfg(not(target_family = "wasm"))]
        debug_assert!(start >= self.base && end <= self.base + self.len);
        #[cfg(not(any(unix, windows)))]
        let _ = rel_len;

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
        #[cfg(target_family = "wasm")]
        {
            wasm::release(self.raw_ptr as usize, self.raw_len);
        }
        #[cfg(not(any(unix, windows, target_family = "wasm")))]
        {
            let layout = Layout::from_size_align(self.raw_len, HEAP_BASE_ALIGN).unwrap();
            unsafe { std::alloc::dealloc(self.raw_ptr, layout) };
        }
    }
}

/// Regions of linear memory that have been grown and later released. Wasm
/// memory never shrinks, so released regions are kept here and reused.
#[derive(Default)]
pub struct GrowOnlyRegions {
    /// `(start, len)` of released regions, in release order.
    free: Vec<(usize, usize)>,
}

impl GrowOnlyRegions {
    pub const fn new() -> Self {
        Self { free: Vec::new() }
    }

    /// Returns `(raw_start, raw_len, base, reused)` for a region holding `len`
    /// bytes at `base`, which is aligned to `align`. Reuses a released region if
    /// one fits, otherwise calls `grow(pages)`.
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
            let (start, raw_len) = self.free.swap_remove(i);
            let base = fits(&(start, raw_len))?;
            return Some((start, raw_len, base, true));
        }
        let slack = if align > WASM_PAGE_SIZE { align } else { 0 };
        let bytes =
            len.checked_add(slack)?.checked_add(WASM_PAGE_SIZE - 1)? & !(WASM_PAGE_SIZE - 1);
        let start = grow(bytes / WASM_PAGE_SIZE)?;
        let base = start.checked_add(align - 1)? & !(align - 1);
        if base.checked_add(len)? > start.checked_add(bytes)? {
            return None;
        }
        Some((start, bytes, base, false))
    }

    /// Returns a region obtained from [`Self::take`] for reuse.
    pub fn give_back(&mut self, start: usize, raw_len: usize) {
        if raw_len != 0 {
            self.free.push((start, raw_len));
        }
    }
}

#[cfg(target_family = "wasm")]
mod wasm {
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

    /// Returns `Some((raw_start, raw_len, base))` of a zeroed region of `len` bytes,
    /// or `None` if `memory.grow` fails (so callers can trigger GC or report catchable OOM).
    pub(super) fn try_reserve(len: usize, align: usize) -> Option<(usize, usize, usize)> {
        let mut regions = REGIONS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (start, raw_len, base, reused) = regions.take(len, align, grow)?;
        drop(regions);
        if reused {
            // SAFETY: `[base, base + len)` is inside a region of linear memory
            // that this module grew and that no reservation owns.
            unsafe { std::ptr::write_bytes(base as *mut u8, 0, len) };
        }
        Some((start, raw_len, base))
    }

    pub(super) fn release(start: usize, raw_len: usize) {
        REGIONS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .give_back(start, raw_len);
    }
}

/// Default maximum heap budget on wasm32 (256 MiB). Memory is grown on demand
/// starting from a small ~4 MiB Nursery rather than reserved eagerly.
pub const DEFAULT_WASM_MAX_HEAP_BYTES: usize = 256 * 1024 * 1024;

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
    let limit = if cfg!(target_family = "wasm") {
        format!("; the heap limit is {} bytes", max_heap_bytes())
    } else {
        String::new()
    };
    panic!("out of memory: the {space} is full ({detail}){limit}");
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

/// Initial wasm Nursery size (2 equal semi-space slots): 4 MiB normally,
/// or 2 MiB when `max_total < 16 MiB`.
#[cfg(target_family = "wasm")]
const fn wasm_initial_nursery_bytes(max_total: usize) -> usize {
    if max_total < 16 * 1024 * 1024 {
        2 * 1024 * 1024
    } else {
        4 * 1024 * 1024
    }
}

/// Partitioned virtual memory layout for a `GenImmix` [`crate::Heap`].
///
/// - On native targets: one contiguous `[nursery | old | large_object]` VA
///   reservation with lazy page commit.
/// - On wasm32: `va` holds only the small Nursery (2–4 MiB), while Old-Gen
///   Immix chunks and LOS extents grow on demand up to `wasm_max_bytes`.
pub struct HeapVaLayout {
    pub va: VaReservation,
    pub nursery_base: usize,
    pub nursery_end: usize,
    pub old_base: usize,
    pub old_end: usize,
    pub large_object_base: usize,
    pub large_object_end: usize,
    #[cfg(target_family = "wasm")]
    wasm_max_bytes: usize,
    #[cfg(target_family = "wasm")]
    wasm_used_bytes: AtomicUsize,
    #[cfg(target_family = "wasm")]
    wasm_old_ranges: Mutex<Vec<(usize, usize)>>,
    #[cfg(target_family = "wasm")]
    wasm_los_ranges: Mutex<Vec<(usize, usize)>>,
}

impl HeapVaLayout {
    /// Reserves the initial VA layout for `initial_size`.
    pub fn new(initial_size: usize) -> Self {
        #[cfg(target_family = "wasm")]
        {
            let _ = initial_size;
            let wasm_max_bytes = max_heap_bytes().max(WASM_MIN_MAX_HEAP_BYTES);
            let nursery_va = wasm_initial_nursery_bytes(wasm_max_bytes);
            let va = VaReservation::reserve(nursery_va, HEAP_BASE_ALIGN);
            let nursery_base = va.base;
            let nursery_end = nursery_base + nursery_va;
            Self {
                va,
                nursery_base,
                nursery_end,
                old_base: 0,
                old_end: 0,
                large_object_base: 0,
                large_object_end: 0,
                wasm_max_bytes,
                wasm_used_bytes: AtomicUsize::new(nursery_va),
                wasm_old_ranges: Mutex::new(Vec::new()),
                wasm_los_ranges: Mutex::new(Vec::new()),
            }
        }

        #[cfg(not(target_family = "wasm"))]
        {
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
    }

    #[cfg(target_family = "wasm")]
    pub fn wasm_max_bytes(&self) -> usize {
        self.wasm_max_bytes
    }

    #[cfg(target_family = "wasm")]
    pub fn wasm_remaining_bytes(&self) -> usize {
        self.wasm_max_bytes
            .saturating_sub(self.wasm_used_bytes.load(Ordering::Relaxed))
    }

    /// Reserves a demand-grown Old-Gen chunk on wasm32 within `wasm_max_bytes`.
    #[cfg(target_family = "wasm")]
    pub fn try_reserve_wasm_old_chunk(&self, bytes: usize, align: usize) -> Option<VaReservation> {
        let rounded = bytes.checked_add(WASM_PAGE_SIZE - 1)? & !(WASM_PAGE_SIZE - 1);
        let used = self.wasm_used_bytes.load(Ordering::Relaxed);
        if used.checked_add(rounded)? > self.wasm_max_bytes {
            return None;
        }
        let res = VaReservation::try_reserve(bytes, align)?;
        if used.checked_add(res.len)? > self.wasm_max_bytes {
            drop(res);
            return None;
        }
        self.wasm_used_bytes.fetch_add(res.len, Ordering::Relaxed);
        self.wasm_old_ranges
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((res.base, res.base + res.len));
        Some(res)
    }

    /// Reserves a demand-grown LOS extent on wasm32 within `wasm_max_bytes`.
    #[cfg(target_family = "wasm")]
    pub fn try_reserve_wasm_los_chunk(&self, bytes: usize, align: usize) -> Option<VaReservation> {
        let rounded = bytes.checked_add(WASM_PAGE_SIZE - 1)? & !(WASM_PAGE_SIZE - 1);
        let used = self.wasm_used_bytes.load(Ordering::Relaxed);
        if used.checked_add(rounded)? > self.wasm_max_bytes {
            return None;
        }
        let res = VaReservation::try_reserve(bytes, align)?;
        if used.checked_add(res.len)? > self.wasm_max_bytes {
            drop(res);
            return None;
        }
        self.wasm_used_bytes.fetch_add(res.len, Ordering::Relaxed);
        self.wasm_los_ranges
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((res.base, res.base + res.len));
        Some(res)
    }

    #[inline]
    pub fn heap_base(&self) -> usize {
        self.va.base
    }

    #[inline]
    pub fn heap_end(&self) -> usize {
        #[cfg(target_family = "wasm")]
        {
            self.nursery_end
        }
        #[cfg(not(target_family = "wasm"))]
        {
            self.large_object_end
        }
    }

    #[inline]
    pub fn total_len(&self) -> usize {
        #[cfg(target_family = "wasm")]
        {
            self.wasm_max_bytes
        }
        #[cfg(not(target_family = "wasm"))]
        {
            self.large_object_end - self.va.base
        }
    }

    #[inline]
    pub fn contains(&self, addr: usize) -> bool {
        #[cfg(target_family = "wasm")]
        {
            self.in_nursery(addr) || self.in_old(addr) || self.in_large_object_space(addr)
        }
        #[cfg(not(target_family = "wasm"))]
        {
            addr >= self.va.base && addr < self.large_object_end
        }
    }

    #[inline]
    pub fn in_nursery(&self, addr: usize) -> bool {
        addr >= self.nursery_base && addr < self.nursery_end
    }

    #[inline]
    pub fn in_old(&self, addr: usize) -> bool {
        #[cfg(target_family = "wasm")]
        {
            self.wasm_old_ranges
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .iter()
                .any(|&(base, end)| addr >= base && addr < end)
        }
        #[cfg(not(target_family = "wasm"))]
        {
            addr >= self.old_base && addr < self.old_end
        }
    }

    #[inline]
    pub fn in_large_object_space(&self, addr: usize) -> bool {
        #[cfg(target_family = "wasm")]
        {
            self.wasm_los_ranges
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .iter()
                .any(|&(base, end)| addr >= base && addr < end)
        }
        #[cfg(not(target_family = "wasm"))]
        {
            addr >= self.large_object_base && addr < self.large_object_end
        }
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
            (32 * MIB, 160 * MIB, 64 * MIB)
        );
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
        assert_eq!(raw_len, 2 * WASM_PAGE_SIZE);

        let align = 4 * WASM_PAGE_SIZE;
        let (start2, raw_len2, base2, _) = regions.take(WASM_PAGE_SIZE, align, &mut grow).unwrap();
        assert_eq!(base2 % align, 0);
        assert!(base2 + WASM_PAGE_SIZE <= start2 + raw_len2);

        regions.give_back(start, raw_len);
        let (s3, l3, b3, reused3) = regions.take(50_000, 16, &mut grow).unwrap();
        assert!(reused3);
        assert_eq!((s3, l3, b3), (start, raw_len, start));
        let (_, _, _, reused4) = regions.take(50_000, 16, &mut grow).unwrap();
        assert!(!reused4);

        assert!(regions.take(10, 16, |_| None).is_none());
    }
}
