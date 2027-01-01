//! Task stacks for the stackless execution model.
//!
//! In the stackless model a task stack holds only compiled frames in plain
//! memory (see `WASM_BACKEND.md`, "Linear-memory frames"): no machine stack
//! pointer ever points into it, so it needs no guard pages, no `mmap`, and no
//! switch frame. A task gets its stack when it first runs and gives it back
//! when it completes.
//!
//! Frames hold no addresses of other frames, so a suspended task's stack can be
//! moved. Tasks start with [`INITIAL_STACK_USABLE`] bytes and the driver moves
//! them to a stack twice as large when they run out, up to the sizes in
//! `stack_size.rs`.
//!
//! This module replaces `stack.rs` under `cfg(stackless)` and offers the subset
//! of its API the scheduler uses, under the same names.

use std::{
    io,
    sync::atomic::{AtomicUsize, Ordering},
};

use crate::stack_size::{DEFAULT_TASK_STACK_USABLE, MAIN_STACK_USABLE};

/// Size of the stack a task starts with (256 KiB).
pub(crate) const INITIAL_STACK_USABLE: usize = 256 * 1024;

pub(crate) const MIN_TASK_STACK_USABLE: usize = 16 * 1024;

pub(crate) const TASK_STACK_ALIGN: usize = 16;

/// Workers keep no stacks for themselves: there is one free list for all.
pub(crate) const LOCAL_STACK_CACHE_CAP: usize = 0;

/// The size given to [`set_task_stack_size`], or 0.
static TASK_STACK_SIZE: AtomicUsize = AtomicUsize::new(0);

