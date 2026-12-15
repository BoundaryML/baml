//! Immix Old-Gen space: 32 KiB blocks divided into 256 × 128-byte lines,
//! split into `scan_blocks` (pointer-bearing) and `noscan_blocks` (pointer-free
//! leaves), with side bitmaps (`object_start_bitmap`, `mark_bitmap`,
//! `line_mark_table`) and bounded opportunistic defragmentation.
//!
//! Zero header bits are added to `bex2_heap_types::ObjectHeader`!

use crate::{
    card_table::{CARD_CLEAN, CardTable},
    proofs::StwGuard,
    va_arena::HeapVaLayout,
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
        for l in first_line..=last_line {
            self.line_mark_table[l] = 1;
        }
        #[allow(clippy::cast_possible_truncation)]
        {
            self.live_bytes = self.live_bytes.saturating_add(size as u32);
        }
        true
    }

    /// Marks exact lines `[first_line ..= last_line]` occupied by a newly
    /// promoted object at `[addr, addr + size)`.
    #[inline]
    pub fn mark_lines_for_promoted(&mut self, addr: usize, size: usize) {
        let first_line = (addr - self.start_addr) >> IMMIX_LINE_SHIFT;
        let last_line = (addr + size - 1 - self.start_addr) >> IMMIX_LINE_SHIFT;
        for l in first_line..=last_line {
            self.line_mark_table[l] = 1;
        }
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

/// Immix Old-Gen space managing `[old_base, old_end)` in 32 KiB blocks
/// (or demand-grown 1 MiB chunks on wasm32).
pub struct ImmixSpace {
    pub old_base: usize,
    pub old_end: usize,
    /// Demand-grown chunks on wasm32: `(reservation, first_block_idx)`.
    #[cfg(target_family = "wasm")]
    wasm_chunks: Vec<(crate::va_arena::VaReservation, usize)>,
    #[cfg(target_family = "wasm")]
    wasm_max_blocks: usize,
    /// Number of blocks committed per OS chunk (64 = 2 MiB for standard heaps, 8 = 256 KiB for compact).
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
}

impl ImmixSpace {
    pub fn new(old_base: usize, old_end: usize, compact: bool) -> Self {
        debug_assert_eq!(old_base & (IMMIX_BLOCK_SIZE - 1), 0);
        debug_assert_eq!(old_end & (IMMIX_BLOCK_SIZE - 1), 0);
        Self {
            old_base,
            old_end,
            #[cfg(target_family = "wasm")]
            wasm_chunks: Vec::new(),
            #[cfg(target_family = "wasm")]
            wasm_max_blocks: crate::va_arena::max_heap_bytes()
                .max(crate::va_arena::WASM_MIN_MAX_HEAP_BYTES)
                >> IMMIX_BLOCK_SHIFT,
            chunk_blocks: if compact {
                8
            } else if cfg!(target_family = "wasm") {
                32 // 1 MiB per demand-grown wasm chunk
            } else {
                64
            },
            blocks: Vec::new(),
            free_blocks: Vec::new(),
            scan_pool: ImmixPool::new(false),
            noscan_pool: ImmixPool::new(true),
            bytes_promoted_since_major: 0,
            live_bytes_after_major: 0,
            total_defrag_blocks: 0,
        }
    }

    #[inline]
    pub fn contains(&self, addr: usize) -> bool {
        #[cfg(target_family = "wasm")]
        {
            self.wasm_chunks
                .iter()
                .any(|(r, _)| addr >= r.base && addr < r.base + r.len)
        }
        #[cfg(not(target_family = "wasm"))]
        {
            addr >= self.old_base && addr < self.old_end
        }
    }

    #[inline]
    pub fn committed_end(&self) -> usize {
        self.old_base + self.blocks.len() * IMMIX_BLOCK_SIZE
    }

    /// Returns all committed `[start, end)` Old-Gen address ranges whose cards
    /// should be cleaned after a Major GC.
    pub fn committed_ranges(&self) -> Vec<(usize, usize)> {
        #[cfg(target_family = "wasm")]
        {
            self.wasm_chunks
                .iter()
                .map(|(r, _)| (r.base, r.base + r.len))
                .collect()
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let committed_end = self.committed_end();
            if committed_end > self.old_base {
                vec![(self.old_base, committed_end)]
            } else {
                Vec::new()
            }
        }
    }

    #[inline]
    pub fn committed_bytes(&self) -> usize {
        self.blocks.len() * IMMIX_BLOCK_SIZE
    }

    /// Maximum number of 32 KiB blocks addressable in Old-Gen.
    #[inline]
    pub fn max_blocks(&self) -> usize {
        #[cfg(target_family = "wasm")]
        {
            self.wasm_max_blocks
        }
        #[cfg(not(target_family = "wasm"))]
        {
            (self.old_end - self.old_base) >> IMMIX_BLOCK_SHIFT
        }
    }

    /// Total free + uncommitted blocks still available before VA exhaustion.
    #[inline]
    pub fn available_free_blocks(&self, va: &HeapVaLayout) -> usize {
        #[cfg(target_family = "wasm")]
        {
            (va.wasm_remaining_bytes() >> IMMIX_BLOCK_SHIFT).saturating_add(self.free_blocks.len())
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let _ = va;
            self.max_blocks()
                .saturating_sub(self.blocks.len())
                .saturating_add(self.free_blocks.len())
        }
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
        #[cfg(target_family = "wasm")]
        {
            let (r, first_idx) = self
                .wasm_chunks
                .iter()
                .find(|(r, _)| addr >= r.base && addr < r.base + r.len)
                .expect("Old-Gen address outside any wasm Immix chunk");
            first_idx + ((addr - r.base) >> IMMIX_BLOCK_SHIFT)
        }
        #[cfg(not(target_family = "wasm"))]
        {
            debug_assert!(addr >= self.old_base && addr < self.committed_end());
            (addr - self.old_base) >> IMMIX_BLOCK_SHIFT
        }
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
        #[cfg(target_family = "wasm")]
        let (chunk_start, add) = {
            let avail_blocks = va.wasm_remaining_bytes() >> IMMIX_BLOCK_SHIFT;
            let add = self.chunk_blocks.min(avail_blocks);
            if add == 0 {
                crate::va_arena::heap_exhausted(
                    "old generation",
                    format_args!("{cur} blocks in use"),
                );
            }
            let chunk_len = add * IMMIX_BLOCK_SIZE;
            let Some(res) = va.try_reserve_wasm_old_chunk(chunk_len, IMMIX_BLOCK_SIZE) else {
                crate::va_arena::heap_exhausted(
                    "old generation",
                    format_args!("{cur} blocks in use; linear memory growth failed"),
                );
            };
            let base = res.base;
            cards.commit_for_heap_range(base, chunk_len, CARD_CLEAN);
            self.wasm_chunks.push((res, cur));
            (base, add)
        };
        #[cfg(not(target_family = "wasm"))]
        let (chunk_start, add) = {
            let max_blocks = (self.old_end - self.old_base) >> IMMIX_BLOCK_SHIFT;
            if cur >= max_blocks {
                crate::va_arena::heap_exhausted(
                    "old generation",
                    format_args!("{max_blocks} blocks in use"),
                );
            }
            let add = self.chunk_blocks.min(max_blocks - cur);
            let chunk_start = self.old_base + cur * IMMIX_BLOCK_SIZE;
            let chunk_len = add * IMMIX_BLOCK_SIZE;
            va.va.commit(chunk_start, chunk_len);
            cards.commit_for_heap_range(chunk_start, chunk_len, CARD_CLEAN);
            (chunk_start, add)
        };

        self.blocks.reserve(add);
        for i in 0..add {
            let addr = chunk_start + i * IMMIX_BLOCK_SIZE;
            self.blocks.push(ImmixBlockMeta::new(addr));
        }
        // Push in reverse so lowest-addressed blocks pop first.
        for i in (0..add).rev() {
            self.free_blocks.push(cur + i);
        }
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
