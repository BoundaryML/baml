//! 512-byte flat conditional card table (`dirty = 0x00`, `clean = 0xFF`).
//!
//! - Uses `HotSpot`'s `dirty = 0x00` convention so ARM64 writes dirty cards with
//!   the zero register (`strb wzr, [x_ct, x_idx]`) without materializing an immediate.
//! - Uses .NET's conditional read-before-write (`if card != 0x00 { card = 0x00 }`)
//!   to eliminate cross-core MESI cache-line ping-pong on hot Old-Gen cards.
//! - Nursery card pages are pre-initialized to `0x00` and never scanned/cleared,
//!   so writes into Nursery objects hit `cbz` and NEVER execute a store!
//! - On wasm32, the card table covers `[0, current_cap)` dynamically in a
//!   growable byte vector starting at 16 KiB (covering 8 MiB of linear memory)
//!   so `bias == vec.as_ptr()` and demand-grown chunks never waste memory.

#[cfg(target_family = "wasm")]
use std::sync::atomic::{AtomicPtr, AtomicUsize};
use std::sync::{
    Mutex,
    atomic::{AtomicU8, Ordering},
};

pub use bex2_heap_types::{CARD_DIRTY, CARD_SHIFT};

use crate::proofs::StwGuard;
#[cfg(not(target_family = "wasm"))]
use crate::{space::os_page_size, va_arena::VaReservation};

/// Byte coverage of a single card table entry (512 bytes).
pub const CARD_SIZE: usize = 1 << CARD_SHIFT;
/// Card value indicating no slot in the 512B region points into Nursery.
pub const CARD_CLEAN: u8 = 0xFF;

/// Flat 512-byte card table covering the managed heap.
#[cfg(not(target_family = "wasm"))]
pub struct CardTable {
    va: VaReservation,
    heap_base: usize,
    heap_end: usize,
    /// Biased pointer: `card_ptr(addr) == bias.wrapping_add(addr >> CARD_SHIFT)`.
    bias: *mut u8,
    /// Per-OS-page commit tracking for `va` so committing overlapping heap chunks
    /// initializes newly committed card pages once without clobbering existing dirty cards.
    committed_pages: Mutex<Vec<bool>>,
    page_size: usize,
}

/// Dynamic flat 512-byte card table on wasm32 covering `[0, card_len * 512)`.
#[cfg(target_family = "wasm")]
pub struct CardTable {
    table: Mutex<Vec<u8>>,
    /// Equal to `table.as_mut_ptr()` (since `heap_base == 0`).
    bias: AtomicPtr<u8>,
    /// Current `table.len()` in cards.
    card_len: AtomicUsize,
}

unsafe impl Send for CardTable {}
unsafe impl Sync for CardTable {}

impl CardTable {
    /// Reserves a lazy card table covering `[heap_base, heap_base + heap_va_len)`.
    #[cfg(not(target_family = "wasm"))]
    pub fn new(heap_base: usize, heap_va_len: usize) -> Self {
        debug_assert_eq!(heap_base & (CARD_SIZE - 1), 0);
        debug_assert_eq!(heap_va_len & (CARD_SIZE - 1), 0);
        let page_size = os_page_size();
        let card_bytes = heap_va_len >> CARD_SHIFT;
        let va = VaReservation::reserve(card_bytes, page_size);
        let num_pages = va.len.div_ceil(page_size);
        let bias = (va.base).wrapping_sub(heap_base >> CARD_SHIFT) as *mut u8;
        Self {
            va,
            heap_base,
            heap_end: heap_base + heap_va_len,
            bias,
            committed_pages: Mutex::new(vec![false; num_pages]),
            page_size,
        }
    }

    /// Creates a growable card table on wasm32 starting at 16 KiB (covering 8 MiB).
    #[cfg(target_family = "wasm")]
    pub fn new(_heap_base: usize, _heap_va_len: usize) -> Self {
        const INITIAL_CARDS: usize = 16 * 1024; // covers 8 MiB of linear memory
        let mut table = vec![CARD_CLEAN; INITIAL_CARDS];
        let ptr = table.as_mut_ptr();
        Self {
            bias: AtomicPtr::new(ptr),
            card_len: AtomicUsize::new(INITIAL_CARDS),
            table: Mutex::new(table),
        }
    }

