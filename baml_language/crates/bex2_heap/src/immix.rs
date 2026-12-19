//! Immix Old-Gen space: 32 KiB blocks divided into 256 × 128-byte lines,
//! split into `scan_blocks` (pointer-bearing) and `noscan_blocks` (pointer-free
//! leaves), with side bitmaps (`object_start_bitmap`, `mark_bitmap`,
//! `line_mark_table`) and bounded opportunistic defragmentation.
//!
//! Zero header bits are added to `bex2_heap_types::ObjectHeader`!

use crate::{
    addr::{AddrRange, HeapAddr},
    card_table::CardTable,
    proofs::StwGuard,
    va_arena::{HeapVaLayout, OldGenBacking},
};

/// Log2 of an Immix block size (`1 << 15 == 32 KiB`).
pub const IMMIX_BLOCK_SHIFT: usize = 15;
/// Byte size of one Immix block (`32 KiB`).
pub const IMMIX_BLOCK_SIZE: usize = 1 << IMMIX_BLOCK_SHIFT;

/// Log2 of an Immix line size (`1 << 7 == 128 B`).
pub const IMMIX_LINE_SHIFT: usize = 7;
/// Byte size of one Immix line (`128 B`).
pub const IMMIX_LINE_SIZE: usize = 1 << IMMIX_LINE_SHIFT;

/// Number of 128-byte lines per 32 KiB block (`256`).
pub const LINES_PER_BLOCK: usize = IMMIX_BLOCK_SIZE / IMMIX_LINE_SIZE;

/// Number of 16-byte object granules per 32 KiB block (`2048`).
pub const GRANULES_PER_BLOCK: usize = IMMIX_BLOCK_SIZE / 16;

/// Number of `u64` words in `object_start_bitmap` / `mark_bitmap` (`32 × 64 == 2048`).
pub const BITMAP_WORDS: usize = GRANULES_PER_BLOCK / 64;

/// Blocks with `0 < live_bytes < DEFRAG_LIVE_THRESHOLD` (25% of 32 KiB) are
/// candidates for bounded opportunistic defragmentation on Major GC.
pub const DEFRAG_LIVE_THRESHOLD: usize = IMMIX_BLOCK_SIZE / 4;

/// Maximum live bytes evacuated during a single Major GC defragmentation pass
/// (`4 MiB`), bounding STW defrag latency.
pub const DEFRAG_BUDGET_BYTES: usize = 4 * 1024 * 1024;

/// Poison byte written into reclaimed Immix lines when `--features gc_verifier` is enabled.
#[cfg(feature = "gc_verifier")]
pub const POISON_BYTE: u8 = 0xDE;

/// Lifecycle state of a committed 32 KiB Immix block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockState {
    /// Empty and available in `free_blocks` (may have OS physical pages advised away).
    Free,
    /// Currently active bump block or in use holding promoted/live objects.
    InUse,
    /// Partially live with contiguous `0`-lines available in a pool's `recyclable` list.
    Recyclable,
    /// Full (zero free lines available until next Major GC).
    Full,
    /// Selected for opportunistic evacuation during Major GC defrag.
    Evacuating,
}

/// Side metadata for a single 32 KiB Immix block (zero bits in `ObjectHeader`!).
pub struct ImmixBlockMeta {
    pub start_addr: usize,
    pub state: BlockState,
    pub is_noscan: bool,
    /// True if OS physical pages were released via `madvise` while in `Free` state.
    pub pages_released: bool,
    /// 1 bit per 16B granule: set iff a LIVE object starts at `start_addr + g * 16`.
    /// After Major GC sweep, replaced directly with `mark_bitmap` so dead objects
    /// (even those sharing a 128B line with a live neighbor) are never visited!
    pub object_start_bitmap: [u64; BITMAP_WORDS],
    /// 1 bit per 16B granule: set during Major GC marking.
    pub mark_bitmap: [u64; BITMAP_WORDS],
    /// 1 byte per 128B line: `1` if any live object touches this line, `0` if free.
    pub line_mark_table: [u8; LINES_PER_BLOCK],
    /// Live byte count accumulated during Major GC marking (or promotions).
    pub live_bytes: u32,
}

