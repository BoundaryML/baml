//! Memory for task stacks: [`BexTaskStack`], and the [`BexStackArenaPool`] that
//! hands them out.
//!
//! ## Arenas
//! The stacks of spawned tasks are slices of [`BexStackArena`]s, each one mapping
//! for [`STACKS_PER_ARENA`] stacks. A guard page per stack would need two more
//! mappings each, and Linux limits how many a process can have
//! (`vm.max_map_count`). Overflow is caught by the check in every compiled
//! prologue (`fp < worker.stack_limit`), which leaves [`RUNTIME_STACK_RESERVE`]
//! for the Rust that compiled code calls.
//!
//! ## Reuse
//! Each worker keeps up to [`LOCAL_STACK_CACHE_CAP`] stacks for itself, and the
//! pool keeps the rest. A returned stack stays warm: its pages remain in memory,
//! because giving them back and touching them again costs far more than the rest
//! of a short task. [`BexStackArenaPool::trim`] gives back what goes unused.
//!
//! ## Guard pages (`BAML_STACK_GUARD_PAGES=1`)
//! For debugging, every stack can have a mapping of its own with a guard page. The
//! stacks of root tasks ([`MAIN_STACK_USABLE`]) always do, and are never pooled.

use std::{
    collections::VecDeque,
    io, iter,
    ptr::NonNull,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
};

use bex2_heap::os_page_size;

use crate::{
    monotonic_now_ns,
    stack_size::{DEFAULT_TASK_STACK_USABLE, MAIN_STACK_USABLE},
};

/// Stack that compiled code leaves for the Rust functions it calls (32 KiB).
pub const RUNTIME_STACK_RESERVE: usize = 32 * 1024;

pub const STACKS_PER_ARENA: usize = 256;

/// Number of free stacks a worker keeps for itself.
pub(crate) const LOCAL_STACK_CACHE_CAP: usize = 32;

/// Number of stacks moved at once between a worker and the pool.
pub(crate) const LOCAL_STACK_CACHE_BATCH: usize = 16;

/// Number of warm stacks the pool always keeps, or 32 per worker if that is more.
pub const MAX_POOLED_STACKS: usize = 256;

const TRIM_INTERVAL_NS: u64 = 250_000_000;

/// Largest number of stacks that one [`BexStackArenaPool::trim`] gives back. It runs on
/// the thread that preempts tasks, which must not be held up.
pub const TRIM_BATCH: usize = 256;

/// `bytes` rounded up to whole pages, and to a size that leaves compiled code at
/// least one page above [`RUNTIME_STACK_RESERVE`].
fn usable_stack_size(bytes: usize) -> usize {
    let page = os_page_size();
    bytes
        .max(RUNTIME_STACK_RESERVE + page)
        .checked_next_multiple_of(page)
        .unwrap_or(usize::MAX)
}

/// Size of the stacks of spawned tasks: `BAML_TASK_STACK_KB`, but at least 64 KiB.
#[inline]
pub(crate) fn task_stack_usable_bytes() -> usize {
    static CONFIGURED: OnceLock<usize> = OnceLock::new();
    *CONFIGURED.get_or_init(|| {
        let bytes = std::env::var("BAML_TASK_STACK_KB")
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .and_then(|kb| kb.checked_mul(1024))
            .unwrap_or(DEFAULT_TASK_STACK_USABLE);
        usable_stack_size(bytes.max(64 * 1024))
    })
}

/// Whether `BAML_STACK_GUARD_PAGES` asks for a guard page below every stack.
#[inline]
pub(crate) fn stack_guard_pages_enabled() -> bool {
    static GUARD_PAGES: OnceLock<bool> = OnceLock::new();
    *GUARD_PAGES.get_or_init(|| {
        std::env::var("BAML_STACK_GUARD_PAGES")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false)
    })
}

/// Zeroed, page-aligned memory. On Unix a page takes memory once it is touched.
struct Mapping {
    base: NonNull<u8>,
    len: usize,
}

// SAFETY: a `Mapping` owns its memory, and shared references expose only its address.
unsafe impl Send for Mapping {}
// SAFETY: as above.
unsafe impl Sync for Mapping {}