    /// Biased card-table base pointer stored in `MutatorHeader::card_table_bias`.
    ///
    /// For any managed `addr`, `bias.wrapping_add(addr >> 9)` addresses the
    /// 1-byte card covering `addr`.
    #[inline]
    pub fn bias_ptr(&self) -> *mut u8 {
        #[cfg(not(target_family = "wasm"))]
        {
            self.bias
        }
        #[cfg(target_family = "wasm")]
        {
            self.bias.load(Ordering::Acquire)
        }
    }

    #[inline]
    fn addr_in_bounds(&self, addr: usize) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            addr >= self.heap_base && addr < self.heap_end
        }
        #[cfg(target_family = "wasm")]
        {
            (addr >> CARD_SHIFT) < self.card_len.load(Ordering::Acquire)
        }
    }

    #[inline]
    fn range_in_bounds(&self, start: usize, end: usize) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            start >= self.heap_base && end <= self.heap_end
        }
        #[cfg(target_family = "wasm")]
        {
            let _ = start;
            end == 0 || ((end - 1) >> CARD_SHIFT) < self.card_len.load(Ordering::Acquire)
        }
    }

    /// Commits any uncommitted card-table backing covering heap range
    /// `[heap_addr, heap_addr + heap_len)` and fills newly committed cards with
    /// `init_value` (`CARD_DIRTY` for Nursery, `CARD_CLEAN` for Old-Gen & LOS).
    pub fn commit_for_heap_range(&self, heap_addr: usize, heap_len: usize, init_value: u8) {
        if heap_len == 0 {
            return;
        }
        #[cfg(not(target_family = "wasm"))]
        {
            debug_assert!(heap_addr >= self.heap_base && heap_addr + heap_len <= self.heap_end);
            let card_start = (heap_addr - self.heap_base) >> CARD_SHIFT;
            let card_end = (heap_addr + heap_len - 1 - self.heap_base) >> CARD_SHIFT;
            let first_page = card_start / self.page_size;
            let last_page = card_end / self.page_size;

            let mut committed = self.committed_pages.lock().unwrap();
            for p in first_page..=last_page {
                if !committed[p] {
                    let page_addr = self.va.base + p * self.page_size;
                    self.va.commit(page_addr, self.page_size);
                    unsafe {
                        std::ptr::write_bytes(page_addr as *mut u8, init_value, self.page_size);
                    }
                    committed[p] = true;
                }
            }
        }
        #[cfg(target_family = "wasm")]
        {
            let card_start = heap_addr >> CARD_SHIFT;
            let card_end = (heap_addr + heap_len - 1) >> CARD_SHIFT;
            let mut table = self
                .table
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if card_end >= table.len() {
                let new_len = (card_end + 1).next_power_of_two();
                table.resize(new_len, CARD_CLEAN);
                self.bias.store(table.as_mut_ptr(), Ordering::Release);
                self.card_len.store(new_len, Ordering::Release);
            }
            table[card_start..=card_end].fill(init_value);
        }
    }

    /// Conditional card mark for a single heap slot address `addr`.
    #[inline]
    pub fn dirty_card(&self, addr: usize) {
        if !self.addr_in_bounds(addr) {
            return;
        }
        unsafe { bex2_heap_types::dirty_card_atomic(self.bias_ptr(), addr) };
    }

    /// Marks every 512B card overlapping `[start, start + len)` dirty.
    #[inline]
    pub fn dirty_range(&self, start: usize, len: usize) {
        if len == 0 || !self.range_in_bounds(start, start + len) {
            return;
        }
        let bias = self.bias_ptr();
        let first = start >> CARD_SHIFT;
        let last = (start + len - 1) >> CARD_SHIFT;
        for card_idx in first..=last {
            let ptr = bias.wrapping_add(card_idx);
            let atom = unsafe { AtomicU8::from_ptr(ptr) };
            if atom.load(Ordering::Relaxed) != CARD_DIRTY {
                atom.store(CARD_DIRTY, Ordering::Relaxed);
            }
        }
    }

    /// Reads the raw card byte for `addr` (STW / verifier use).
    #[inline]
    pub fn get_card(&self, addr: usize) -> u8 {
        debug_assert!(self.addr_in_bounds(addr));
        let ptr = self.bias_ptr().wrapping_add(addr >> CARD_SHIFT);
        unsafe { *ptr }
    }

    /// Sets the card for `card_start_addr` to `CARD_CLEAN` (STW only).
    #[inline]
    pub fn clean_card(&self, _stw: &StwGuard<'_>, card_start_addr: usize) {
        debug_assert!(self.addr_in_bounds(card_start_addr));
        let ptr = self.bias_ptr().wrapping_add(card_start_addr >> CARD_SHIFT);
        unsafe { *ptr = CARD_CLEAN };
    }

    /// Re-dirties the card for `card_start_addr` during STW (e.g., when a
    /// scanned card still holds a pointer to a Nursery survivor).
    #[inline]
    pub fn mark_card_dirty_stw(&self, _stw: &StwGuard<'_>, card_start_addr: usize) {
        debug_assert!(self.addr_in_bounds(card_start_addr));
        let ptr = self.bias_ptr().wrapping_add(card_start_addr >> CARD_SHIFT);
        unsafe { *ptr = CARD_DIRTY };
    }

    /// Clears all cards covering `[start_addr, end_addr)` to `CARD_CLEAN` (STW only).
    pub fn clean_range(&self, _stw: &StwGuard<'_>, start_addr: usize, end_addr: usize) {
        if start_addr >= end_addr {
            return;
        }
        debug_assert!(self.range_in_bounds(start_addr, end_addr));
        let first = start_addr >> CARD_SHIFT;
        let last = (end_addr - 1) >> CARD_SHIFT;
        let ptr = self.bias_ptr().wrapping_add(first);
        unsafe {
            std::ptr::write_bytes(ptr, CARD_CLEAN, last - first + 1);
        }
    }

    /// Visits every dirty (`!= CARD_CLEAN`) 512B card inside `[start_addr, end_addr)`
    /// using 8-card `u64` word skipping (`word == u64::MAX` skips 4 KiB at once).
    ///
    /// Passes each dirty card's aligned heap start address `card_start_addr` to `f`.
    #[inline]
    pub fn for_each_dirty_card_in(
        &self,
        _stw: &StwGuard<'_>,
        start_addr: usize,
        end_addr: usize,
        mut f: impl FnMut(usize),
    ) {
        if start_addr >= end_addr {
            return;
        }
        debug_assert!(self.range_in_bounds(start_addr, end_addr));
        let mut bias = self.bias_ptr();
        let mut idx = start_addr >> CARD_SHIFT;
        let end_idx = (end_addr + CARD_SIZE - 1) >> CARD_SHIFT;

        // Prefix until 8-byte aligned card pointer.
        while idx < end_idx && (bias.wrapping_add(idx) as usize) & 7 != 0 {
            if unsafe { *bias.wrapping_add(idx) } != CARD_CLEAN {
                f(idx << CARD_SHIFT);
                // Callback promotion can commit a new chunk and reallocate the
                // wasm card-table Vec; refresh `bias` after every callback.
                bias = self.bias_ptr();
            }
            idx += 1;
        }

        // Fast path: 8 cards (4 KiB of heap) per `u64` load!
        while idx + 8 <= end_idx {
            let word = unsafe { bias.wrapping_add(idx).cast::<u64>().read_unaligned() };
            if word != u64::MAX {
                for b in 0..8 {
                    if unsafe { *bias.wrapping_add(idx + b) } != CARD_CLEAN {
                        f((idx + b) << CARD_SHIFT);
                        bias = self.bias_ptr();
                    }
                }
            }
            idx += 8;
        }

        // Suffix.
        while idx < end_idx {
            if unsafe { *bias.wrapping_add(idx) } != CARD_CLEAN {
                f(idx << CARD_SHIFT);
                bias = self.bias_ptr();
            }
            idx += 1;
        }
    }
}
