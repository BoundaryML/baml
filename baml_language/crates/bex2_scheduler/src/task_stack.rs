//! Task stacks for the stackless execution model.
//!
//! In the stackless model a task stack holds only compiled frames in plain
//! memory (see `WASM_BACKEND.md`, "Linear-memory frames"): no machine stack
//! pointer ever points into it, so it needs no guard pages, no `mmap`, and no
//! switch frame. Each stack is one 16-byte-aligned allocation from the global
//! allocator, acquired lazily when a task first runs and pooled for reuse when
//! the task completes.
//!
//! Frames hold no addresses of other frames, so a suspended task's stack can be
//! moved. Tasks start with [`INITIAL_STACK_USABLE`] bytes and the driver moves
//! them to a stack twice as large when they run out, up to the sizes in
//! `stack_size.rs`.
//!
//! This module replaces `stack.rs` under `cfg(stackless)` and offers the subset
//! of its API the scheduler uses, under the same names.

#[cfg(not(target_family = "wasm"))]
use std::alloc::{alloc, dealloc};
use std::{
    alloc::Layout,
    io,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use crate::stack_size::{DEFAULT_TASK_STACK_USABLE, MAIN_STACK_USABLE};

/// Size of the stack a task starts with (256 KiB).
pub const INITIAL_STACK_USABLE: usize = 256 * 1024;

/// Smallest task stack size accepted by [`set_task_stack_size`] (16 KiB).
pub const MIN_TASK_STACK_USABLE: usize = 16 * 1024;

/// Alignment of task stacks and of every frame on them.
pub const TASK_STACK_ALIGN: usize = 16;

/// Per-worker cache capacity of released stacks.
pub const LOCAL_STACK_CACHE_CAP: usize = 32;

/// Number of stacks the central pool keeps for reuse; further released stacks
/// are freed.
pub const MAX_POOLED_STACKS: usize = 64;

/// The size given to [`set_task_stack_size`], or 0.
static TASK_STACK_SIZE: AtomicUsize = AtomicUsize::new(0);

/// Sets the size of task stacks, which then do not grow. The size is rounded up to a multiple
/// of 16 and to at least [`MIN_TASK_STACK_USABLE`], and applies to root tasks
/// too; `None` restores the default sizes. Stacks already pooled keep their size
/// and are freed instead of reused once released.
pub fn set_task_stack_size(bytes: Option<usize>) {
    let size = bytes.map_or(0, |bytes| {
        bytes
            .max(MIN_TASK_STACK_USABLE)
            .next_multiple_of(TASK_STACK_ALIGN)
    });
    TASK_STACK_SIZE.store(size, Ordering::Relaxed);
}

/// The size of new task stacks. An explicit size is allocated at once, so that
/// any frame that fits it can run as a task's first.
#[inline]
pub fn task_stack_usable_bytes() -> usize {
    match TASK_STACK_SIZE.load(Ordering::Relaxed) {
        0 => INITIAL_STACK_USABLE,
        size => size,
    }
}

/// The size a task's stack may grow to (see [`set_task_stack_size`]).
#[inline]
pub fn max_stack_usable_bytes(is_root: bool) -> usize {
    match TASK_STACK_SIZE.load(Ordering::Relaxed) {
        0 if is_root => MAIN_STACK_USABLE,
        0 => DEFAULT_TASK_STACK_USABLE,
        size => size,
    }
}

/// One task stack: `usable_size` bytes at a 16-byte-aligned address. Frames
/// grow down from [`Self::stack_hi`] towards [`Self::stack_limit`].
pub struct BexTaskStack {
    base: *mut u8,
    usable_size: usize,
}

// SAFETY: the stack is plain memory exclusively owned by one task or the pool.
unsafe impl Send for BexTaskStack {}
// SAFETY: as above; shared references expose only addresses.
unsafe impl Sync for BexTaskStack {}

impl BexTaskStack {
    fn layout(usable_bytes: usize) -> io::Result<Layout> {
        Layout::from_size_align(usable_bytes, TASK_STACK_ALIGN)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))
    }

    /// Allocates a stack of `usable_bytes` (a positive multiple of 16).
    pub fn try_allocate(usable_bytes: usize) -> io::Result<Self> {
        debug_assert!(usable_bytes > 0 && usable_bytes.is_multiple_of(TASK_STACK_ALIGN));
        let layout = Self::layout(usable_bytes)?;
        #[cfg(target_family = "wasm")]
        let base = wasm_stacks::take(layout.size());
        #[cfg(not(target_family = "wasm"))]
        // SAFETY: `layout` has a non-zero size.
        let base = unsafe { alloc(layout) };
        if base.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::OutOfMemory,
                "task stack allocation failed",
            ));
        }
        Ok(Self {
            base,
            usable_size: usable_bytes,
        })
    }

    /// Allocates a stack, panicking if the allocator fails.
    pub fn allocate(usable_bytes: usize) -> Self {
        Self::try_allocate(usable_bytes).expect("failed allocating task stack")
    }

    /// Lowest address of the stack.
    #[inline]
    pub fn stack_lo(&self) -> *mut u8 {
        self.base
    }

    /// One past the highest address: the stack base of the frame chain.
    #[inline]
    pub fn stack_hi(&self) -> *mut u8 {
        self.base.wrapping_add(self.usable_size)
    }

    /// The lowest address a frame may start at (`worker.stack_limit`).
    #[inline]
    pub fn stack_limit(&self) -> *mut u8 {
        self.base
    }

    /// Size of the stack in bytes.
    #[inline]
    pub fn usable_size(&self) -> usize {
        self.usable_size
    }
}

