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
    addr::HeapAddr,
    card_table::{CARD_CLEAN, CardTable},
    proofs::StwGuard,
    space::os_page_size,
    va_arena::{HeapVaLayout, LosBacking},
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
    /// Allocated after the last Major GC, so not counted in
    /// [`LargeObjectSpace::live_bytes_after_major`].
    pub since_major: bool,
}

/// Non-moving Large Object Space backed by a target-specific [`LosBacking`].
pub struct LargeObjectSpace {
    backing: LosBacking,
    /// Coalesced free VA extents (`start -> len`, all page-aligned, physical pages released).
    free_extents: BTreeMap<usize, usize>,
    /// Live LOS objects keyed by object start address (`start -> LargeObjectEntry`).
    pub objects: BTreeMap<usize, LargeObjectEntry>,
    /// Total `obj_size` bytes allocated in LOS since the last Major GC.
    pub bytes_allocated_since_major: usize,
    /// Total live `obj_size` bytes in LOS after the last Major GC.
    pub live_bytes_after_major: usize,
}

impl LargeObjectSpace {
    pub fn new(va: &HeapVaLayout) -> Self {
        Self {
            backing: LosBacking::new(va),
            free_extents: BTreeMap::new(),
            objects: BTreeMap::new(),
            bytes_allocated_since_major: 0,
            live_bytes_after_major: 0,
        }
    }

    #[inline]
    pub fn contains(&self, addr: usize) -> bool {
        self.backing.contains(HeapAddr::new(addr), |a| {
            self.entry_for_addr(a.as_usize()).is_some()
        })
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
            self.backing
                .try_grow_extent(mapped_len, page, va, &mut self.free_extents)?
                .as_usize()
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
                since_major: true,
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
                va.exhausted("large object space", format_args!("requested {size} bytes"))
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

    /// Releases the live object starting at `start` before any collection,
    /// returning its entry if there was one. It still counts toward
    /// [`Self::bytes_allocated_since_major`], which paces major collections by
    /// allocation volume. Its cards stay as they are: a minor collection scans
    /// only the cards of live objects, and an object later allocated over them
    /// at worst rescans a clean slot.
    pub fn free_object(&mut self, start: usize, va: &HeapVaLayout) -> Option<LargeObjectEntry> {
        let entry = self.objects.remove(&start)?;
        if !entry.since_major {
            self.live_bytes_after_major =
                self.live_bytes_after_major.saturating_sub(entry.obj_size);
        }
        self.release_extent(entry.start, entry.mapped_len, va);
        Some(entry)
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

        for entry in self.objects.values_mut() {
            if entry.marked {
                live_bytes += entry.obj_size;
                entry.since_major = false;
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
        self.backing
            .reclaim_empty_chunks(va, &mut self.free_extents);

        self.live_bytes_after_major = live_bytes;
        self.bytes_allocated_since_major = 0;
        (freed, live_bytes)
    }
}