impl ImmixBlockMeta {
    pub fn new(start_addr: usize) -> Self {
        Self {
            start_addr,
            state: BlockState::Free,
            is_noscan: false,
            pages_released: false,
            object_start_bitmap: [0; BITMAP_WORDS],
            mark_bitmap: [0; BITMAP_WORDS],
            line_mark_table: [0; LINES_PER_BLOCK],
            live_bytes: 0,
        }
    }

    #[inline]
    pub fn end_addr(&self) -> usize {
        self.start_addr + IMMIX_BLOCK_SIZE
    }

    #[inline]
    pub fn set_object_start(&mut self, addr: usize) {
        debug_assert!(addr >= self.start_addr && addr < self.end_addr());
        debug_assert_eq!(addr & 15, 0);
        let g = (addr - self.start_addr) >> 4;
        self.object_start_bitmap[g >> 6] |= 1u64 << (g & 63);
    }

    #[inline]
    pub fn is_object_start(&self, addr: usize) -> bool {
        debug_assert!(addr >= self.start_addr && addr < self.end_addr());
        let g = (addr - self.start_addr) >> 4;
        (self.object_start_bitmap[g >> 6] & (1u64 << (g & 63))) != 0
    }

    #[inline]
    pub fn is_marked(&self, addr: usize) -> bool {
        debug_assert!(addr >= self.start_addr && addr < self.end_addr());
        let g = (addr - self.start_addr) >> 4;
        (self.mark_bitmap[g >> 6] & (1u64 << (g & 63))) != 0
    }

    /// Marks the object at `[addr, addr + size)` in `mark_bitmap` and marks
    /// its exact occupied lines `[first_line ..= last_line]` in `line_mark_table`.
    /// Returns `true` if newly marked (`false` if already marked).
    #[inline]
    pub fn mark_object(&mut self, addr: usize, size: usize) -> bool {
        debug_assert!(addr >= self.start_addr && addr + size <= self.end_addr());
        debug_assert!(size >= 16 && size.is_multiple_of(16));
        let g = (addr - self.start_addr) >> 4;
        let bit = 1u64 << (g & 63);
        let word = &mut self.mark_bitmap[g >> 6];
        if (*word & bit) != 0 {
            return false;
        }
        *word |= bit;
        let first_line = (addr - self.start_addr) >> IMMIX_LINE_SHIFT;
        let last_line = (addr + size - 1 - self.start_addr) >> IMMIX_LINE_SHIFT;
        self.line_mark_table[first_line..=last_line].fill(1);
        #[allow(clippy::cast_possible_truncation)]
        {
            self.live_bytes = self.live_bytes.saturating_add(size as u32);
        }
        true
    }

