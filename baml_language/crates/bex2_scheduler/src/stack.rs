//! Slab-mapped virtual stack arenas ([`BexStackArena`] / [`BexStackArenaPool`])
//! and [`BexTaskStack`] lifecycle management.
//!
//! ## Default Arena Mode (Solving Linux `vm.max_map_count`)
//! Standard spawned-task stacks (`256 KiB` default) are carved out of contiguous
//! `64 MiB` virtual arenas (`256 × 256 KiB` stacks = **1 single OS VMA** per
//! 256 concurrent `BexTask`s). Stack overflow safety relies on Cranelift's
//! existing prologue `sp < worker.stack_limit` software check with
//! [`RUNTIME_STACK_RESERVE`] (`32 KiB`), while all heavy Rust `Future` polling
//! runs on `OSWorker.scheduler_sp` (8 MiB OS thread stack).
//!
//! - Per-`OSWorker` LIFO stack cache ([`LOCAL_STACK_CACHE_CAP`] = 32): zero
//!   mutexes, zero atomics, zero syscalls on hot task churn.
//! - Central pool retains up to `max(256, 32 * max_workers)` warm stacks; excess
//!   returned stacks are physically scavenged via `madvise(MADV_FREE)` (macOS/BSD)
//!   or `madvise(MADV_DONTNEED)` (Linux) and parked on `cold_free` so physical
//!   RSS returns toward 0 without `munmap` or `mmap_lock` churn.
//!
//! ## Debug / Hardening Guard-Page Mode (`BAML_STACK_GUARD_PAGES=1`)
//! Setting `BAML_STACK_GUARD_PAGES=1` switches spawned stacks back to per-stack
//! `mmap` + `mprotect(PROT_NONE)` guard pages for sanitizer/fuzzing diagnostics.
//! The 8 MiB root entry stack ([`MAIN_STACK_USABLE`]) always uses a dedicated
//! guard-paged mapping and is never pooled.

use std::{
    io, ptr,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

use bex2_heap::os_page_size;

/// Stack reserve below `stack_limit` for leaf/runtime calls on `BexTaskStack`
/// before switching to `OSWorker.scheduler_sp` (32 KiB).
pub const RUNTIME_STACK_RESERVE: usize = 32 * 1024;

/// Stack kept above [`RUNTIME_STACK_RESERVE`] for the largest compiled frame,
/// plus the 16-byte frame record its prologue pushes: see
/// [`reserve_compiled_frame`].
static COMPILED_FRAME_RESERVE: AtomicUsize = AtomicUsize::new(0);

/// Raises every task's stack limit by `max_frame_bytes + 16`, where
/// `max_frame_bytes` is the largest frame of any compiled function below its
/// frame pointer (the `baml_stack_maps` header).
///
/// Compiled code checks `sp < stack_limit` once its frame is allocated, so
/// before that check a function has written at most its own frame plus its
/// frame record below a caller that passed the check. With this reserve those
/// writes (stack probes, register saves, early spills) stay above
/// `stack_lo + RUNTIME_STACK_RESERVE`, and the runtime call that a failed check
/// makes still has the whole runtime reserve below it, for any frame size.
/// Takes the maximum over calls; call it before any task stack is initialized.
pub fn reserve_compiled_frame(max_frame_bytes: usize) {
    COMPILED_FRAME_RESERVE.fetch_max(max_frame_bytes + 16, Ordering::Relaxed);
}

/// Default usable virtual size for spawned `BexTask` stacks (256 KiB).
pub const DEFAULT_TASK_STACK_USABLE: usize = 256 * 1024;

/// Number of [`BexTaskStack`] slices carved from one contiguous [`BexStackArena`]
/// (`256 × 256 KiB = 64 MiB` per single OS VMA).
pub const STACKS_PER_ARENA: usize = 256;

/// Per-`OSWorker` LIFO [`BexTaskStack`] cache capacity (0 mutexes on hot churn).
pub const LOCAL_STACK_CACHE_CAP: usize = 32;

/// Batch size spilled/refilled between per-`OSWorker` cache and central pool.
pub const LOCAL_STACK_CACHE_BATCH: usize = 16;

/// Usable virtual size for the root entry `BexTask` stack (8 MiB).
pub const MAIN_STACK_USABLE: usize = 8 * 1024 * 1024;

/// Baseline warm central pool cap (`max(MAX_POOLED_STACKS, 32 * max_workers)`).
pub const MAX_POOLED_STACKS: usize = 256;

/// Returns the configured usable stack size for spawned `BexTask`s (page-aligned,
/// at least `64 KiB`), reading `BAML_TASK_STACK_KB` once on first query.
#[inline]
pub fn task_stack_usable_bytes() -> usize {
    static CONFIGURED: OnceLock<usize> = OnceLock::new();
    *CONFIGURED.get_or_init(|| {
        let page = os_page_size();
        let raw_bytes = std::env::var("BAML_TASK_STACK_KB")
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .and_then(|kb| kb.checked_mul(1024))
            .unwrap_or(DEFAULT_TASK_STACK_USABLE);
        let min_usable = (64 * 1024).max(RUNTIME_STACK_RESERVE + page);
        round_up_page(raw_bytes.max(min_usable), page)
    })
}

/// Returns `true` if `BAML_STACK_GUARD_PAGES=1` (or `true`) was set in the
/// environment, enabling per-stack `mprotect(PROT_NONE)` guard pages.
#[inline]
pub fn stack_guard_pages_enabled() -> bool {
    static GUARD_PAGES: OnceLock<bool> = OnceLock::new();
    *GUARD_PAGES.get_or_init(|| {
        std::env::var("BAML_STACK_GUARD_PAGES")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false)
    })
}