impl Mapping {
    #[cfg(unix)]
    fn new(len: usize) -> io::Result<Self> {
        #[cfg(target_os = "linux")]
        let flags = libc::MAP_PRIVATE | libc::MAP_ANON | libc::MAP_NORESERVE;
        #[cfg(not(target_os = "linux"))]
        let flags = libc::MAP_PRIVATE | libc::MAP_ANON;
        let prot = libc::PROT_READ | libc::PROT_WRITE;
        // SAFETY: a new anonymous mapping, wherever the system puts it.
        let base = unsafe { libc::mmap(std::ptr::null_mut(), len, prot, flags, -1, 0) };
        if base == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        let base = NonNull::new(base.cast()).ok_or(io::ErrorKind::OutOfMemory)?;
        Ok(Self { base, len })
    }

    #[cfg(not(unix))]
    fn layout(len: usize) -> io::Result<std::alloc::Layout> {
        std::alloc::Layout::from_size_align(len, os_page_size())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))
    }

    #[cfg(not(unix))]
    fn new(len: usize) -> io::Result<Self> {
        // SAFETY: callers ask for at least a page.
        let base = unsafe { std::alloc::alloc_zeroed(Self::layout(len)?) };
        let base = NonNull::new(base).ok_or(io::ErrorKind::OutOfMemory)?;
        Ok(Self { base, len })
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        #[cfg(unix)]
        // SAFETY: `new` mapped exactly this range.
        unsafe {
            libc::munmap(self.base.as_ptr().cast(), self.len);
        }
        #[cfg(not(unix))]
        if let Ok(layout) = Self::layout(self.len) {
            // SAFETY: `new` allocated this with the same layout.
            unsafe { std::alloc::dealloc(self.base.as_ptr(), layout) };
        }
    }
}

pub struct BexTaskStack {
    /// Lowest address, at the guard page if there is one.
    base: *mut u8,
    /// Size of the guard page, or 0.
    guard_size: usize,
    usable_size: usize,
    /// `None` for a slice of an arena, which the pool owns.
    mapping: Option<Mapping>,
}

// SAFETY: one task or pool at a time owns a stack, and shared references expose
// only addresses.
unsafe impl Send for BexTaskStack {}
// SAFETY: as above.
unsafe impl Sync for BexTaskStack {}

impl BexTaskStack {
    /// Allocates a stack of at least `usable_bytes` above a guard page.
    pub fn try_allocate(usable_bytes: usize) -> io::Result<Self> {
        let guard_size = os_page_size();
        let usable_size = usable_stack_size(usable_bytes);
        let len = guard_size
            .checked_add(usable_size)
            .ok_or(io::ErrorKind::InvalidInput)?;
        let mapping = Mapping::new(len)?;
        let base = mapping.base.as_ptr();
        #[cfg(unix)]
        // SAFETY: the first page of the new mapping.
        if unsafe { libc::mprotect(base.cast(), guard_size, libc::PROT_NONE) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            base,
            guard_size,
            usable_size,
            mapping: Some(mapping),
        })
    }

    pub fn allocate(usable_bytes: usize) -> Self {
        Self::try_allocate(usable_bytes)
            .unwrap_or_else(|e| panic!("failed allocating {usable_bytes}-byte BexTaskStack: {e}"))
    }

    #[inline]
    pub fn stack_lo(&self) -> *mut u8 {
        self.base.wrapping_add(self.guard_size)
    }

    /// End of the stack, where the first frame starts. Aligned to a page.
    #[inline]
    pub fn stack_hi(&self) -> *mut u8 {
        self.stack_lo().wrapping_add(self.usable_size)
    }

    /// `worker.stack_limit` while a task runs on this stack.
    #[inline]
    pub fn stack_limit(&self) -> *mut u8 {
        self.stack_lo().wrapping_add(RUNTIME_STACK_RESERVE)
    }

    #[inline]
    pub fn usable_size(&self) -> usize {
        self.usable_size
    }

    /// Lowest address of the guard page, or of the stack if it has none.
    #[inline]
    pub fn guard_base(&self) -> *mut u8 {
        self.base
    }

    #[inline]
    pub fn guard_size(&self) -> usize {
        self.guard_size
    }

    #[inline]
    pub fn is_arena_owned(&self) -> bool {
        self.mapping.is_none()
    }
}

/// One mapping that holds [`STACKS_PER_ARENA`] stacks.
pub(crate) struct BexStackArena {
    mapping: Mapping,
    slot_size: usize,
}

impl BexStackArena {
    pub(crate) fn new(slot_size: usize) -> io::Result<Self> {
        let slot_size = usable_stack_size(slot_size);
        let len = slot_size
            .checked_mul(STACKS_PER_ARENA)
            .ok_or(io::ErrorKind::InvalidInput)?;
        let mapping = Mapping::new(len)?;
        // With huge pages, touching one stack would back 2 MiB of the arena.
        // SAFETY: the mapping created above.
        #[cfg(target_os = "linux")]
        unsafe {
            libc::madvise(mapping.base.as_ptr().cast(), len, libc::MADV_NOHUGEPAGE);
        }
        Ok(Self { mapping, slot_size })
    }