    /// [`mark_object`](Self::mark_object) for a parallel collection, where
    /// other workers mark objects in the same block at the same time.
    ///
    /// # Safety
    ///
    /// `meta` points at a block's metadata, and until the phase ends every
    /// thread reads and writes its marks only through this function.
    #[inline]
    pub unsafe fn mark_object_shared(meta: *mut Self, addr: usize, size: usize) -> bool {
        use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering};
        // SAFETY: the caller's contract; the fields are plain integers that
        // only this function touches while the phase runs.
        unsafe {
            let start = (*meta).start_addr;
            debug_assert!(addr >= start && addr + size <= start + IMMIX_BLOCK_SIZE);
            let g = (addr - start) >> 4;
            let word = AtomicU64::from_ptr((&raw mut (*meta).mark_bitmap[g >> 6]).cast());
            let bit = 1u64 << (g & 63);
            if word.fetch_or(bit, Ordering::Relaxed) & bit != 0 {
                return false;
            }
            let first_line = (addr - start) >> IMMIX_LINE_SHIFT;
            let last_line = (addr + size - 1 - start) >> IMMIX_LINE_SHIFT;
            for line in first_line..=last_line {
                AtomicU8::from_ptr(&raw mut (*meta).line_mark_table[line])
                    .store(1, Ordering::Relaxed);
            }
            #[allow(clippy::cast_possible_truncation)]
            AtomicU32::from_ptr(&raw mut (*meta).live_bytes)
                .fetch_add(size as u32, Ordering::Relaxed);
        }
        true
    }

    /// Marks exact lines `[first_line ..= last_line]` occupied by a newly
    /// promoted object at `[addr, addr + size)`.
    #[inline]
    pub fn mark_lines_for_promoted(&mut self, addr: usize, size: usize) {
        let first_line = (addr - self.start_addr) >> IMMIX_LINE_SHIFT;
        let last_line = (addr + size - 1 - self.start_addr) >> IMMIX_LINE_SHIFT;
        self.line_mark_table[first_line..=last_line].fill(1);
        #[allow(clippy::cast_possible_truncation)]
        {
            self.live_bytes = self.live_bytes.saturating_add(size as u32);
        }
    }

    /// Clears `mark_bitmap`, `line_mark_table`, and `live_bytes`
    /// at the start of a Major GC.
    pub fn clear_marks(&mut self) {
        self.mark_bitmap = [0; BITMAP_WORDS];
        self.line_mark_table = [0; LINES_PER_BLOCK];
        self.live_bytes = 0;
    }

    /// Resets a block completely to `Free` state (zero live objects).
    pub fn reset_to_free(&mut self) {
        self.state = BlockState::Free;
        self.object_start_bitmap = [0; BITMAP_WORDS];
        self.mark_bitmap = [0; BITMAP_WORDS];
        self.line_mark_table = [0; LINES_PER_BLOCK];
        self.live_bytes = 0;
    }

    /// Returns `true` if the block contains at least one unmarked (`0`) line.
    #[inline]
    pub fn has_free_lines(&self) -> bool {
        self.line_mark_table.contains(&0)
    }

    /// O(1) backward search in `object_start_bitmap` for the highest set bit
    /// `<= granule` (`0..GRANULES_PER_BLOCK`), using `leading_zeros()`.
    #[inline]
    pub fn find_object_start_le(&self, granule: usize) -> Option<usize> {
        debug_assert!(granule < GRANULES_PER_BLOCK);
        let mut w_idx = granule >> 6;
        let bit = granule & 63;
        let mask = if bit == 63 {
            u64::MAX
        } else {
            (1u64 << (bit + 1)) - 1
        };
        let masked = self.object_start_bitmap[w_idx] & mask;
        if masked != 0 {
            return Some((w_idx << 6) + (63 - masked.leading_zeros() as usize));
        }
        while w_idx > 0 {
            w_idx -= 1;
            let w = self.object_start_bitmap[w_idx];
            if w != 0 {
                return Some((w_idx << 6) + (63 - w.leading_zeros() as usize));
            }
        }
        None
    }

    /// Iterates every live object start address in `object_start_bitmap` whose
    /// granule lies in `[start_granule, end_granule)`.
    #[inline]
    pub fn for_each_object_start_in_granules(
        &self,
        start_granule: usize,
        end_granule: usize,
        mut f: impl FnMut(usize),
    ) {
        if start_granule >= end_granule {
            return;
        }
        let first_w = start_granule >> 6;
        let last_w = (end_granule - 1) >> 6;
        for w_idx in first_w..=last_w {
            let mut w = self.object_start_bitmap[w_idx];
            if w == 0 {
                continue;
            }
            if w_idx == first_w {
                let lo = start_granule & 63;
                w &= u64::MAX << lo;
            }
            if w_idx == last_w {
                let hi = end_granule & 63;
                if hi != 0 {
                    w &= (1u64 << hi) - 1;
                }
            }
            while w != 0 {
                let tz = w.trailing_zeros() as usize;
                let g = (w_idx << 6) + tz;
                f(self.start_addr + (g << 4));
                w &= w - 1;
            }
        }
    }

    /// Iterates every marked object start address in `mark_bitmap` across the whole block.
    #[inline]
    pub fn for_each_marked_object(&self, mut f: impl FnMut(usize)) {
        for (w_idx, &word) in self.mark_bitmap.iter().enumerate() {
            let mut w = word;
            while w != 0 {
                let tz = w.trailing_zeros() as usize;
                let g = (w_idx << 6) + tz;
                f(self.start_addr + (g << 4));
                w &= w - 1;
            }
        }
    }

    /// Iterates every live object start address in `object_start_bitmap` across the whole block.
    #[inline]
    pub fn for_each_live_object(&self, f: impl FnMut(usize)) {
        self.for_each_object_start_in_granules(0, GRANULES_PER_BLOCK, f);
    }

    /// Under `gc_verifier`, poisons every unmarked (`0`) 128-byte line in this block
    /// with `0xDE` bytes so dangling references fail loudly on first touch.
    #[cfg(feature = "gc_verifier")]
    pub fn poison_free_lines(&self) {
        for (l, &m) in self.line_mark_table.iter().enumerate() {
            if m == 0 {
                let line_addr = self.start_addr + (l << IMMIX_LINE_SHIFT);
                unsafe {
                    std::ptr::write_bytes(line_addr as *mut u8, POISON_BYTE, IMMIX_LINE_SIZE);
                }
            }
        }
    }
}