#[inline]
const fn round_up_page(size: usize, page: usize) -> usize {
    let rem = size % page;
    if rem == 0 {
        size
    } else {
        size.saturating_add(page - rem)
    }
}

/// Advises the OS kernel to reclaim physical RAM pages backing an idle arena
/// stack slice without unmapping its virtual address range.
#[inline]
fn scavenge_stack_pages(base: *mut u8, len: usize) {
    if base.is_null() || len == 0 {
        return;
    }
    #[cfg(any(target_os = "macos", target_os = "freebsd", target_os = "openbsd"))]
    // SAFETY: `base..base+len` is a page-aligned anonymous `mmap` slice exclusively
    // owned by the pool (no `BexTask` is currently executing on it).
    unsafe {
        let _ = libc::madvise(base.cast::<libc::c_void>(), len, libc::MADV_FREE);
    }
    #[cfg(target_os = "linux")]
    // SAFETY: `base..base+len` is a page-aligned anonymous `mmap` slice exclusively
    // owned by the pool (no `BexTask` is currently executing on it).
    unsafe {
        let _ = libc::madvise(base.cast::<libc::c_void>(), len, libc::MADV_DONTNEED);
    }
}

/// A virtual memory stack slice owned by a single [`crate::BexTask`].
///
/// Either carved from a contiguous 64 MiB [`BexStackArena`] (`arena_owned == true`,
/// `guard_size == 0`) or backed by an individual guard-paged `mmap`
/// (`arena_owned == false`, `guard_size == os_page_size()`).
pub struct BexTaskStack {
    /// Base address of this stack slice (or guard page when `guard_size > 0`).
    base: *mut u8,
    /// Total byte span of this slice (`guard_size + usable_size`).
    total_size: usize,
    /// Guard page size (`0` for arena-carved stacks, 1 OS page for guard-paged stacks).
    guard_size: usize,
    /// Usable stack bytes above `guard_size`.
    usable_size: usize,
    /// `true` when carved from a [`BexStackArena`] (do NOT individually `munmap` on drop).
    arena_owned: bool,
}

// SAFETY: A `BexTaskStack` is exclusively owned by one `BexTask` or pool at a time.
unsafe impl Send for BexTaskStack {}
// SAFETY: No interior mutability exists on `BexTaskStack`.
unsafe impl Sync for BexTaskStack {}