impl Drop for BexTaskStack {
    fn drop(&mut self) {
        #[cfg(target_family = "wasm")]
        wasm_stacks::give_back(self.base, self.usable_size);
        #[cfg(not(target_family = "wasm"))]
        if let Ok(layout) = Self::layout(self.usable_size) {
            // SAFETY: `base` was allocated with this layout in `try_allocate`.
            unsafe { dealloc(self.base, layout) };
        }
    }
}

/// Task stacks on wasm, taken directly from `memory.grow` in chunks of
/// several stacks and kept on per-size free lists.
///
/// Through the Rust allocator (dlmalloc), every 256 KiB stack is a separate
/// `memory.grow` and a new allocator segment: allocating and freeing
/// thousands of stacks took time quadratic in their number, and once the
/// stacks had used up the 4 GiB address space, the next small Rust
/// allocation anywhere in the runtime aborted the module. Here stacks stop
/// being created [`RESERVE_PAGES`] before the end of the address space, so
/// that running out of stacks is the clean `failed to allocate task stack`
/// error and the rest of the runtime can still allocate.
#[cfg(target_family = "wasm")]
mod wasm_stacks {
    use std::sync::Mutex;

    use bex2_heap::va_arena::WASM_PAGE_SIZE;

    use super::INITIAL_STACK_USABLE;

    /// Initial stacks obtained per `memory.grow` (2 × 256 KiB = 512 KiB per chunk instead of
    /// 4 MiB). Grown stacks are obtained one at a time.
    const STACKS_PER_CHUNK: usize = 2;

    /// Pages of address space left to the rest of the runtime (64 MiB).
    const RESERVE_PAGES: usize = 1024;

    /// Largest number of pages a wasm32 memory can have.
    const MAX_PAGES: usize = 65_536;

    /// Free stacks by size: `(size, addresses)`.
    static FREE: Mutex<Vec<(usize, Vec<usize>)>> = Mutex::new(Vec::new());

    fn grow(pages: usize) -> Option<usize> {
        if core::arch::wasm32::memory_size(0).saturating_add(pages) > MAX_PAGES - RESERVE_PAGES {
            return None;
        }
        let previous = core::arch::wasm32::memory_grow(0, pages);
        if previous == usize::MAX {
            return None;
        }
        previous.checked_mul(WASM_PAGE_SIZE)
    }