/// Per-category (`scan` vs `noscan`) Immix bump-allocation cursor over free line runs.
pub struct ImmixPool {
    pub is_noscan: bool,
    pub active_block: Option<usize>,
    pub cursor: usize,
    pub limit: usize,
    pub next_line: usize,
    /// Recyclable blocks (partially full, containing contiguous `0`-line runs).
    pub recyclable: Vec<usize>,
}

impl ImmixPool {
    pub fn new(is_noscan: bool) -> Self {
        Self {
            is_noscan,
            active_block: None,
            cursor: 0,
            limit: 0,
            next_line: LINES_PER_BLOCK,
            recyclable: Vec::new(),
        }
    }

    pub fn reset_active(&mut self) {
        self.active_block = None;
        self.cursor = 0;
        self.limit = 0;
        self.next_line = LINES_PER_BLOCK;
    }
}

/// Immix Old-Gen space managing 32 KiB blocks over a target-specific
/// [`OldGenBacking`] (contiguous VA on native, demand-grown 1 MiB chunks on wasm32).
pub struct ImmixSpace {
    backing: OldGenBacking,
    /// Number of blocks committed per chunk (64 = 2 MiB native, 32 = 1 MiB wasm, 8 = 256 KiB compact).
    chunk_blocks: usize,
    /// Metadata for every committed block `[0 .. blocks.len())`.
    pub blocks: Vec<ImmixBlockMeta>,
    /// Indices of committed empty blocks ready for reuse.
    pub free_blocks: Vec<usize>,
    /// Pointer-bearing Old-Gen objects (`Instance`, `Array`, `Map`, `Tuple`, `Closure`, `Cell`, `Future`).
    pub scan_pool: ImmixPool,
    /// Pointer-free leaf Old-Gen objects (`SmallString`, `String`, `StringSlice`, `Bytes`, `BigInt`, `MapIndex`, `Type`).
    pub noscan_pool: ImmixPool,
    /// Bytes promoted into Old-Gen since the last Major GC.
    pub bytes_promoted_since_major: usize,
    /// Total live Old-Gen bytes retained after the last Major GC.
    pub live_bytes_after_major: usize,
    /// Total blocks evacuated across all Major GCs (telemetry).
    pub total_defrag_blocks: u64,
    /// Partly filled blocks of parallel Minor promotion labs, resumed by the
    /// next parallel Minor so each collection does not start fresh blocks.
    /// Dropped by a Major collection, whose sweep classifies them.
    pub lab_tails: Vec<LabTail>,
}

/// A promotion lab's block with free room from `cursor` to its end.
#[derive(Clone, Copy, Debug)]
pub struct LabTail {
    pub block: usize,
    pub cursor: usize,
    pub is_noscan: bool,
}

impl ImmixSpace {
    pub fn new(va: &HeapVaLayout, compact: bool) -> Self {
        Self {
            backing: OldGenBacking::new(va),
            chunk_blocks: OldGenBacking::default_chunk_blocks(compact),
            blocks: Vec::new(),
            free_blocks: Vec::new(),
            scan_pool: ImmixPool::new(false),
            noscan_pool: ImmixPool::new(true),
            bytes_promoted_since_major: 0,
            live_bytes_after_major: 0,
            total_defrag_blocks: 0,
            lab_tails: Vec::new(),
        }
    }