    fn stacks(&self) -> impl DoubleEndedIterator<Item = BexTaskStack> + '_ {
        (0..STACKS_PER_ARENA).map(|i| BexTaskStack {
            base: self.mapping.base.as_ptr().wrapping_add(i * self.slot_size),
            guard_size: 0,
            usable_size: self.slot_size,
            mapping: None,
        })
    }
}

/// Gives the memory of `stacks` back to the system, with one call for each run of
/// neighbours. They keep their addresses and read as zero or as before.
fn release_pages(stacks: &mut [BexTaskStack]) {
    stacks.sort_unstable_by_key(|s| s.base.addr());
    for run in stacks.chunk_by(|a, b| a.stack_hi() == b.base) {
        #[cfg(unix)]
        {
            #[cfg(target_os = "linux")]
            let advice = libc::MADV_DONTNEED;
            #[cfg(not(target_os = "linux"))]
            let advice = libc::MADV_FREE;
            let len = run.iter().map(BexTaskStack::usable_size).sum();
            // SAFETY: the caller owns these arena slices, and no task runs on them.
            unsafe { libc::madvise(run[0].base.cast(), len, advice) };
        }
        #[cfg(not(unix))]
        let _ = run;
    }
}

struct PoolState {
    arenas: Vec<BexStackArena>,
    /// Stacks with pages in memory. The last one returned is at the back, and is
    /// the first to be used again.
    warm: VecDeque<BexTaskStack>,
    /// Arena stacks without pages in memory.
    cold: Vec<BexTaskStack>,
    /// Smallest length of `warm` since the last trim. Nothing used the stacks
    /// below this index meanwhile.
    low: usize,
}

/// The stacks of a [`crate::Scheduler`] that no task is using.
pub struct BexStackArenaPool {
    standard_usable: usize,
    guard_pages: bool,
    max_warm_stacks: usize,
    scavenged_count: AtomicUsize,
    /// When the next trim is due, or `u64::MAX` while no more than
    /// `max_warm_stacks` are warm. Written under the lock of `inner`.
    trim_deadline_ns: AtomicU64,
    inner: Mutex<PoolState>,
}

impl BexStackArenaPool {
    /// Creates a pool of stacks of `standard_usable` bytes for `max_workers`
    /// workers. Honors `BAML_STACK_GUARD_PAGES`.
    pub fn new(standard_usable: usize, max_workers: usize) -> Self {
        Self::with_guard_pages(standard_usable, max_workers, stack_guard_pages_enabled())
    }

    /// [`Self::new`], with or without a guard page below each stack.
    pub fn with_guard_pages(standard_usable: usize, max_workers: usize, guard_pages: bool) -> Self {
        Self {
            standard_usable: usable_stack_size(standard_usable),
            guard_pages,
            max_warm_stacks: MAX_POOLED_STACKS.max(max_workers.saturating_mul(32)),
            scavenged_count: AtomicUsize::new(0),
            trim_deadline_ns: AtomicU64::new(u64::MAX),
            inner: Mutex::new(PoolState {
                arenas: Vec::new(),
                warm: VecDeque::new(),
                cold: Vec::new(),
                low: 0,
            }),
        }
    }

    pub fn try_acquire_task_stack(&self) -> io::Result<BexTaskStack> {
        self.refill(&mut Vec::new(), 1)
    }

    pub fn acquire_task_stack(&self) -> BexTaskStack {
        self.try_acquire_task_stack()
            .expect("failed acquiring BexTaskStack")
    }

    /// Takes a stack for a spawned task from `local`, the cache of a worker.
    #[inline]
    pub fn try_acquire_for_worker(
        &self,
        local: &mut Vec<BexTaskStack>,
    ) -> io::Result<BexTaskStack> {
        match local.pop() {
            Some(stack) => Ok(stack),
            None => self.refill(local, LOCAL_STACK_CACHE_BATCH),
        }
    }

