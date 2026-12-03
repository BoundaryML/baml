//! Guard-paged [`BexTaskStack`] mappings and bounded global stack pool.
//!
//! Layout on Unix (grows downward from `stack_hi` toward `stack_lo`):
//! ```text
//! [ base .. base + guard_size )  PROT_NONE guard page (1 OS page)
//! [ stack_lo .. stack_limit )    RUNTIME_STACK_RESERVE (16 KiB)
//! [ stack_limit .. stack_hi )    compiled BAML frames + SwitchFrame
//! ```
//!
//! Virtual size defaults to 256 KiB for spawned tasks (configurable via
//! `BAML_TASK_STACK_KB`) and 8 MiB for the root entry task. Demand-paged virtual
//! mappings touch only the physical OS pages actually used.

use std::{
    ptr,
    sync::{Mutex, OnceLock},
};

use bex2_heap::os_page_size;

/// Stack reserve below `stack_limit` for leaf/runtime calls before switching to
/// `worker.scheduler_sp` (16 KiB).
pub const RUNTIME_STACK_RESERVE: usize = 16 * 1024;

/// Default usable virtual size for spawned `BexTask` stacks (256 KiB).
pub const DEFAULT_TASK_STACK_USABLE: usize = 256 * 1024;

/// Usable virtual size for the root entry `BexTask` stack (8 MiB).
pub const MAIN_STACK_USABLE: usize = 8 * 1024 * 1024;

/// Maximum number of reusable spawned-task stacks retained in the global pool.
pub const MAX_POOLED_STACKS: usize = 256;

/// Maximum number of reusable 8 MiB root stacks retained for service-mode root calls.
pub const MAX_POOLED_ROOT_STACKS: usize = 64;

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

#[inline]
const fn round_up_page(size: usize, page: usize) -> usize {
    let rem = size % page;
    if rem == 0 {
        size
    } else {
        size.saturating_add(page - rem)
    }
}

/// A guard-paged virtual memory stack owned by a single [`crate::BexTask`].
pub struct BexTaskStack {
    /// Base address of the full mapping (starts with the `PROT_NONE` guard page).
    base: *mut u8,
    /// Total mapped bytes (`guard_size + usable_size`).
    total_size: usize,
    /// Guard page size (1 OS page on Unix).
    guard_size: usize,
    /// Usable stack bytes above the guard page.
    usable_size: usize,
}

unsafe impl Send for BexTaskStack {}
unsafe impl Sync for BexTaskStack {}

impl BexTaskStack {
    /// Like [`Self::allocate`], but returns `None` instead of panicking when the
    /// mapping fails (for example when the process hits its mapping limit).
    pub fn try_allocate(usable_bytes: usize) -> Option<Self> {
        #[cfg(unix)]
        {
            let page = os_page_size();
            let guard_size = page;
            let usable_size = round_up_page(usable_bytes.max(RUNTIME_STACK_RESERVE + page), page);
            let total_size = guard_size.checked_add(usable_size)?;
            // SAFETY: an anonymous private mapping with no address hint; the result is checked.
            let mapped = unsafe {
                libc::mmap(
                    ptr::null_mut(),
                    total_size,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_PRIVATE | libc::MAP_ANON,
                    -1,
                    0,
                )
            };
            if mapped == libc::MAP_FAILED || mapped.is_null() {
                return None;
            }
            // SAFETY: `mapped` is the start of our own `total_size`-byte mapping.
            if unsafe { libc::mprotect(mapped, guard_size, libc::PROT_NONE) } != 0 {
                // SAFETY: unmapping the mapping created above, once.
                unsafe { libc::munmap(mapped, total_size) };
                return None;
            }
            Some(Self {
                base: mapped.cast::<u8>(),
                total_size,
                guard_size,
                usable_size,
            })
        }
        #[cfg(not(unix))]
        {
            Some(Self::allocate(usable_bytes))
        }
    }

    /// Allocates a fresh guard-paged stack with `usable_bytes` of usable space.
    pub fn allocate(usable_bytes: usize) -> Self {
        let page = os_page_size();
        let guard_size = page;
        let usable_size = round_up_page(usable_bytes.max(RUNTIME_STACK_RESERVE + page), page);
        let total_size = guard_size
            .checked_add(usable_size)
            .expect("BexTaskStack size overflow");

        #[cfg(unix)]
        {
            let mapped = unsafe {
                libc::mmap(
                    ptr::null_mut(),
                    total_size,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_PRIVATE | libc::MAP_ANON,
                    -1,
                    0,
                )
            };
            assert!(
                mapped != libc::MAP_FAILED && !mapped.is_null(),
                "mmap failed allocating {total_size}-byte BexTaskStack"
            );
            let prot_rc = unsafe { libc::mprotect(mapped, guard_size, libc::PROT_NONE) };
            assert!(
                prot_rc == 0,
                "mprotect(PROT_NONE) failed on BexTaskStack guard page"
            );
            Self {
                base: mapped.cast::<u8>(),
                total_size,
                guard_size,
                usable_size,
            }
        }

        #[cfg(not(unix))]
        {
            use std::alloc::{Layout, alloc_zeroed, handle_alloc_error};
            let layout = Layout::from_size_align(total_size, page.max(16))
                .expect("valid BexTaskStack layout");
            let base = unsafe { alloc_zeroed(layout) };
            if base.is_null() {
                handle_alloc_error(layout);
            }
            Self {
                base,
                total_size,
                guard_size,
                usable_size,
            }
        }
    }

    /// Lowest usable stack address (immediately above the guard page).
    #[inline]
    pub fn stack_lo(&self) -> *mut u8 {
        unsafe { self.base.add(self.guard_size) }
    }