    #[inline]
    pub fn contains(&self, addr: usize) -> bool {
        self.backing.contains(HeapAddr::new(addr))
    }

    /// Returns all committed Old-Gen address ranges whose cards should be
    /// cleaned after a Major GC.
    pub fn committed_ranges(&self) -> Vec<AddrRange> {
        self.backing.committed_ranges(self.blocks.len())
    }

    #[inline]
    pub fn committed_bytes(&self) -> usize {
        self.blocks.len() * IMMIX_BLOCK_SIZE
    }

    /// Maximum number of 32 KiB blocks addressable in Old-Gen.
    #[inline]
    pub fn max_blocks(&self) -> usize {
        self.backing.max_blocks()
    }

    /// Total free + uncommitted blocks still available before exhaustion.
    #[inline]
    pub fn available_free_blocks(&self, va: &HeapVaLayout) -> usize {
        self.backing
            .available_uncommitted_blocks(va, self.blocks.len())
            .saturating_add(self.free_blocks.len())
    }

    /// Returns `true` when remaining free/uncommitted Immix blocks are low enough
    /// that a Major GC should run to reclaim dead Old-Gen blocks proactively.
    #[inline]
    pub fn is_near_exhaustion(&self, va: &HeapVaLayout) -> bool {
        self.available_free_blocks(va) <= self.chunk_blocks
    }

    #[inline]
    pub fn used_block_count(&self) -> usize {
        self.blocks
            .iter()
            .filter(|b| b.state != BlockState::Free)
            .count()
    }

    #[inline]
    pub fn block_index(&self, addr: usize) -> usize {
        self.backing
            .block_index(HeapAddr::new(addr), self.blocks.len())
    }

    /// A copy of the address-to-block mapping, for workers of a parallel
    /// collection that must not borrow the space while blocks are written.
    pub fn block_indexer(&self) -> BlockIndexer {
        BlockIndexer(
            self.backing
                .index_ranges(self.blocks.len())
                .into_iter()
                .map(|(r, first)| (r.base.as_usize(), r.end.as_usize(), first))
                .collect(),
        )
    }

    #[inline]
    pub fn block(&self, idx: usize) -> &ImmixBlockMeta {
        &self.blocks[idx]
    }

    #[inline]
    pub fn block_mut(&mut self, idx: usize) -> &mut ImmixBlockMeta {
        &mut self.blocks[idx]
    }

    /// Commits a new chunk of 32 KiB blocks from `va_layout` and commits + cleans
    /// (`CARD_CLEAN`) their matching 512B card-table entries.
    fn commit_chunk(&mut self, va: &HeapVaLayout, cards: &CardTable) {
        let cur = self.blocks.len();
        let (chunk_start, add) = self.backing.commit_chunk(va, cards, cur, self.chunk_blocks);

        self.blocks.reserve(add);
        for i in 0..add {
            let addr = chunk_start.add(i * IMMIX_BLOCK_SIZE).as_usize();
            self.blocks.push(ImmixBlockMeta::new(addr));
        }
        // Push in reverse so lowest-addressed blocks pop first.
        for i in (0..add).rev() {
            self.free_blocks.push(cur + i);
        }
    }