impl BexTaskStack {
    /// Fallibly allocates a standalone guard-paged stack with `usable_bytes` of usable space.
    pub fn try_allocate(usable_bytes: usize) -> io::Result<Self> {
        let page = os_page_size();
        let guard_size = page;
        let usable_size = round_up_page(usable_bytes.max(RUNTIME_STACK_RESERVE + page), page);
        let total_size = guard_size.checked_add(usable_size).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "BexTaskStack size overflow")
        })?;

        #[cfg(unix)]
        {
            #[cfg(target_os = "linux")]
            let flags = libc::MAP_PRIVATE | libc::MAP_ANON | libc::MAP_NORESERVE;
            #[cfg(not(target_os = "linux"))]
            let flags = libc::MAP_PRIVATE | libc::MAP_ANON;

            // SAFETY: Anonymous private read/write mapping with a page-aligned size.
            let mapped = unsafe {
                libc::mmap(
                    ptr::null_mut(),
                    total_size,
                    libc::PROT_READ | libc::PROT_WRITE,
                    flags,
                    -1,
                    0,
                )
            };
            if mapped == libc::MAP_FAILED || mapped.is_null() {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: `mapped..mapped+guard_size` is the first page of our newly mapped VMA.
            let prot_rc = unsafe { libc::mprotect(mapped, guard_size, libc::PROT_NONE) };
            if prot_rc != 0 {
                let err = io::Error::last_os_error();
                // SAFETY: Roll back newly created mapping on `mprotect` failure.
                unsafe {
                    let _ = libc::munmap(mapped, total_size);
                }
                return Err(err);
            }
            Ok(Self {
                base: mapped.cast::<u8>(),
                total_size,
                guard_size,
                usable_size,
                arena_owned: false,
            })
        }

        #[cfg(not(unix))]
        {
            use std::alloc::{Layout, alloc_zeroed};
            let layout = Layout::from_size_align(total_size, page.max(16)).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidInput, "invalid BexTaskStack layout")
            })?;
            // SAFETY: Non-zero, power-of-two aligned layout.
            let base = unsafe { alloc_zeroed(layout) };
            if base.is_null() {
                return Err(io::Error::new(
                    io::ErrorKind::OutOfMemory,
                    "failed allocating BexTaskStack",
                ));
            }
            Ok(Self {
                base,
                total_size,
                guard_size,
                usable_size,
                arena_owned: false,
            })
        }
    }

    /// Allocates a standalone guard-paged stack with `usable_bytes` of usable space.
    ///
    /// Used for the 8 MiB root entry stack and for `BAML_STACK_GUARD_PAGES=1` mode.
    pub fn allocate(usable_bytes: usize) -> Self {
        Self::try_allocate(usable_bytes)
            .unwrap_or_else(|e| panic!("failed allocating {usable_bytes}-byte BexTaskStack: {e}"))
    }

    /// Creates a non-owning slice view backed by a [`BexStackArena`].
    #[inline]
    fn from_arena_slice(base: *mut u8, usable_size: usize) -> Self {
        Self {
            base,
            total_size: usable_size,
            guard_size: 0,
            usable_size,
            arena_owned: true,
        }
    }

    /// Lowest usable stack address (immediately above any guard page).
    #[inline]
    pub fn stack_lo(&self) -> *mut u8 {
        // SAFETY: `guard_size <= total_size` within the mapped stack slice.
        unsafe { self.base.add(self.guard_size) }
    }

    /// Highest usable stack address (exclusive top of stack, 16-byte aligned).
    #[inline]
    pub fn stack_hi(&self) -> *mut u8 {
        // SAFETY: `total_size` is the exact byte length of the mapped slice.
        let hi = unsafe { self.base.add(self.total_size) } as usize;
        (hi & !15) as *mut u8
    }

    /// Overflow threshold written into `OSWorkerHeader.stack_limit` while running
    /// (`stack_lo + RUNTIME_STACK_RESERVE` plus the compiled-frame reserve, see
    /// [`reserve_compiled_frame`]). A program whose largest frame does not fit
    /// gets a limit at or above `stack_hi`, so its first checked call overflows.
    #[inline]
    pub fn stack_limit(&self) -> *mut u8 {
        let reserve = RUNTIME_STACK_RESERVE + COMPILED_FRAME_RESERVE.load(Ordering::Relaxed);
        self.stack_lo().wrapping_add(reserve)
    }

    /// Usable byte size of this stack (excluding any guard page).
    #[inline]
    pub fn usable_size(&self) -> usize {
        self.usable_size
    }

    /// Base address of the mapping (start of the guard page if guard-paged).
    #[inline]
    pub fn guard_base(&self) -> *mut u8 {
        self.base
    }

    /// Byte size of the guard region (`0` for arena-carved stacks).
    #[inline]
    pub fn guard_size(&self) -> usize {
        self.guard_size
    }

    /// Returns `true` if this stack is carved from a contiguous [`BexStackArena`].
    #[inline]
    pub fn is_arena_owned(&self) -> bool {
        self.arena_owned
    }
}