    /// A stack of `size` bytes (a multiple of 16), or null.
    pub(super) fn take(size: usize) -> *mut u8 {
        let mut free = FREE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let idx = match free.iter().position(|(s, _)| *s == size) {
            Some(i) => i,
            None => {
                free.push((size, Vec::new()));
                free.len() - 1
            }
        };
        let list = &mut free[idx].1;
        if let Some(addr) = list.pop() {
            return addr as *mut u8;
        }
        // Grown memory is page aligned, so every stack in a chunk is 16-byte
        // aligned.
        let chunk = if size > INITIAL_STACK_USABLE {
            1
        } else {
            STACKS_PER_CHUNK
        };
        for count in [chunk, 1] {
            let Some(bytes) = size.checked_mul(count) else {
                continue;
            };
            let pages = bytes.div_ceil(WASM_PAGE_SIZE);
            if let Some(start) = grow(pages) {
                list.extend((1..count).rev().map(|i| start + i * size));
                return start as *mut u8;
            }
        }
        std::ptr::null_mut()
    }

    /// Returns a stack from [`take`] for reuse.
    pub(super) fn give_back(base: *mut u8, size: usize) {
        let mut free = FREE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match free.iter_mut().find(|(s, _)| *s == size) {
            Some((_, list)) => list.push(base as usize),
            None => free.push((size, vec![base as usize])),
        }
    }
}

/// Pool of released task stacks of the current size.
pub struct TaskStackPool {
    free: Mutex<Vec<BexTaskStack>>,
}

impl TaskStackPool {
    /// Creates an empty pool. The arguments mirror the native pool's
    /// constructor; the stack size is read from [`task_stack_usable_bytes`]
    /// whenever a stack is allocated.
    pub fn new(_standard_usable: usize, _max_workers: usize) -> Self {
        Self {
            free: Mutex::new(Vec::new()),
        }
    }

    fn fresh() -> io::Result<BexTaskStack> {
        BexTaskStack::try_allocate(task_stack_usable_bytes())
    }

    /// Takes a pooled stack of the current size, or allocates one.
    pub fn try_acquire_task_stack(&self) -> io::Result<BexTaskStack> {
        let size = task_stack_usable_bytes();
        let mut free = self
            .free
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while let Some(stack) = free.pop() {
            if stack.usable_size == size {
                return Ok(stack);
            }
        }
        drop(free);
        Self::fresh()
    }

    /// As [`Self::try_acquire_task_stack`], panicking on allocation failure.
    pub fn acquire_task_stack(&self) -> BexTaskStack {
        self.try_acquire_task_stack()
            .expect("failed acquiring task stack")
    }

    /// Takes a stack from the worker-local cache `local`, then from the pool.
    pub fn try_acquire_for_worker(
        &self,
        local: &mut Vec<BexTaskStack>,
    ) -> io::Result<BexTaskStack> {
        let size = task_stack_usable_bytes();
        while let Some(stack) = local.pop() {
            if stack.usable_size == size {
                return Ok(stack);
            }
        }
        self.try_acquire_task_stack()
    }

    /// The stack of a root task: the same kind of stack as any other task.
    pub fn allocate_main_stack(&self) -> BexTaskStack {
        self.acquire_task_stack()
    }

    /// Returns `stack` to the pool, or frees it if the pool is full or its
    /// size is no longer current.
    pub fn release(&self, stack: BexTaskStack) {
        if stack.usable_size != task_stack_usable_bytes() {
            return;
        }
        let mut free = self
            .free
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if free.len() < MAX_POOLED_STACKS {
            free.push(stack);
        }
    }

    /// Returns `stack` to the worker-local cache `local`, spilling to the pool
    /// when the cache is full.
    pub fn release_for_worker(&self, local: &mut Vec<BexTaskStack>, stack: BexTaskStack) {
        if stack.usable_size != task_stack_usable_bytes() {
            return;
        }
        if local.len() < LOCAL_STACK_CACHE_CAP {
            local.push(stack);
        } else {
            self.release(stack);
        }
    }

    /// Moves up to `count` stacks from `local` to the pool.
    pub fn spill_worker_cache(&self, local: &mut Vec<BexTaskStack>, count: usize) {
        for _ in 0..count {
            let Some(stack) = local.pop() else {
                break;
            };
            self.release(stack);
        }
    }

    /// Number of stacks held by the pool.
    pub fn pooled_count(&self) -> usize {
        self.free
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }
}

impl Default for TaskStackPool {
    fn default() -> Self {
        Self::new(task_stack_usable_bytes(), 1)
    }
}

/// Name shared with the native pool, so scheduler code is the same in both models.
pub type BexStackArenaPool = TaskStackPool;
/// Name shared with the native pool.
pub type StackPool = TaskStackPool;