    /// Returns `true` if `alloc_for_promotion` can satisfy a `size`-byte
    /// promotion without exhausting the Old-Gen heap budget.
    ///
    /// On native targets `va.has_old_gen_budget()` is always `true`, so this
    /// compiles down to a constant `true`. On wasm32, when the remaining heap
    /// budget cannot commit a new page, this checks whether existing active,
    /// recyclable, or free Immix blocks already have enough space.
    #[inline]
    pub fn has_promotion_headroom(&self, size: usize, is_noscan: bool, va: &HeapVaLayout) -> bool {
        if va.has_old_gen_budget() || !self.free_blocks.is_empty() {
            return true;
        }
        let pool = if is_noscan {
            &self.noscan_pool
        } else {
            &self.scan_pool
        };
        if pool.active_block.is_some() && pool.cursor + size <= pool.limit {
            return true;
        }
        let lines_needed = size.div_ceil(IMMIX_LINE_SIZE);
        let has_free_run = |blk: &ImmixBlockMeta, start_line: usize| -> bool {
            let mut l = start_line;
            while l < LINES_PER_BLOCK {
                while l < LINES_PER_BLOCK && blk.line_mark_table[l] != 0 {
                    l += 1;
                }
                let run_start = l;
                while l < LINES_PER_BLOCK && blk.line_mark_table[l] == 0 {
                    l += 1;
                }
                if l - run_start >= lines_needed {
                    return true;
                }
            }
            false
        };
        if let Some(blk_idx) = pool.active_block
            && has_free_run(&self.blocks[blk_idx], pool.next_line)
        {
            return true;
        }
        pool.recyclable
            .iter()
            .any(|&blk_idx| has_free_run(&self.blocks[blk_idx], 0))
    }

    /// Bump-allocates `size` bytes (16B-aligned, `<= 8 KiB`) into the appropriate
    /// (`scan` or `noscan`) Immix pool during STW promotion or defragmentation.
    ///
    /// Automatically sets `object_start_bitmap` and marks the exact occupied lines
    /// in `line_mark_table`.
    pub fn alloc_for_promotion(
        &mut self,
        _stw: &StwGuard<'_>,
        size: usize,
        is_noscan: bool,
        va: &HeapVaLayout,
        cards: &CardTable,
    ) -> usize {
        debug_assert!(size >= 16 && size.is_multiple_of(16) && size <= IMMIX_BLOCK_SIZE);

        loop {
            // 1. Fast path: fits inside the current free line run of `active_block`.
            let pool = if is_noscan {
                &mut self.noscan_pool
            } else {
                &mut self.scan_pool
            };
            if let Some(blk_idx) = pool.active_block
                && pool.cursor + size <= pool.limit
            {
                let addr = pool.cursor;
                pool.cursor += size;
                let blk = &mut self.blocks[blk_idx];
                blk.set_object_start(addr);
                blk.mark_lines_for_promoted(addr, size);
                self.bytes_promoted_since_major += size;
                return addr;
            }

            // 2. Try finding the next contiguous run of `0` lines in `active_block`.
            let mut found_run = false;
            if let Some(blk_idx) = pool.active_block {
                let mut l = pool.next_line;
                let lines_needed = size.div_ceil(IMMIX_LINE_SIZE);
                let blk = &self.blocks[blk_idx];
                while l < LINES_PER_BLOCK {
                    // Skip marked lines.
                    while l < LINES_PER_BLOCK && blk.line_mark_table[l] != 0 {
                        l += 1;
                    }
                    let run_start = l;
                    while l < LINES_PER_BLOCK && blk.line_mark_table[l] == 0 {
                        l += 1;
                    }
                    let run_end = l;
                    if run_end - run_start >= lines_needed {
                        pool.cursor = blk.start_addr + (run_start << IMMIX_LINE_SHIFT);
                        pool.limit = blk.start_addr + (run_end << IMMIX_LINE_SHIFT);
                        pool.next_line = run_end;
                        found_run = true;
                        break;
                    }
                }
                if !found_run {
                    // Retire exhausted active block.
                    self.blocks[blk_idx].state = BlockState::Full;
                    pool.reset_active();
                }
            }
            if found_run {
                continue;
            }

            // 3. Acquire a recyclable block for this pool, or a fresh free block.
            let next_blk = {
                let pool = if is_noscan {
                    &mut self.noscan_pool
                } else {
                    &mut self.scan_pool
                };
                pool.recyclable.pop()
            };

            let blk_idx = if let Some(idx) = next_blk {
                idx
            } else {
                if self.free_blocks.is_empty() {
                    self.commit_chunk(va, cards);
                }
                let idx = self.free_blocks.pop().expect("free block available");
                let blk = &mut self.blocks[idx];
                if blk.pages_released {
                    va.va
                        .reclaim_physical_pages(blk.start_addr, IMMIX_BLOCK_SIZE);
                    blk.pages_released = false;
                }
                blk.is_noscan = is_noscan;
                idx
            };

            let blk = &mut self.blocks[blk_idx];
            blk.state = BlockState::InUse;
            let pool = if is_noscan {
                &mut self.noscan_pool
            } else {
                &mut self.scan_pool
            };
            pool.active_block = Some(blk_idx);
            pool.cursor = 0;
            pool.limit = 0;
            pool.next_line = 0;
        }
    }