impl Drop for BexTaskStack {
    fn drop(&mut self) {
        if self.base.is_null() || self.total_size == 0 || self.arena_owned {
            self.base = ptr::null_mut();
            self.total_size = 0;
            return;
        }
        #[cfg(unix)]
        // SAFETY: Standalone `mmap` region exclusively owned by `self`.
        unsafe {
            let _ = libc::munmap(self.base.cast::<libc::c_void>(), self.total_size);
        }
        #[cfg(not(unix))]
        // SAFETY: Standalone heap allocation with matching layout.
        unsafe {
            use std::alloc::{Layout, dealloc};
            let page = os_page_size();
            let layout = Layout::from_size_align(self.total_size, page.max(16))
                .expect("valid BexTaskStack layout");
            dealloc(self.base, layout);
        }
        self.base = ptr::null_mut();
        self.total_size = 0;
    }
}

/// One contiguous 64 MiB virtual arena holding [`STACKS_PER_ARENA`] (`256`)
/// [`BexTaskStack`] slices in a **single OS VMA**.
pub struct BexStackArena {
    base: *mut u8,
    byte_len: usize,
    slot_size: usize,
}

// SAFETY: Arena virtual memory is owned solely by `BexStackArenaPool` and unmapped
// only when the pool itself drops (after all `OSWorker`s have exited).
unsafe impl Send for BexStackArena {}
// SAFETY: `BexStackArena` is immutable after creation.
unsafe impl Sync for BexStackArena {}

impl BexStackArena {
    /// Fallibly maps a contiguous arena holding [`STACKS_PER_ARENA`] page-aligned stacks
    /// of `slot_size` bytes each (default `256 × 256 KiB = 64 MiB`).
    pub fn new(slot_size: usize) -> io::Result<Self> {
        let page = os_page_size();
        let slot_size = round_up_page(slot_size.max(RUNTIME_STACK_RESERVE + page), page);
        let byte_len = slot_size.checked_mul(STACKS_PER_ARENA).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "BexStackArena byte_len overflow",
            )
        })?;

        #[cfg(unix)]
        {
            #[cfg(target_os = "linux")]
            let flags = libc::MAP_PRIVATE | libc::MAP_ANON | libc::MAP_NORESERVE;
            #[cfg(not(target_os = "linux"))]
            let flags = libc::MAP_PRIVATE | libc::MAP_ANON;

            // SAFETY: Single anonymous private mapping for all 256 stacks (1 VMA).
            let mapped = unsafe {
                libc::mmap(
                    ptr::null_mut(),
                    byte_len,
                    libc::PROT_READ | libc::PROT_WRITE,
                    flags,
                    -1,
                    0,
                )
            };
            if mapped == libc::MAP_FAILED || mapped.is_null() {
                return Err(io::Error::last_os_error());
            }
            Ok(Self {
                base: mapped.cast::<u8>(),
                byte_len,
                slot_size,
            })
        }

        #[cfg(not(unix))]
        {
            use std::alloc::{Layout, alloc_zeroed};
            let layout = Layout::from_size_align(byte_len, page.max(16)).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidInput, "invalid BexStackArena layout")
            })?;
            // SAFETY: Non-zero, page-aligned layout.
            let base = unsafe { alloc_zeroed(layout) };
            if base.is_null() {
                return Err(io::Error::new(
                    io::ErrorKind::OutOfMemory,
                    "failed allocating BexStackArena",
                ));
            }
            Ok(Self {
                base,
                byte_len,
                slot_size,
            })
        }
    }

    #[inline]
    fn slice_at(&self, idx: usize) -> BexTaskStack {
        debug_assert!(idx < STACKS_PER_ARENA);
        // SAFETY: `idx * slot_size + slot_size <= byte_len` inside this arena.
        let ptr = unsafe { self.base.add(idx * self.slot_size) };
        BexTaskStack::from_arena_slice(ptr, self.slot_size)
    }
}

