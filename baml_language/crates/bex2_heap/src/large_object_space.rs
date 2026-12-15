//! Non-moving, page-granular Large Object Space (LOS) for allocations strictly
//! larger than [`LARGE_OBJECT_THRESHOLD`] (8 KiB).
//!
//! Large `ArrayStorageObject`, `MapEntriesObject`, `MapIndexObject`, and
//! `BigIntObject` allocations live directly in OS-page-aligned extents inside
//! `[large_object_base, large_object_end)` of [`crate::va_arena::HeapVaLayout`] and are NEVER
//! copied by Minor or Major GC. Because LOS lives inside the same contiguous VA
//! reservation as Nursery and Old-Gen, mutations into a 10 MiB LOS array use
//! the exact same 512B card-table write barrier and scan only dirty 512B slices.

use std::collections::BTreeMap;

use crate::{
    card_table::{CARD_CLEAN, CardTable},
    proofs::StwGuard,
    space::os_page_size,
    va_arena::HeapVaLayout,
};

/// Objects strictly larger than 8 KiB (1/4 of a 32 KiB Immix block) allocate
/// directly in the non-moving Large Object Space.
pub const LARGE_OBJECT_THRESHOLD: usize = 8 * 1024;

/// Metadata for a single live Large Object Space allocation.
#[derive(Clone, Copy, Debug)]
pub struct LargeObjectEntry {
    pub start: usize,
    pub mapped_len: usize,
    pub obj_size: usize,
    pub marked: bool,
    pub is_noscan: bool,
}

/// Non-moving Large Object Space backed by lazy-committed extents in `[base, end)`.
pub struct LargeObjectSpace {
    pub base: usize,
    pub end: usize,
    /// High-water mark of never-used VA inside `[base, end)`.
    pub watermark: usize,
    /// Coalesced free VA extents (`start -> len`, all page-aligned, physical pages released).
    free_extents: BTreeMap<usize, usize>,
    /// Live LOS objects keyed by object start address (`start -> LargeObjectEntry`).
    pub objects: BTreeMap<usize, LargeObjectEntry>,
    /// Demand-grown linear memory chunks owned by LOS on wasm32.
    #[cfg(target_family = "wasm")]
    wasm_chunks: Vec<crate::va_arena::VaReservation>,
    /// Total `obj_size` bytes allocated in LOS since the last Major GC.
    pub bytes_allocated_since_major: usize,
    /// Total live `obj_size` bytes in LOS after the last Major GC.
    pub live_bytes_after_major: usize,
}

impl LargeObjectSpace {
    pub fn new(base: usize, end: usize) -> Self {
        Self {
            base,
            end,
            watermark: base,
            free_extents: BTreeMap::new(),
            objects: BTreeMap::new(),
            #[cfg(target_family = "wasm")]
            wasm_chunks: Vec::new(),
            bytes_allocated_since_major: 0,
            live_bytes_after_major: 0,
        }
    }

    #[inline]
    pub fn contains(&self, addr: usize) -> bool {
        #[cfg(target_family = "wasm")]
        {
            self.entry_for_addr(addr).is_some()
        }
        #[cfg(not(target_family = "wasm"))]
        {
            addr >= self.base && addr < self.end
        }
    }

    /// Total byte size of currently live LOS objects.
    #[inline]
    pub fn total_live_bytes(&self) -> usize {
        self.objects.values().map(|e| e.obj_size).sum()
    }

    /// Total mapped OS bytes currently owned by live LOS objects.
    #[inline]
    pub fn total_mapped_bytes(&self) -> usize {
        self.objects.values().map(|e| e.mapped_len).sum()
    }