    /// Takes up to `count` stacks, the last one returned first. Leaves all but one
    /// in `local`.
    fn refill(&self, local: &mut Vec<BexTaskStack>, count: usize) -> io::Result<BexTaskStack> {
        let mut state = self.inner.lock().unwrap();
        if state.warm.is_empty() && state.cold.is_empty() {
            if self.guard_pages {
                drop(state);
                return BexTaskStack::try_allocate(self.standard_usable);
            }
            let arena = BexStackArena::new(self.standard_usable)?;
            state.cold.extend(arena.stacks().rev());
            state.arenas.push(arena);
        }
        for _ in 0..count {
            let Some(stack) = state.warm.pop_back().or_else(|| state.cold.pop()) else {
                break;
            };
            local.push(stack);
        }
        state.low = state.low.min(state.warm.len());
        Ok(local.pop().expect("the pool had a stack"))
    }

    /// Allocates the stack of a root task. It is never pooled.
    pub fn allocate_main_stack(&self) -> io::Result<BexTaskStack> {
        BexTaskStack::try_allocate(MAIN_STACK_USABLE)
    }

    fn is_pooled(&self, stack: &BexTaskStack) -> bool {
        stack.usable_size == self.standard_usable && stack.is_arena_owned() != self.guard_pages
    }

    /// Takes back `stack`, and frees it if it is not from the pool.
    pub fn release(&self, stack: BexTaskStack) {
        if self.is_pooled(&stack) {
            self.spill(iter::once(stack));
        }
    }

    /// As [`Self::release`], but keeps the stack in `local`, the cache of a worker.
    #[inline]
    pub fn release_for_worker(&self, local: &mut Vec<BexTaskStack>, stack: BexTaskStack) {
        if !self.is_pooled(&stack) {
            return;
        }
        if local.len() >= LOCAL_STACK_CACHE_CAP {
            self.spill_worker_cache(local, LOCAL_STACK_CACHE_BATCH);
        }
        local.push(stack);
    }

    /// Moves the `count` stacks that were unused for longest from `local` to the
    /// pool.
    pub fn spill_worker_cache(&self, local: &mut Vec<BexTaskStack>, count: usize) {
        self.spill(local.drain(..count.min(local.len())));
    }

    fn spill(&self, mut stacks: impl Iterator<Item = BexTaskStack>) {
        let mut state = self.inner.lock().unwrap();
        // A stack with a guard page takes up mappings, so the excess is freed now.
        let room = if self.guard_pages {
            self.max_warm_stacks.saturating_sub(state.warm.len())
        } else {
            usize::MAX
        };
        state.warm.extend(stacks.by_ref().take(room));
        if state.warm.len() > self.max_warm_stacks && self.trim_deadline_ns() == u64::MAX {
            self.trim_deadline_ns
                .store(monotonic_now_ns() + TRIM_INTERVAL_NS, Ordering::Relaxed);
        }
        drop(state);
        // Unmaps what is left, without the lock.
        drop(stacks);
    }

    /// When [`Self::trim`] has work to do next, or `u64::MAX`.
    #[inline]
    pub fn trim_deadline_ns(&self) -> u64 {
        self.trim_deadline_ns.load(Ordering::Relaxed)
    }

    /// If a trim is due at `now_ns`, gives back the memory of stacks that went
    /// unused since the last one, down to `max_warm_stacks`. Stacks that a program
    /// keeps using in bursts stay warm. If more than [`TRIM_BATCH`] went unused, the
    /// next trim is due at once and goes on with the rest.
    pub fn trim(&self, now_ns: u64) {
        if now_ns < self.trim_deadline_ns() {
            return;
        }
        let mut state = self.inner.lock().unwrap();
        let excess = state.warm.len().saturating_sub(self.max_warm_stacks);
        let due = excess.min(state.low);
        let count = due.min(TRIM_BATCH);
        let mut unused: Vec<_> = state.warm.drain(..count).collect();
        let next = if due > count {
            state.low -= count;
            now_ns
        } else {
            state.low = state.warm.len();
            if excess > count {
                now_ns + TRIM_INTERVAL_NS
            } else {
                u64::MAX
            }
        };
        self.trim_deadline_ns.store(next, Ordering::Relaxed);
        drop(state);

        release_pages(&mut unused);
        self.scavenged_count.fetch_add(count, Ordering::Relaxed);
        self.inner.lock().unwrap().cold.append(&mut unused);
    }

    pub fn arena_count(&self) -> usize {
        self.inner.lock().unwrap().arenas.len()
    }

    pub fn warm_count(&self) -> usize {
        self.inner.lock().unwrap().warm.len()
    }

    /// Number of warm stacks that are never given back.
    pub fn max_warm_stacks(&self) -> usize {
        self.max_warm_stacks
    }

    /// Number of times the memory of a stack was given back.
    pub fn scavenged_count(&self) -> usize {
        self.scavenged_count.load(Ordering::Relaxed)
    }
}