    /// Allocates strictly into a **non-evacuating** fresh/free block during
    /// Major GC bounded defragmentation (never into an `Evacuating` block!).
    pub fn alloc_for_defrag(
        &mut self,
        stw: &StwGuard<'_>,
        size: usize,
        is_noscan: bool,
        va: &HeapVaLayout,
        cards: &CardTable,
    ) -> usize {
        // Ensure active block isn't an evacuating block (cleared before defrag starts).
        let addr = self.alloc_for_promotion(stw, size, is_noscan, va, cards);
        let idx = self.block_index(addr);
        // Mark the newly copied object in `mark_bitmap` too so sweep keeps it alive!
        self.blocks[idx].mark_object(addr, size);
        // Avoid double-counting `live_bytes` (already added by `mark_lines_for_promoted`).
        #[allow(clippy::cast_possible_truncation)]
        {
            self.blocks[idx].live_bytes = self.blocks[idx].live_bytes.saturating_sub(size as u32);
        }
        addr
    }

    /// Takes `count` empty blocks out of `free_blocks` for a parallel
    /// collection to promote into, committing chunks as needed so that
    /// `blocks` cannot grow while workers hold pointers into it. `None` if the
    /// Old-Gen budget cannot hold that many.
    pub fn take_free_blocks(
        &mut self,
        count: usize,
        va: &HeapVaLayout,
        cards: &CardTable,
    ) -> Option<Vec<usize>> {
        if self.available_free_blocks(va) < count {
            return None;
        }
        while self.free_blocks.len() < count {
            let before = self.free_blocks.len();
            self.commit_chunk(va, cards);
            if self.free_blocks.len() == before {
                return None;
            }
        }
        let taken = self.free_blocks.split_off(self.free_blocks.len() - count);
        for &idx in &taken {
            let blk = &mut self.blocks[idx];
            if blk.pages_released {
                va.va
                    .reclaim_physical_pages(blk.start_addr, IMMIX_BLOCK_SIZE);
                blk.pages_released = false;
            }
        }
        Some(taken)
    }

    /// Releases surplus empty blocks' physical RAM back to the OS while keeping
    /// a small warm reserve of free blocks for upcoming promotions.
    pub fn release_surplus_free_pages(&mut self, va: &HeapVaLayout) {
        let keep_warm = self.chunk_blocks.min(32);
        if self.free_blocks.len() <= keep_warm {
            return;
        }
        for &idx in &self.free_blocks[keep_warm..] {
            let blk = &mut self.blocks[idx];
            if !blk.pages_released {
                va.va
                    .release_physical_pages(blk.start_addr, IMMIX_BLOCK_SIZE);
                blk.pages_released = true;
            }
        }
    }
}

/// Maps an Old-Gen address to its block index (see [`ImmixSpace::block_indexer`]).
pub struct BlockIndexer(Vec<(usize, usize, usize)>);

impl BlockIndexer {
    #[inline]
    pub fn index(&self, addr: usize) -> usize {
        let &(start, _, first) = self
            .0
            .iter()
            .find(|&&(start, end, _)| addr >= start && addr < end)
            .expect("Old-Gen address in a committed range");
        first + ((addr - start) >> IMMIX_BLOCK_SHIFT)
    }
}

/// One worker's promotion cursors in a parallel collection: it bump-allocates
/// into whole empty blocks that it alone owns, taken from a shared reserve
/// (see [`ImmixSpace::take_free_blocks`]).
pub struct PromotionLab<'r> {
    blocks: *mut ImmixBlockMeta,
    reserve: &'r std::sync::Mutex<Vec<usize>>,
    scan: LabCursor,
    noscan: LabCursor,
    /// Blocks this worker filled and gave up, then the two it still holds.
    pub retired: Vec<usize>,
    pub promoted_bytes: usize,
}