impl Drop for BexStackArena {
    fn drop(&mut self) {
        if self.base.is_null() || self.byte_len == 0 {
            return;
        }
        #[cfg(unix)]
        // SAFETY: Contiguous arena mapping exclusively owned by this `BexStackArena`.
        unsafe {
            let _ = libc::munmap(self.base.cast::<libc::c_void>(), self.byte_len);
        }
        #[cfg(not(unix))]
        // SAFETY: Contiguous heap allocation matching `allocate` layout.
        unsafe {
            use std::alloc::{Layout, dealloc};
            let page = os_page_size();
            let layout = Layout::from_size_align(self.byte_len, page.max(16))
                .expect("valid BexStackArena layout");
            dealloc(self.base, layout);
        }
        self.base = ptr::null_mut();
        self.byte_len = 0;
    }
}

struct ArenaPoolState {
    arenas: Vec<BexStackArena>,
    /// Warm stacks with physical pages still resident (capped at `max_warm_stacks`).
    warm_free: Vec<BexTaskStack>,
    /// Arena-backed stacks whose physical pages have been scavenged via `madvise`
    /// (or never yet faulted) so VA is reused with zero `mmap` syscalls.
    cold_free: Vec<BexTaskStack>,
}

/// Central virtual stack arena pool backing all [`BexTaskStack`]s in a [`crate::Scheduler`].
///
/// Works in tandem with each `OSWorker`'s 32-stack LIFO local cache so hot task
/// churn performs zero mutex acquisitions, zero atomics, and zero syscalls.
pub struct BexStackArenaPool {
    standard_usable: usize,
    guard_pages: bool,
    max_warm_stacks: usize,
    scavenged_count: AtomicUsize,
    inner: Mutex<ArenaPoolState>,
}

// SAFETY: All interior state is guarded by `inner: Mutex<ArenaPoolState>` or atomics.
unsafe impl Send for BexStackArenaPool {}
// SAFETY: Concurrent access is synchronized by `inner: Mutex<ArenaPoolState>` or atomics.
unsafe impl Sync for BexStackArenaPool {}

impl BexStackArenaPool {
    /// Creates a stack arena pool for `standard_usable`-byte stacks sized for
    /// `max_workers` `OSWorker`s, honoring `BAML_STACK_GUARD_PAGES`.
    pub fn new(standard_usable: usize, max_workers: usize) -> Self {
        Self::with_guard_pages(standard_usable, max_workers, stack_guard_pages_enabled())
    }

    /// Creates a stack arena pool with an explicit `guard_pages` override (used
    /// by unit tests to verify both arena mode and guard-page hardening mode).
    pub fn with_guard_pages(standard_usable: usize, max_workers: usize, guard_pages: bool) -> Self {
        let page = os_page_size();
        let standard_usable =
            round_up_page(standard_usable.max(RUNTIME_STACK_RESERVE + page), page);
        let max_warm_stacks = MAX_POOLED_STACKS.max(32usize.saturating_mul(max_workers.max(1)));
        Self {
            standard_usable,
            guard_pages,
            max_warm_stacks,
            scavenged_count: AtomicUsize::new(0),
            inner: Mutex::new(ArenaPoolState {
                arenas: Vec::new(),
                warm_free: Vec::with_capacity(64),
                cold_free: Vec::new(),
            }),
        }
    }