    /// Highest usable stack address (exclusive top of stack, 16-byte aligned).
    #[inline]
    pub fn stack_hi(&self) -> *mut u8 {
        let hi = unsafe { self.base.add(self.total_size) } as usize;
        (hi & !15) as *mut u8
    }

    /// Overflow threshold written into `OSWorkerHeader.stack_limit` while running
    /// (`stack_lo + RUNTIME_STACK_RESERVE`).
    #[inline]
    pub fn stack_limit(&self) -> *mut u8 {
        unsafe { self.stack_lo().add(RUNTIME_STACK_RESERVE) }
    }

    /// Usable byte size of this stack (excluding the guard page).
    #[inline]
    pub fn usable_size(&self) -> usize {
        self.usable_size
    }

    /// Base address of the mapping (start of the guard page).
    #[inline]
    pub fn guard_base(&self) -> *mut u8 {
        self.base
    }

    /// Byte size of the guard region.
    #[inline]
    pub fn guard_size(&self) -> usize {
        self.guard_size
    }
}

impl Drop for BexTaskStack {
    fn drop(&mut self) {
        if self.base.is_null() || self.total_size == 0 {
            return;
        }
        #[cfg(unix)]
        unsafe {
            let _ = libc::munmap(self.base.cast::<libc::c_void>(), self.total_size);
        }
        #[cfg(not(unix))]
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

/// Bounded global pool of standard-sized spawned-task stacks (cap [`MAX_POOLED_STACKS`]).
///
/// Overflow stacks are immediately dropped (`munmap`) so idle memory never grows
/// unboundedly after bursty fan-out workloads.
pub struct StackPool {
    standard_usable: usize,
    pooled: Mutex<Vec<BexTaskStack>>,
    /// 8 MiB root stacks reused by service-mode root calls (cap [`MAX_POOLED_ROOT_STACKS`]).
    pooled_roots: Mutex<Vec<BexTaskStack>>,
    /// Test hook (`checks` builds only): `BAML_TEST_FAIL_STACK_MAPS=spawn` or
    /// `root` makes every fallible acquisition of that kind fail, as when the
    /// kernel refuses a mapping.
    #[cfg(feature = "checks")]
    fail_maps: Option<String>,
}

impl StackPool {
    /// Creates a new stack pool caching stacks of size `standard_usable`.
    pub fn new(standard_usable: usize) -> Self {
        Self {
            standard_usable,
            pooled: Mutex::new(Vec::with_capacity(64)),
            pooled_roots: Mutex::new(Vec::new()),
            #[cfg(feature = "checks")]
            fail_maps: std::env::var("BAML_TEST_FAIL_STACK_MAPS").ok(),
        }
    }

    /// Whether the test hook fails acquisitions of `kind`.
    #[allow(clippy::unused_self)]
    fn failing(&self, kind: &str) -> bool {
        #[cfg(feature = "checks")]
        {
            self.fail_maps.as_deref() == Some(kind)
        }
        #[cfg(not(feature = "checks"))]
        {
            let _ = kind;
            false
        }
    }

    /// Acquires a standard spawned-task stack from the pool or maps a fresh one.
    pub fn acquire_task_stack(&self) -> BexTaskStack {
        if let Some(stack) = self.pooled.lock().unwrap().pop() {
            return stack;
        }
        BexTaskStack::allocate(self.standard_usable)
    }

    /// As [`Self::acquire_task_stack`], but returns `None` when a new mapping
    /// fails (out of memory, or out of kernel mappings).
    pub fn try_acquire_task_stack(&self) -> Option<BexTaskStack> {
        if self.failing("spawn") {
            return None;
        }
        if let Some(stack) = self.pooled.lock().unwrap().pop() {
            return Some(stack);
        }
        BexTaskStack::try_allocate(self.standard_usable)
    }

    /// Allocates an 8 MiB root entry task stack (never pooled).
    pub fn allocate_main_stack(&self) -> BexTaskStack {
        BexTaskStack::allocate(MAIN_STACK_USABLE)
    }

    /// Acquires an 8 MiB root stack for a service-mode root call, reusing a pooled
    /// one. Returns `None` when a new mapping fails.
    pub fn try_acquire_root_stack(&self) -> Option<BexTaskStack> {
        if self.failing("root") {
            return None;
        }
        if let Some(stack) = self.pooled_roots.lock().unwrap().pop() {
            return Some(stack);
        }
        BexTaskStack::try_allocate(MAIN_STACK_USABLE)
    }

    /// Returns a root stack taken with [`Self::try_acquire_root_stack`] to its bounded
    /// pool, or unmaps it when the pool is full or the size does not match.
    pub fn release_root_stack(&self, stack: BexTaskStack) {
        if stack.usable_size() < MAIN_STACK_USABLE {
            self.release(stack);
            return;
        }
        let mut guard = self.pooled_roots.lock().unwrap();
        if guard.len() < MAX_POOLED_ROOT_STACKS {
            guard.push(stack);
        } else {
            drop(guard);
            drop(stack);
        }
    }

    /// Returns `stack` to the bounded pool if it matches `standard_usable` and the
    /// pool has fewer than [`MAX_POOLED_STACKS`] entries; otherwise unmaps it immediately.
    pub fn release(&self, stack: BexTaskStack) {
        if stack.usable_size() != self.standard_usable {
            drop(stack);
            return;
        }
        let mut guard = self.pooled.lock().unwrap();
        if guard.len() < MAX_POOLED_STACKS {
            guard.push(stack);
        } else {
            drop(guard);
            drop(stack);
        }
    }

    /// Current number of cached stacks in the pool (for diagnostics and tests).
    pub fn pooled_count(&self) -> usize {
        self.pooled.lock().unwrap().len()
    }
}

impl Default for StackPool {
    fn default() -> Self {
        Self::new(task_stack_usable_bytes())
    }
}