/// Sets the size of task stacks handed out from now on, for root tasks too. They then do not
/// grow. The size is rounded up to a multiple of 16 and to at least
/// [`MIN_TASK_STACK_USABLE`]. `None` restores the default sizes.
pub(crate) fn set_task_stack_size(bytes: Option<usize>) {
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
pub(crate) fn task_stack_usable_bytes() -> usize {
    match TASK_STACK_SIZE.load(Ordering::Relaxed) {
        0 => INITIAL_STACK_USABLE,
        size => size,
    }
}

/// The size a task's stack, or a program's main stack, may grow to (see
/// [`set_task_stack_size`]).
#[inline]
pub(crate) fn max_stack_usable_bytes(is_main: bool) -> usize {
    match TASK_STACK_SIZE.load(Ordering::Relaxed) {
        0 if is_main => MAIN_STACK_USABLE,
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

// SAFETY: the stack is plain memory exclusively owned by one task.
unsafe impl Send for BexTaskStack {}
// SAFETY: as above; shared references expose only addresses.
unsafe impl Sync for BexTaskStack {}

impl BexTaskStack {
    /// Takes a stack of `usable_bytes` (a positive multiple of 16).
    pub fn try_allocate(usable_bytes: usize) -> io::Result<Self> {
        debug_assert!(usable_bytes > 0 && usable_bytes.is_multiple_of(TASK_STACK_ALIGN));
        let base = memory::take(usable_bytes);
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

    /// Allocates a stack, panicking if there is no memory for it.
    pub fn allocate(usable_bytes: usize) -> Self {
        Self::try_allocate(usable_bytes).expect("failed allocating task stack")
    }

    #[inline]
    pub fn stack_lo(&self) -> *mut u8 {
        self.base
    }

    #[inline]
    pub fn stack_hi(&self) -> *mut u8 {
        self.base.wrapping_add(self.usable_size)
    }

    #[inline]
    pub fn stack_limit(&self) -> *mut u8 {
        self.base
    }

    #[inline]
    pub fn usable_size(&self) -> usize {
        self.usable_size
    }
}

impl Drop for BexTaskStack {
    fn drop(&mut self) {
        memory::give_back(self.base, self.usable_size);
    }
}

/// Memory for task stacks on native targets, which run this model only in tests:
/// the Rust allocator.
#[cfg(not(target_family = "wasm"))]
mod memory {
    use std::{
        alloc::{Layout, alloc, dealloc},
        ptr,
    };

    use super::TASK_STACK_ALIGN;

    /// A stack of `size` bytes, or null.
    pub(super) fn take(size: usize) -> *mut u8 {
        Layout::from_size_align(size, TASK_STACK_ALIGN).map_or(ptr::null_mut(), |layout| {
            // SAFETY: stacks have a non-zero size.
            unsafe { alloc(layout) }
        })
    }

    /// Frees a stack from [`take`].
    pub(super) fn give_back(base: *mut u8, size: usize) {
        if let Ok(layout) = Layout::from_size_align(size, TASK_STACK_ALIGN) {
            // SAFETY: `take` allocated it with this layout.
            unsafe { dealloc(base, layout) };
        }
    }
}

/// Memory for task stacks on wasm, taken directly from `memory.grow` in chunks of
/// two stacks (grown ones one at a time) and kept on a free list per size.
///
/// Through the Rust allocator (dlmalloc), every 256 KiB stack is a separate
/// `memory.grow` and a new allocator segment: allocating and freeing
/// thousands of stacks took time quadratic in their number, and once the
/// stacks had used up the 4 GiB address space, the next small Rust
/// allocation anywhere in the runtime aborted the module. Here stacks stop
/// being created `RESERVE_PAGES` before the end of the address space, so
/// that running out of stacks is the clean `failed to allocate task stack`
/// error and the rest of the runtime can still allocate.
#[cfg(target_family = "wasm")]
mod memory {
    use std::{collections::BTreeMap, sync::Mutex};

    use bex2_heap::va_arena::WASM_PAGE_SIZE;

    use super::INITIAL_STACK_USABLE;

    const RESERVE_PAGES: usize = 1024;

    const MAX_PAGES: usize = 65_536;

    /// Addresses of free stacks by size.
    static FREE: Mutex<BTreeMap<usize, Vec<usize>>> = Mutex::new(BTreeMap::new());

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

    pub(super) fn take(size: usize) -> *mut u8 {
        let mut free = FREE.lock().unwrap();
        let list = free.entry(size).or_default();
        if let Some(addr) = list.pop() {
            return addr as *mut u8;
        }
        // Grown memory is page aligned, so every stack in a chunk is 16-byte
        // aligned.
        let chunk = |count: usize| grow(size.checked_mul(count)?.div_ceil(WASM_PAGE_SIZE));
        if size <= INITIAL_STACK_USABLE
            && let Some(start) = chunk(2)
        {
            list.push(start + size);
            return start as *mut u8;
        }
        chunk(1).map_or(std::ptr::null_mut(), |start| start as *mut u8)
    }

    pub(super) fn give_back(base: *mut u8, size: usize) {
        let mut free = FREE.lock().unwrap();
        free.entry(size).or_default().push(base as usize);
    }
}

/// Stands in for the pool of the native model. A stack that is dropped is already
/// free for reuse, so this holds none.
pub struct BexStackArenaPool;

impl BexStackArenaPool {
    /// The arguments are those of the native pool. The stack size is read from
    /// [`task_stack_usable_bytes`] whenever a stack is taken.
    pub fn new(_standard_usable: usize, _max_workers: usize) -> Self {
        Self
    }

    /// Takes a stack of the current size.
    #[allow(clippy::unused_self)]
    pub fn try_acquire_task_stack(&self) -> io::Result<BexTaskStack> {
        BexTaskStack::try_allocate(task_stack_usable_bytes())
    }

    /// As [`Self::try_acquire_task_stack`], panicking on failure.
    pub fn acquire_task_stack(&self) -> BexTaskStack {
        self.try_acquire_task_stack()
            .expect("failed acquiring task stack")
    }

    /// As [`Self::try_acquire_task_stack`].
    pub fn try_acquire_for_worker(&self, _: &mut Vec<BexTaskStack>) -> io::Result<BexTaskStack> {
        self.try_acquire_task_stack()
    }

    /// As [`Self::try_acquire_task_stack`].
    pub fn allocate_main_stack(&self) -> io::Result<BexTaskStack> {
        self.try_acquire_task_stack()
    }

    /// Frees `stack` for reuse.
    #[allow(clippy::unused_self)]
    pub fn release(&self, stack: BexTaskStack) {
        drop(stack);
    }

    /// As [`Self::release`].
    pub fn release_for_worker(&self, _: &mut Vec<BexTaskStack>, stack: BexTaskStack) {
        self.release(stack);
    }

    /// Does nothing, because workers keep no stacks.
    #[allow(clippy::unused_self)]
    pub fn spill_worker_cache(&self, _: &mut Vec<BexTaskStack>, _: usize) {}
}