    /// Fallibly acquires a standard spawned-task stack from the central pool.
    pub fn try_acquire_task_stack(&self) -> io::Result<BexTaskStack> {
        let mut guard = self.inner.lock().unwrap();
        if let Some(stack) = guard.warm_free.pop() {
            return Ok(stack);
        }
        if let Some(stack) = guard.cold_free.pop() {
            return Ok(stack);
        }
        if self.guard_pages {
            drop(guard);
            return BexTaskStack::try_allocate(self.standard_usable);
        }
        let arena = BexStackArena::new(self.standard_usable)?;
        guard.cold_free.reserve(STACKS_PER_ARENA - 1);
        for i in (1..STACKS_PER_ARENA).rev() {
            guard.cold_free.push(arena.slice_at(i));
        }
        let first = arena.slice_at(0);
        guard.arenas.push(arena);
        Ok(first)
    }

    /// Acquires a standard spawned-task stack from the central pool (warm first,
    /// then cold/arena-carved, mapping a new 64 MiB [`BexStackArena`] only when
    /// all existing arenas are exhausted).
    pub fn acquire_task_stack(&self) -> BexTaskStack {
        self.try_acquire_task_stack()
            .expect("failed acquiring BexTaskStack")
    }

    /// Fallible per-`OSWorker` fast-path stack acquisition using `local` LIFO 32-stack cache.
    #[inline]
    pub fn try_acquire_for_worker(
        &self,
        local: &mut Vec<BexTaskStack>,
    ) -> io::Result<BexTaskStack> {
        if let Some(stack) = local.pop() {
            return Ok(stack);
        }
        let mut guard = self.inner.lock().unwrap();
        let target = LOCAL_STACK_CACHE_BATCH.min(LOCAL_STACK_CACHE_CAP);
        while local.len() < target {
            if let Some(s) = guard.warm_free.pop() {
                local.push(s);
            } else if let Some(s) = guard.cold_free.pop() {
                local.push(s);
            } else {
                break;
            }
        }
        if let Some(s) = local.pop() {
            return Ok(s);
        }
        if self.guard_pages {
            drop(guard);
            return BexTaskStack::try_allocate(self.standard_usable);
        }
        let arena = BexStackArena::new(self.standard_usable)?;
        let local_take = target.min(STACKS_PER_ARENA - 1);
        guard.cold_free.reserve(STACKS_PER_ARENA - 1 - local_take);
        for i in ((1 + local_take)..STACKS_PER_ARENA).rev() {
            guard.cold_free.push(arena.slice_at(i));
        }
        for i in (1..=local_take).rev() {
            local.push(arena.slice_at(i));
        }
        let first = arena.slice_at(0);
        guard.arenas.push(arena);
        Ok(first)
    }

    /// Per-`OSWorker` fast-path stack acquisition using `local` LIFO 32-stack cache
    /// (zero mutexes, zero atomics, zero syscalls on cache hit).
    #[inline]
    pub fn acquire_for_worker(&self, local: &mut Vec<BexTaskStack>) -> BexTaskStack {
        self.try_acquire_for_worker(local)
            .expect("failed acquiring BexTaskStack for worker")
    }

    /// Allocates an 8 MiB guard-paged root entry task stack (never pooled).
    pub fn allocate_main_stack(&self) -> BexTaskStack {
        BexTaskStack::allocate(MAIN_STACK_USABLE)
    }