#[derive(Default)]
struct LabCursor {
    block: Option<usize>,
    cursor: usize,
    limit: usize,
}

impl<'r> PromotionLab<'r> {
    /// # Safety
    ///
    /// `blocks` is `ImmixSpace::blocks.as_mut_ptr()`, which does not move
    /// while the lab is used, and every block in `reserve` is empty and given
    /// to only one lab.
    pub unsafe fn new(
        blocks: *mut ImmixBlockMeta,
        reserve: &'r std::sync::Mutex<Vec<usize>>,
    ) -> Self {
        Self {
            blocks,
            reserve,
            scan: LabCursor::default(),
            noscan: LabCursor::default(),
            retired: Vec::new(),
            promoted_bytes: 0,
        }
    }

    /// Room for a `size`-byte object (16-byte aligned, at most 8 KiB), with
    /// its start and lines recorded in its block. Panics if the reserve runs
    /// out, which its size rules out (see where it is taken).
    pub fn alloc(&mut self, size: usize, is_noscan: bool) -> usize {
        debug_assert!(size >= 16 && size.is_multiple_of(16) && size <= IMMIX_BLOCK_SIZE);
        let lab = if is_noscan {
            &mut self.noscan
        } else {
            &mut self.scan
        };
        if lab.block.is_none() || lab.cursor + size > lab.limit {
            if let Some(full) = lab.block.take() {
                self.retired.push(full);
            }
            let idx = self
                .reserve
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .pop()
                .expect("parallel GC promotion reserve is sized for the whole nursery");
            // SAFETY: the reserve gives each block to one lab only.
            let blk = unsafe { &mut *self.blocks.add(idx) };
            blk.is_noscan = is_noscan;
            blk.state = BlockState::InUse;
            lab.block = Some(idx);
            lab.cursor = blk.start_addr;
            lab.limit = blk.start_addr + IMMIX_BLOCK_SIZE;
        }
        let idx = lab.block.expect("lab has a block");
        let addr = lab.cursor;
        lab.cursor += size;
        // SAFETY: this lab owns the block.
        let blk = unsafe { &mut *self.blocks.add(idx) };
        blk.set_object_start(addr);
        blk.mark_lines_for_promoted(addr, size);
        self.promoted_bytes += size;
        addr
    }

    /// Continues filling a block an earlier lab left (see [`ImmixSpace::lab_tails`]).
    pub fn resume(&mut self, tail: LabTail) {
        let lab = if tail.is_noscan {
            &mut self.noscan
        } else {
            &mut self.scan
        };
        debug_assert!(lab.block.is_none());
        // SAFETY: the caller gives each tail to one lab only.
        let start = unsafe { (*self.blocks.add(tail.block)).start_addr };
        lab.block = Some(tail.block);
        lab.cursor = tail.cursor;
        lab.limit = start + IMMIX_BLOCK_SIZE;
    }

    /// The block holding `addr`, which this lab allocated.
    pub fn block_of(&self, addr: usize) -> *mut ImmixBlockMeta {
        let idx = [self.scan.block, self.noscan.block]
            .into_iter()
            .flatten()
            .find(|&i| {
                // SAFETY: this lab owns its blocks.
                let start = unsafe { (*self.blocks.add(i)).start_addr };
                addr >= start && addr < start + IMMIX_BLOCK_SIZE
            })
            .expect("address from this lab's current block");
        // SAFETY: as above.
        unsafe { self.blocks.add(idx) }
    }

    /// Ends the lab: the blocks it filled, the (up to two) it still holds, and
    /// the bytes it promoted.
    pub fn finish(self) -> (Vec<usize>, Vec<LabTail>, usize) {
        let tails = [(self.scan, false), (self.noscan, true)]
            .into_iter()
            .filter_map(|(lab, is_noscan)| {
                Some(LabTail {
                    block: lab.block?,
                    cursor: lab.cursor,
                    is_noscan,
                })
            })
            .collect();
        (self.retired, tails, self.promoted_bytes)
    }
}

// SAFETY: a lab is used by one worker at a time; the blocks it points into are
// its own (see `PromotionLab::new`).
unsafe impl Send for PromotionLab<'_> {}