    /// Attempts to allocate a zero-initialized `size`-byte object (16B-aligned,
    /// `> LARGE_OBJECT_THRESHOLD`) inside `[base, end)`, committing OS pages and clean
    /// (`0xFF`) card-table entries.
    ///
    /// Returns `None` on size overflow or LOS virtual address exhaustion so
    /// callers can run a Major GC and retry before failing.
    pub fn try_alloc(
        &mut self,
        size: usize,
        is_noscan: bool,
        va: &HeapVaLayout,
        cards: &CardTable,
    ) -> Option<*mut u8> {
        let page = os_page_size();
        let mapped_len = size.checked_add(page - 1)? & !(page - 1);
        if mapped_len == 0 {
            return None;
        }

        // First-fit search in coalesced `free_extents`.
        let found = self
            .free_extents
            .iter()
            .find(|&(_, &len)| len >= mapped_len)
            .map(|(&start, &len)| (start, len));

        let start = if let Some((ext_start, ext_len)) = found {
            self.free_extents.remove(&ext_start);
            if ext_len > mapped_len {
                self.free_extents
                    .insert(ext_start + mapped_len, ext_len - mapped_len);
            }
            va.va.reclaim_physical_pages(ext_start, mapped_len);
            ext_start
        } else {
            #[cfg(target_family = "wasm")]
            {
                let res =
                    va.try_reserve_wasm_los_chunk(mapped_len, crate::va_arena::WASM_PAGE_SIZE)?;
                let s = res.base;
                let extra = res.len.saturating_sub(mapped_len);
                if extra >= page {
                    self.free_extents.insert(s + mapped_len, extra);
                }
                self.wasm_chunks.push(res);
                s
            }
            #[cfg(not(target_family = "wasm"))]
            {
                let next = self.watermark.checked_add(mapped_len)?;
                if next > self.end {
                    return None;
                }
                let s = self.watermark;
                self.watermark = next;
                va.va.commit(s, mapped_len);
                s
            }
        };

        cards.commit_for_heap_range(start, mapped_len, CARD_CLEAN);
        // Ensure every byte of the newly allocated LOS object is zero-initialized
        // (reused extents on macOS `MADV_FREE_REUSABLE` may retain stale non-zero bytes!).
        unsafe {
            std::ptr::write_bytes(start as *mut u8, 0, size);
        }

        self.objects.insert(
            start,
            LargeObjectEntry {
                start,
                mapped_len,
                obj_size: size,
                marked: false,
                is_noscan,
            },
        );
        // Charge `mapped_len` (page-rounded footprint) rather than logical `size`
        // so 64 KiB wasm pages do not undercount real linear-memory pressure by 4-8x.
        self.bytes_allocated_since_major =
            self.bytes_allocated_since_major.saturating_add(mapped_len);
        Some(start as *mut u8)
    }

    /// Allocates a zero-initialized `size`-byte object (16B-aligned, `> LARGE_OBJECT_THRESHOLD`)
    /// inside `[base, end)`, panicking if LOS virtual address space is exhausted.
    pub fn alloc(
        &mut self,
        size: usize,
        is_noscan: bool,
        va: &HeapVaLayout,
        cards: &CardTable,
    ) -> *mut u8 {
        self.try_alloc(size, is_noscan, va, cards)
            .unwrap_or_else(|| {
                crate::va_arena::heap_exhausted(
                    "large object space",
                    format_args!("requested {size} bytes"),
                )
            })
    }

    /// Returns the live [`LargeObjectEntry`] containing `addr`, if any.
    #[inline]
    pub fn entry_for_addr(&self, addr: usize) -> Option<&LargeObjectEntry> {
        let (_, entry) = self.objects.range(..=addr).next_back()?;
        if addr < entry.start + entry.obj_size {
            Some(entry)
        } else {
            None
        }
    }

    /// Marks the LOS object starting at `start` during Major GC.
    /// Returns `Some(is_noscan)` if newly marked, or `None` if already marked or absent.
    #[inline]
    pub fn mark_object(&mut self, _stw: &StwGuard<'_>, start: usize) -> Option<bool> {
        let entry = self.objects.get_mut(&start)?;
        if entry.marked {
            return None;
        }
        entry.marked = true;
        Some(entry.is_noscan)
    }

    /// Clears all `marked` flags at the start of Major GC.
    pub fn clear_marks(&mut self, _stw: &StwGuard<'_>) {
        for entry in self.objects.values_mut() {
            entry.marked = false;
        }
    }

    /// Releases a freed `(start, mapped_len)` extent back to `free_extents`
    /// with coalescing and advises physical pages back to the OS.
    pub fn release_extent(&mut self, start: usize, mapped_len: usize, va: &HeapVaLayout) {
        va.va.release_physical_pages(start, mapped_len);

        let mut merged_start = start;
        let mut merged_len = mapped_len;

        // Merge with immediate predecessor if contiguous.
        if let Some((&prev_start, &prev_len)) = self.free_extents.range(..start).next_back()
            && prev_start + prev_len == merged_start
        {
            self.free_extents.remove(&prev_start);
            merged_start = prev_start;
            merged_len += prev_len;
        }

        // Merge with immediate successor if contiguous.
        let merged_end = merged_start + merged_len;
        if let Some(&next_len) = self.free_extents.get(&merged_end) {
            self.free_extents.remove(&merged_end);
            merged_len += next_len;
        }

        self.free_extents.insert(merged_start, merged_len);
    }

    /// Sweeps all unmarked LOS objects during Major GC,
    /// returning `(reclaimed_count, live_bytes)`.
    pub fn sweep_unmarked(
        &mut self,
        stw: &StwGuard<'_>,
        va: &HeapVaLayout,
        cards: &CardTable,
    ) -> (usize, usize) {
        let mut to_free: Vec<(usize, usize)> = Vec::new();
        let mut live_bytes = 0usize;

        for entry in self.objects.values() {
            if entry.marked {
                live_bytes += entry.obj_size;
            } else {
                to_free.push((entry.start, entry.mapped_len));
            }
        }

        let freed = to_free.len();
        for (start, mapped_len) in to_free {
            self.objects.remove(&start);
            cards.clean_range(stw, start, start + mapped_len);
            self.release_extent(start, mapped_len, va);
        }

        self.live_bytes_after_major = live_bytes;
        self.bytes_allocated_since_major = 0;
        (freed, live_bytes)
    }
}