    /// Returns `stack` to the central pool.
    ///
    /// - Non-standard stacks (e.g. 8 MiB root stack) are unmapped immediately.
    /// - Warm pool retains up to `max(256, 32 * N)` stacks.
    /// - Excess arena stacks have physical pages reclaimed via `MADV_FREE`/`MADV_DONTNEED`
    ///   (outside the pool mutex) and are placed in `cold_free` for VA reuse.
    /// - Excess guard-paged stacks are `munmap`ped immediately.
    pub fn release(&self, stack: BexTaskStack) {
        if stack.usable_size() != self.standard_usable || (stack.arena_owned == self.guard_pages) {
            drop(stack);
            return;
        }
        let mut guard = self.inner.lock().unwrap();
        if guard.warm_free.len() < self.max_warm_stacks {
            guard.warm_free.push(stack);
            return;
        }
        drop(guard);

        if stack.arena_owned {
            scavenge_stack_pages(stack.base, stack.total_size);
            self.scavenged_count.fetch_add(1, Ordering::Relaxed);
            self.inner.lock().unwrap().cold_free.push(stack);
        } else {
            drop(stack);
        }
    }

    /// Per-`OSWorker` fast-path stack release into `local` LIFO 32-stack cache
    /// (zero mutexes, zero atomics, zero syscalls when `local.len() < 32`).
    #[inline]
    pub fn release_for_worker(&self, local: &mut Vec<BexTaskStack>, stack: BexTaskStack) {
        if stack.usable_size() != self.standard_usable || (stack.arena_owned == self.guard_pages) {
            drop(stack);
            return;
        }
        if local.len() < LOCAL_STACK_CACHE_CAP {
            local.push(stack);
            return;
        }
        self.spill_worker_cache(local, LOCAL_STACK_CACHE_BATCH);
        local.push(stack);
    }

    /// Spills `count` oldest/top entries from a worker's local stack cache back
    /// to the central pool in one batched critical section.
    pub fn spill_worker_cache(&self, local: &mut Vec<BexTaskStack>, count: usize) {
        let mut to_scavenge = Vec::new();
        let mut to_drop = Vec::new();
        {
            let mut guard = self.inner.lock().unwrap();
            for _ in 0..count {
                let Some(stack) = local.pop() else {
                    break;
                };
                if guard.warm_free.len() < self.max_warm_stacks {
                    guard.warm_free.push(stack);
                } else if stack.arena_owned {
                    to_scavenge.push(stack);
                } else {
                    to_drop.push(stack);
                }
            }
        }
        drop(to_drop);
        if !to_scavenge.is_empty() {
            for s in &to_scavenge {
                scavenge_stack_pages(s.base, s.total_size);
            }
            self.scavenged_count
                .fetch_add(to_scavenge.len(), Ordering::Relaxed);
            let mut guard = self.inner.lock().unwrap();
            guard.cold_free.extend(to_scavenge);
        }
    }

    /// Number of 64 MiB contiguous [`BexStackArena`] mappings currently allocated.
    pub fn arena_count(&self) -> usize {
        self.inner.lock().unwrap().arenas.len()
    }

    /// Number of warm cached stacks currently retained in the central pool.
    pub fn warm_count(&self) -> usize {
        self.inner.lock().unwrap().warm_free.len()
    }

    /// Number of scavenged/untouched arena stacks awaiting VA reuse in `cold_free`.
    pub fn cold_count(&self) -> usize {
        self.inner.lock().unwrap().cold_free.len()
    }

    /// Configured cap for warm central stacks (`max(256, 32 * max_workers)`).
    pub fn max_warm_stacks(&self) -> usize {
        self.max_warm_stacks
    }

    /// Total number of stack slices scavenged via `madvise(MADV_FREE/MADV_DONTNEED)`.
    pub fn scavenged_count(&self) -> usize {
        self.scavenged_count.load(Ordering::Relaxed)
    }

    /// Total currently cached stacks (`warm_free.len()`, matching legacy diagnostic helper).
    pub fn pooled_count(&self) -> usize {
        self.warm_count()
    }
}

impl Default for BexStackArenaPool {
    fn default() -> Self {
        Self::new(task_stack_usable_bytes(), 1)
    }
}

/// Backwards-compatible alias for [`BexStackArenaPool`].
pub type StackPool = BexStackArenaPool;
