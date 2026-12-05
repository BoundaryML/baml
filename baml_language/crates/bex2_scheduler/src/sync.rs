//! Concurrency synchronization primitives for `bex2_scheduler`:
//! - [`CancelTokenInner`]: one-shot hierarchical DAG cancellation tokens (`new`, `any`, `cancel`, `is_cancelled`).
//! - [`SemaphoreInner`] & [`SemaphoreCoordinator`]: FIFO capacity-limited semaphores with
//!   single-permit (`acquire`/`with`) and multi-semaphore atomic admission (`Plan.semaphores`).
//! - [`AtomicLockTable`] & [`AtomicWaitTicket`]: reentrant per-`BexTask` canonical-order
//!   identity locks over `InstanceObject`s using GC-relocation-invariant 27-bit header IDs.

use std::{
    collections::{HashMap, VecDeque},
    ptr::{self, NonNull},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering, fence},
    },
};

use baml_heap2_types::{
    ArrayObject, ArrayStorageObject, InstanceObject, ThinPtr, Value, atomic_load_u128_relaxed,
    fnv1a_32, tag,
};
use bex2_heap::Heap;

use crate::{scheduler::SchedulerWakeGate, task::BexTask};

/// Atomically snapshots `(len, storage_ptr)` from an [`ArrayObject`] and emits
/// an `Acquire` fence so subsequent element reads synchronize with concurrent
/// `Array` growth/publication stores.
#[inline]
pub unsafe fn snapshot_array_len_and_storage(
    arr: *const ArrayObject,
) -> (usize, Option<ThinPtr<ArrayStorageObject>>) {
    let raw = unsafe { atomic_load_u128_relaxed((&raw const (*arr).len).cast::<u128>()) };
    fence(Ordering::Acquire);
    #[allow(clippy::cast_possible_truncation)]
    let len = raw as usize;
    #[allow(clippy::cast_possible_truncation)]
    let storage_addr = (raw >> 64) as usize;
    let storage = NonNull::new(storage_addr as *mut ()).map(|nn| unsafe { ThinPtr::from_addr(nn) });
    (len, storage)
}

// ============================================================================
// CancelToken
// ============================================================================

struct CancelTokenState {
    children: Vec<Weak<CancelTokenInner>>,
    tasks: Vec<(*mut BexTask, u32)>,
}

unsafe impl Send for CancelTokenState {}

/// Shared backing state for `baml.spawn.CancelToken` and every [`BexTask`]'s
/// implicit cancellation token.
pub struct CancelTokenInner {
    cancelled: AtomicBool,
    state: Mutex<CancelTokenState>,
}

unsafe impl Send for CancelTokenInner {}
unsafe impl Sync for CancelTokenInner {}

impl CancelTokenInner {
    /// Creates a fresh un-cancelled token.
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            cancelled: AtomicBool::new(false),
            state: Mutex::new(CancelTokenState {
                children: Vec::new(),
                tasks: Vec::new(),
            }),
        })
    }

    /// Creates a new token that fires when ANY input token in `parents` fires
    /// (strictly one-directional: cancelling the child never affects parents).
    pub fn any(parents: &[Arc<Self>]) -> Arc<Self> {
        let child = Self::new();
        for p in parents {
            Self::link_child(p, &child);
        }
        child
    }

    /// Returns `true` if cancellation has been requested on this token.
    ///
    /// Uses `Ordering::SeqCst` so post-`TASK_PARKING` Dekker checks on ARM64
    /// emit `LDAR` rather than `LDAPR` (which can reorder before prior `STLR`).
    #[inline]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Links `parent -> child` so firing `parent` automatically fires `child`.
    ///
    /// If `parent` is already cancelled, immediately cascades cancellation through
    /// `child` (and all of `child`'s descendants) via [`Self::fire`], returning any
    /// `(task, task_gen)` pairs that must be woken.
    pub fn link_child(parent: &Arc<Self>, child: &Arc<Self>) -> Vec<(*mut BexTask, u32)> {
        let mut to_wake = Vec::new();
        if Arc::ptr_eq(parent, child) {
            return to_wake;
        }
        if parent.is_cancelled() {
            child.fire(&mut to_wake);
            return to_wake;
        }
        let mut guard = parent.state.lock().unwrap();
        if parent.is_cancelled() {
            drop(guard);
            child.fire(&mut to_wake);
            return to_wake;
        }
        // Compact dead weak links opportunistically.
        if guard.children.len() >= 16 {
            guard.children.retain(|w| w.strong_count() > 0);
        }
        guard.children.push(Arc::downgrade(child));
        to_wake
    }

    /// Registers `(task, task_gen)` to be woken if this token fires.
    /// Returns `true` if the token was ALREADY cancelled.
    pub fn register_task(&self, task: *mut BexTask, task_gen: u32) -> bool {
        if self.is_cancelled() {
            return true;
        }
        let mut guard = self.state.lock().unwrap();
        if self.is_cancelled() {
            return true;
        }
        guard.tasks.push((task, task_gen));
        false
    }

    /// Removes `(task, task_gen)` when the task finishes cleanly.
    pub fn unregister_task(&self, task: *mut BexTask, task_gen: u32) {
        let mut guard = self.state.lock().unwrap();
        guard.tasks.retain(|&(t, g)| !(t == task && g == task_gen));
    }

    /// Transitions this token from un-cancelled to cancelled, cascading to all
    /// descendant tokens in the DAG, and appends all linked `(task, gen)` pairs
    /// into `to_wake`.
    ///
    /// Returns `true` iff THIS token transitioned `false -> true`.
    pub fn fire(self: &Arc<Self>, to_wake: &mut Vec<(*mut BexTask, u32)>) -> bool {
        if self
            .cancelled
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return false;
        }
        self.drain_and_cascade(to_wake);
        true
    }

    fn drain_and_cascade(&self, to_wake: &mut Vec<(*mut BexTask, u32)>) {
        let mut stack: Vec<Arc<Self>> = Vec::new();
        {
            let mut guard = self.state.lock().unwrap();
            to_wake.append(&mut guard.tasks);
            for weak in guard.children.drain(..) {
                if let Some(child) = weak.upgrade() {
                    stack.push(child);
                }
            }
        }
        while let Some(node) = stack.pop() {
            if node
                .cancelled
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
            {
                continue;
            }
            let mut guard = node.state.lock().unwrap();
            to_wake.append(&mut guard.tasks);
            for weak in guard.children.drain(..) {
                if let Some(child) = weak.upgrade() {
                    stack.push(child);
                }
            }
        }
    }
}

// ============================================================================
// Semaphore & Multi-Semaphore Atomic Admission
// ============================================================================

/// Shared backing state for a single `baml.sync.Semaphore` instance.
pub struct SemaphoreInner {
    pub id: u64,
    pub capacity: usize,
    pub active: AtomicUsize,
    pub queued: AtomicUsize,
}

impl SemaphoreInner {
    pub fn new(id: u64, capacity: usize) -> Arc<Self> {
        Arc::new(Self {
            id,
            capacity,
            active: AtomicUsize::new(0),
            queued: AtomicUsize::new(0),
        })
    }

    #[inline]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    #[inline]
    pub fn active_count(&self) -> usize {
        self.active.load(Ordering::Acquire)
    }

    #[inline]
    pub fn queued_count(&self) -> usize {
        self.queued.load(Ordering::Acquire)
    }
}

/// Hold object returned by `Semaphore._admit()` and referenced by `Permit`.
pub struct PermitHold {
    pub semaphore: Arc<SemaphoreInner>,
    pub admitted: AtomicBool,
    pub released: AtomicBool,
    /// Task currently parked inside `_wait_permit` waiting for this hold (if any).
    pub waiter: Mutex<Option<(*mut BexTask, u32)>>,
}

unsafe impl Send for PermitHold {}
unsafe impl Sync for PermitHold {}

impl PermitHold {
    #[inline]
    pub fn is_admitted(&self) -> bool {
        self.admitted.load(Ordering::SeqCst)
    }
}

/// Wrapper stored inside a `Permit` [`baml_heap2_types::RustInstanceObject`] so
/// GC-reclaimed permits automatically release their slot back to the semaphore
/// and wake any newly admitted waiters through `wake_gate`.
pub struct PermitDropGuard {
    pub hold: Arc<PermitHold>,
    /// Shared [`SemaphoreCoordinator`] kept alive by `Arc` so late GC drops are memory-safe.
    pub coordinator: Arc<SemaphoreCoordinator>,
    /// Lifetime-safe wakeup gate to wake newly admitted waiters when GC reclaims a `Permit`.
    pub wake_gate: Arc<SchedulerWakeGate>,
}

impl Drop for PermitDropGuard {
    fn drop(&mut self) {
        let wakes = self.coordinator.release_single(&self.hold);
        // `RustInstanceObject` drops run inside `PendingFinalizers::run_native_drops()`
        // AFTER Stop-The-World GC resumes (or on `Heap::drop`), so waking admitted
        // waiters through `self.wake_gate` is both deadlock-free and UAF-free even
        // after `Scheduler::drop`.
        for (task, task_gen) in wakes {
            unsafe { self.wake_gate.wake_task(task, task_gen) };
        }
    }
}

/// Payload stored inside a semaphore permit [`baml_heap2_types::RustInstanceObject`]:
/// either an unguarded `Arc<PermitHold>` (`baml.sync._admit`) or a GC-finalized
/// [`PermitDropGuard`] (`baml.sync.Permit`).
pub enum PermitHandle {
    Raw(Arc<PermitHold>),
    Guarded(PermitDropGuard),
}

impl PermitHandle {
    #[inline]
    pub fn hold(&self) -> &Arc<PermitHold> {
        match self {
            Self::Raw(h) => h,
            Self::Guarded(g) => &g.hold,
        }
    }
}

/// Entry in the FIFO semaphore admission queue (either a single-semaphore
/// `PermitHold` or a multi-semaphore `Plan.semaphores` spawn waiter).
enum SemWaitEntry {
    Single(Arc<PermitHold>),
    MultiSpawn {
        semaphores: Vec<(Arc<SemaphoreInner>, usize)>,
        task: *mut BexTask,
        task_gen: u32,
        admitted: Arc<AtomicBool>,
        withdrawn: Arc<AtomicBool>,
    },
}

unsafe impl Send for SemWaitEntry {}

struct SemRegistry {
    next_id: AtomicU64,
    /// Global FIFO queue across all semaphores for deadlock-free atomic multi-semaphore
    /// admission combined with single-semaphore `acquire` / `with`.
    waiters: Mutex<VecDeque<SemWaitEntry>>,
}

/// Coordinates FIFO single- and multi-semaphore admission for a [`crate::Scheduler`].
///
/// The internal lock is held ONLY for O(waiters) in-memory counter checks — NEVER
/// across GC, allocations, or BAML execution.
/// Normalized list of `(semaphore, required_slot_count)` pairs sorted by ID.
pub type SemaphoreNeedList = Vec<(Arc<SemaphoreInner>, usize)>;

pub struct SemaphoreCoordinator {
    reg: SemRegistry,
}

unsafe impl Send for SemaphoreCoordinator {}
unsafe impl Sync for SemaphoreCoordinator {}

impl SemaphoreCoordinator {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            reg: SemRegistry {
                next_id: AtomicU64::new(1),
                waiters: Mutex::new(VecDeque::new()),
            },
        })
    }

    /// Creates a new semaphore with `capacity` slots (`capacity > 0`).
    pub fn create_semaphore(&self, capacity: usize) -> Arc<SemaphoreInner> {
        let id = self.reg.next_id.fetch_add(1, Ordering::Relaxed);
        SemaphoreInner::new(id, capacity)
    }

    /// Implements `Semaphore._admit`: immediately takes a free slot if available
    /// and no earlier waiter is blocked on `sem`, otherwise enqueues a [`PermitHold`].
    pub fn admit_single(&self, sem: &Arc<SemaphoreInner>) -> Arc<PermitHold> {
        let mut queue = self.reg.waiters.lock().unwrap();
        let has_earlier = queue.iter().any(|entry| match entry {
            SemWaitEntry::Single(h) => {
                !h.released.load(Ordering::Relaxed) && h.semaphore.id == sem.id
            }
            SemWaitEntry::MultiSpawn {
                semaphores,
                admitted,
                withdrawn,
                ..
            } => {
                !admitted.load(Ordering::Relaxed)
                    && !withdrawn.load(Ordering::Relaxed)
                    && semaphores.iter().any(|(s, _)| s.id == sem.id)
            }
        });

        let active = sem.active.load(Ordering::Relaxed);
        if !has_earlier && active < sem.capacity {
            sem.active.store(active + 1, Ordering::Release);
            return Arc::new(PermitHold {
                semaphore: Arc::clone(sem),
                admitted: AtomicBool::new(true),
                released: AtomicBool::new(false),
                waiter: Mutex::new(None),
            });
        }

        let hold = Arc::new(PermitHold {
            semaphore: Arc::clone(sem),
            admitted: AtomicBool::new(false),
            released: AtomicBool::new(false),
            waiter: Mutex::new(None),
        });
        sem.queued.fetch_add(1, Ordering::Release);
        queue.push_back(SemWaitEntry::Single(Arc::clone(&hold)));
        hold
    }

    /// Registers `(task, task_gen)` as waiting on `hold`.
    /// Returns `true` if `hold` is ALREADY admitted (no need to park).
    pub fn register_permit_waiter(
        &self,
        hold: &Arc<PermitHold>,
        task: *mut BexTask,
        task_gen: u32,
    ) -> bool {
        let _queue = self.reg.waiters.lock().unwrap();
        if hold.admitted.load(Ordering::Acquire) {
            return true;
        }
        *hold.waiter.lock().unwrap() = Some((task, task_gen));
        false
    }

    /// Releases a single-semaphore [`PermitHold`] (or withdraws it from the wait queue),
    /// returning any `(task, gen)` pairs newly admitted by the freed slot.
    pub fn release_single(&self, hold: &Arc<PermitHold>) -> Vec<(*mut BexTask, u32)> {
        let mut to_wake = Vec::new();
        let mut queue = self.reg.waiters.lock().unwrap();
        if hold.released.swap(true, Ordering::AcqRel) {
            return to_wake;
        }
        *hold.waiter.lock().unwrap() = None;

        if hold.admitted.load(Ordering::Acquire) {
            let prev = hold.semaphore.active.fetch_sub(1, Ordering::AcqRel);
            debug_assert!(prev >= 1);
            Self::drain_eligible(&mut queue, &mut to_wake);
        } else {
            // Withdraw from queue without touching active_count.
            let mut removed = false;
            queue.retain(|entry| match entry {
                SemWaitEntry::Single(h) if Arc::ptr_eq(h, hold) => {
                    removed = true;
                    false
                }
                _ => true,
            });
            if removed {
                hold.semaphore.queued.fetch_sub(1, Ordering::AcqRel);
                Self::drain_eligible(&mut queue, &mut to_wake);
            }
        }
        to_wake
    }

    /// Attempts atomic multi-semaphore admission for a spawned task (`Plan.semaphores`).
    ///
    /// Aggregates duplicate semaphores into `(Arc<SemaphoreInner>, needed_count)`.
    /// Returns `Ok(normalized)` if all required slots were acquired immediately,
    /// or `Err((normalized, admitted_flag))` if the task was queued (holding ZERO
    /// slots while waiting).
    pub fn try_admit_spawn(
        &self,
        raw_sems: &[Arc<SemaphoreInner>],
        task: *mut BexTask,
        task_gen: u32,
    ) -> Result<SemaphoreNeedList, (SemaphoreNeedList, Arc<AtomicBool>)> {
        // Aggregate counts per unique semaphore ID in deterministic ascending ID order.
        let mut grouped: Vec<(Arc<SemaphoreInner>, usize)> = Vec::with_capacity(raw_sems.len());
        for s in raw_sems {
            if let Some((_, count)) = grouped.iter_mut().find(|(existing, _)| existing.id == s.id) {
                *count += 1;
            } else {
                grouped.push((Arc::clone(s), 1));
            }
        }
        grouped.sort_by_key(|(s, _)| s.id);

        let mut queue = self.reg.waiters.lock().unwrap();
        let can_admit_now = grouped.iter().all(|(sem, needed)| {
            let active = sem.active.load(Ordering::Relaxed);
            active.saturating_add(*needed) <= sem.capacity
        }) && !queue.iter().any(|entry| {
            // Respect FIFO: do not bypass an earlier live waiter on any of these semaphores.
            match entry {
                SemWaitEntry::Single(h) => {
                    !h.released.load(Ordering::Relaxed)
                        && grouped.iter().any(|(s, _)| s.id == h.semaphore.id)
                }
                SemWaitEntry::MultiSpawn {
                    semaphores,
                    admitted,
                    withdrawn,
                    ..
                } => {
                    !admitted.load(Ordering::Relaxed)
                        && !withdrawn.load(Ordering::Relaxed)
                        && semaphores
                            .iter()
                            .any(|(s, _)| grouped.iter().any(|(g, _)| g.id == s.id))
                }
            }
        });

        if can_admit_now {
            for (sem, needed) in &grouped {
                sem.active.fetch_add(*needed, Ordering::AcqRel);
            }
            return Ok(grouped);
        }

        // Queue without holding any slots; increment `queued` on each required semaphore.
        for (sem, _) in &grouped {
            sem.queued.fetch_add(1, Ordering::Release);
        }
        let admitted = Arc::new(AtomicBool::new(false));
        queue.push_back(SemWaitEntry::MultiSpawn {
            semaphores: grouped.clone(),
            task,
            task_gen,
            admitted: Arc::clone(&admitted),
            withdrawn: Arc::new(AtomicBool::new(false)),
        });
        Err((grouped, admitted))
    }

    /// Withdraws a cancelled multi-semaphore spawn waiter (or releases its slots if
    /// admission raced with cancellation), returning any tasks newly woken.
    pub fn cancel_or_withdraw_spawn(
        &self,
        task: *mut BexTask,
        task_gen: u32,
        sems: &[(Arc<SemaphoreInner>, usize)],
        admitted_flag: &Arc<AtomicBool>,
    ) -> Vec<(*mut BexTask, u32)> {
        let mut to_wake = Vec::new();
        let mut queue = self.reg.waiters.lock().unwrap();
        let mut found_in_queue = false;
        queue.retain(|entry| match entry {
            SemWaitEntry::MultiSpawn {
                semaphores,
                task: t,
                task_gen: g,
                admitted,
                withdrawn,
            } if *t == task && *g == task_gen => {
                found_in_queue = true;
                withdrawn.store(true, Ordering::Release);
                if !admitted.load(Ordering::Acquire) {
                    for (sem, _) in semaphores {
                        sem.queued.fetch_sub(1, Ordering::AcqRel);
                    }
                }
                false
            }
            _ => true,
        });

        if !found_in_queue && admitted_flag.swap(false, Ordering::AcqRel) {
            // Already admitted before cancellation ran: release the granted slots!
            for (sem, count) in sems {
                let prev = sem.active.fetch_sub(*count, Ordering::AcqRel);
                debug_assert!(prev >= *count);
            }
        }
        Self::drain_eligible(&mut queue, &mut to_wake);
        to_wake
    }

    /// Releases all multi-semaphore slots held by a completed spawned task,
    /// returning newly admitted tasks to wake.
    pub fn release_spawn_semaphores(
        &self,
        sems: &[(Arc<SemaphoreInner>, usize)],
    ) -> Vec<(*mut BexTask, u32)> {
        if sems.is_empty() {
            return Vec::new();
        }
        let mut to_wake = Vec::new();
        let mut queue = self.reg.waiters.lock().unwrap();
        for (sem, count) in sems {
            let prev = sem.active.fetch_sub(*count, Ordering::AcqRel);
            debug_assert!(prev >= *count);
        }
        Self::drain_eligible(&mut queue, &mut to_wake);
        to_wake
    }

    /// Scans `queue` in FIFO order, granting any entry whose required semaphores
    /// currently have enough free slots (without letting later entries starve
    /// an earlier waiter for the same semaphore).
    fn drain_eligible(queue: &mut VecDeque<SemWaitEntry>, to_wake: &mut Vec<(*mut BexTask, u32)>) {
        let mut blocked_sem_ids: Vec<u64> = Vec::new();
        let mut idx = 0;
        while idx < queue.len() {
            let action = match &queue[idx] {
                SemWaitEntry::Single(hold) => {
                    if hold.released.load(Ordering::Acquire) {
                        Some(true) // drop stale
                    } else if blocked_sem_ids.contains(&hold.semaphore.id) {
                        None
                    } else {
                        let active = hold.semaphore.active.load(Ordering::Relaxed);
                        if active < hold.semaphore.capacity {
                            hold.semaphore.active.store(active + 1, Ordering::Release);
                            hold.semaphore.queued.fetch_sub(1, Ordering::AcqRel);
                            hold.admitted.store(true, Ordering::SeqCst);
                            if let Some(target) = hold.waiter.lock().unwrap().take() {
                                to_wake.push(target);
                            }
                            Some(true) // admitted & remove
                        } else {
                            blocked_sem_ids.push(hold.semaphore.id);
                            None
                        }
                    }
                }
                SemWaitEntry::MultiSpawn {
                    semaphores,
                    task,
                    task_gen,
                    admitted,
                    withdrawn,
                } => {
                    if withdrawn.load(Ordering::Acquire) {
                        Some(true)
                    } else if semaphores
                        .iter()
                        .any(|(s, _)| blocked_sem_ids.contains(&s.id))
                    {
                        for (s, _) in semaphores {
                            if !blocked_sem_ids.contains(&s.id) {
                                blocked_sem_ids.push(s.id);
                            }
                        }
                        None
                    } else {
                        let all_fit = semaphores.iter().all(|(s, needed)| {
                            s.active.load(Ordering::Relaxed).saturating_add(*needed) <= s.capacity
                        });
                        if all_fit {
                            for (s, needed) in semaphores {
                                s.active.fetch_add(*needed, Ordering::AcqRel);
                                s.queued.fetch_sub(1, Ordering::AcqRel);
                            }
                            admitted.store(true, Ordering::SeqCst);
                            to_wake.push((*task, *task_gen));
                            Some(true)
                        } else {
                            for (s, _) in semaphores {
                                if !blocked_sem_ids.contains(&s.id) {
                                    blocked_sem_ids.push(s.id);
                                }
                            }
                            None
                        }
                    }
                }
            };

            if action == Some(true) {
                queue.remove(idx);
            } else {
                idx += 1;
            }
        }
    }
}

// ============================================================================
// baml.sync.atomic (GC-Relocation-Safe Reentrant Canonical Identity Locking)
// ============================================================================

/// Returns (or atomically assigns) a permanent, GC-relocation-invariant non-zero
/// identity ID stored in [`InstanceObject::identity_id`].
///
/// Safe across Cheney copying GC because `collector.rs` copies the `InstanceObject`
/// prefix (including `identity_id`) verbatim.
///
/// Checks `heap.contains(addr)` BEFORE attempting a CAS so read-only `.rodata`
/// instances never fault with SIGSEGV.
///
/// # Safety
/// `inst` must point to a valid, properly aligned [`InstanceObject`].
pub unsafe fn instance_identity_id(
    inst: ThinPtr<InstanceObject>,
    heap: &Heap,
    next_id: &AtomicU32,
) -> u32 {
    let atom = unsafe { inst.as_ref().identity_id() };
    let existing = atom.load(Ordering::Acquire);
    if existing != 0 {
        return existing;
    }
    let addr = inst.addr().as_ptr() as usize;
    if !heap.contains(addr) {
        // Non-heap (e.g. `.rodata`) instance: never mutate read-only memory!
        // Address is permanently immovable, so hash it into a non-zero 32-bit ID.
        return fnv1a_32(&addr.to_ne_bytes());
    }
    let fresh = loop {
        let n = next_id.fetch_add(1, Ordering::Relaxed);
        if n != 0 {
            break n;
        }
    };
    match atom.compare_exchange(0, fresh, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => fresh,
        Err(observed) => observed,
    }
}

/// Extracts sorted, deduplicated canonical identity IDs from `key`
/// (either a single `InstanceObject` or an `ArrayObject` of `InstanceObject`s).
pub fn extract_atomic_key_ids(key: Value, heap: &Heap, next_id: &AtomicU32) -> Vec<u32> {
    let mut ids = Vec::new();
    match key.type_id() {
        tag::INSTANCE => {
            if let Some(nn) = NonNull::new(key.as_ptr_unchecked().cast::<()>()) {
                let inst = unsafe { ThinPtr::<InstanceObject>::from_addr(nn) };
                ids.push(unsafe { instance_identity_id(inst, heap, next_id) });
            }
        }
        tag::ARRAY => {
            let arr = key.as_ptr_unchecked().cast::<ArrayObject>();
            if !arr.is_null() {
                let (len, storage) = unsafe { snapshot_array_len_and_storage(arr) };
                if len > 0
                    && let Some(storage) = storage
                {
                    let data = unsafe {
                        ArrayStorageObject::data_ptr_raw(storage.addr().as_ptr().cast::<u8>())
                    };
                    ids.reserve(len);
                    for i in 0..len {
                        let elem = unsafe { (*data.add(i)).get_relaxed() };
                        if elem.type_id() == tag::INSTANCE
                            && let Some(nn) = NonNull::new(elem.as_ptr_unchecked().cast::<()>())
                        {
                            let inst = unsafe { ThinPtr::<InstanceObject>::from_addr(nn) };
                            ids.push(unsafe { instance_identity_id(inst, heap, next_id) });
                        }
                    }
                }
            }
        }
        _ => {}
    }
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// Wait ticket returned by `baml.sync._enter` when any requested key is held by
/// another task.
pub struct AtomicWaitTicket {
    /// Sorted unique key IDs that still need to be acquired (excluding keys
    /// already re-entered by `task`).
    pub needed_ids: Vec<u32>,
    pub task: *mut BexTask,
    pub task_gen: u32,
    pub granted: AtomicBool,
    pub cancelled: AtomicBool,
}

unsafe impl Send for AtomicWaitTicket {}
unsafe impl Sync for AtomicWaitTicket {}

struct LockSlot {
    owner: *mut BexTask,
    depth: u32,
}

unsafe impl Send for LockSlot {}

struct AtomicTableInner {
    locks: HashMap<u32, LockSlot>,
    waiters: VecDeque<Arc<AtomicWaitTicket>>,
}

/// Reentrant per-[`BexTask`] canonical-order lock table powering `baml.sync.atomic`.
pub struct AtomicLockTable {
    next_identity_id: AtomicU32,
    inner: Mutex<AtomicTableInner>,
}

unsafe impl Send for AtomicLockTable {}
unsafe impl Sync for AtomicLockTable {}

impl AtomicLockTable {
    pub fn new() -> Self {
        Self {
            next_identity_id: AtomicU32::new(1),
            inner: Mutex::new(AtomicTableInner {
                locks: HashMap::new(),
                waiters: VecDeque::new(),
            }),
        }
    }

    /// Exposes the identity ID generator so `_enter` / `_exit` resolve stable IDs.
    #[inline]
    pub fn identity_counter(&self) -> &AtomicU32 {
        &self.next_identity_id
    }

    /// Implements `baml.sync._enter`:
    /// - Immediately increments `depth` for any key ID already held by `task`.
    /// - If ALL remaining key IDs are free and have no earlier queued waiter,
    ///   acquires all of them immediately and returns `None`.
    /// - Otherwise enqueues an [`AtomicWaitTicket`] (holding NONE of the remaining
    ///   keys while waiting) and returns `Some(ticket)`.
    pub fn enter(
        &self,
        task: *mut BexTask,
        task_gen: u32,
        ids: &[u32],
    ) -> Option<Arc<AtomicWaitTicket>> {
        if ids.is_empty() {
            return None;
        }
        let mut guard = self.inner.lock().unwrap();
        let mut needed = Vec::new();
        for &id in ids {
            if let Some(slot) = guard.locks.get_mut(&id)
                && slot.owner == task
            {
                slot.depth += 1;
            } else {
                needed.push(id);
            }
        }
        if needed.is_empty() {
            return None;
        }

        let all_free = needed
            .iter()
            .all(|id| guard.locks.get(id).is_none_or(|s| s.owner.is_null()));
        let blocked_by_earlier = guard.waiters.iter().any(|w| {
            !w.granted.load(Ordering::Relaxed)
                && !w.cancelled.load(Ordering::Relaxed)
                && w.needed_ids.iter().any(|id| needed.contains(id))
        });

        if all_free && !blocked_by_earlier {
            for id in needed {
                guard.locks.insert(
                    id,
                    LockSlot {
                        owner: task,
                        depth: 1,
                    },
                );
            }
            return None;
        }

        let ticket = Arc::new(AtomicWaitTicket {
            needed_ids: needed,
            task,
            task_gen,
            granted: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
        });
        guard.waiters.push_back(Arc::clone(&ticket));
        Some(ticket)
    }

    /// Checks whether `ticket` has already been granted (under table lock).
    pub fn is_granted(&self, ticket: &Arc<AtomicWaitTicket>) -> bool {
        let _guard = self.inner.lock().unwrap();
        ticket.granted.load(Ordering::SeqCst)
    }

    /// Withdraws a cancelled wait ticket from the queue (if not yet granted),
    /// returning any subsequent waiters that became eligible.
    pub fn cancel_ticket(&self, ticket: &Arc<AtomicWaitTicket>) -> Vec<(*mut BexTask, u32)> {
        let mut to_wake = Vec::new();
        let mut guard = self.inner.lock().unwrap();
        ticket.cancelled.store(true, Ordering::Release);
        guard.waiters.retain(|w| !Arc::ptr_eq(w, ticket));
        Self::grant_eligible(&mut guard, &mut to_wake);
        to_wake
    }

    /// Implements `baml.sync._exit`: decrements one level of hold for every key in `ids`
    /// currently held by `task` (skipping keys not held, e.g., when `_wait` was cancelled),
    /// and grants eligible queued tickets in FIFO order.
    pub fn exit(&self, task: *mut BexTask, ids: &[u32]) -> Vec<(*mut BexTask, u32)> {
        let mut to_wake = Vec::new();
        if ids.is_empty() {
            return to_wake;
        }
        let mut guard = self.inner.lock().unwrap();
        let mut released_any = false;
        for &id in ids {
            if let Some(slot) = guard.locks.get_mut(&id)
                && slot.owner == task
            {
                slot.depth -= 1;
                if slot.depth == 0 {
                    guard.locks.remove(&id);
                    released_any = true;
                }
            }
        }
        if released_any {
            Self::grant_eligible(&mut guard, &mut to_wake);
        }
        to_wake
    }

    /// Releases any leftover locks AND cancels/removes any queued wait tickets
    /// owned by `task` on abnormal task termination, waking newly eligible waiters.
    pub fn release_all_for_task(&self, task: *mut BexTask) -> Vec<(*mut BexTask, u32)> {
        let mut to_wake = Vec::new();
        let mut guard = self.inner.lock().unwrap();
        let before_locks = guard.locks.len();
        guard.locks.retain(|_, slot| slot.owner != task);
        let mut removed_waiters = false;
        guard.waiters.retain(|w| {
            if w.task == task {
                w.cancelled.store(true, Ordering::Release);
                removed_waiters = true;
                false
            } else {
                true
            }
        });
        if guard.locks.len() != before_locks || removed_waiters {
            Self::grant_eligible(&mut guard, &mut to_wake);
        }
        to_wake
    }

    fn grant_eligible(guard: &mut AtomicTableInner, to_wake: &mut Vec<(*mut BexTask, u32)>) {
        let mut blocked_ids: Vec<u32> = Vec::new();
        let mut idx = 0;
        while idx < guard.waiters.len() {
            let ticket = Arc::clone(&guard.waiters[idx]);
            if ticket.cancelled.load(Ordering::Acquire) || ticket.granted.load(Ordering::Acquire) {
                guard.waiters.remove(idx);
                continue;
            }
            let hits_blocked = ticket.needed_ids.iter().any(|id| blocked_ids.contains(id));
            let all_free = !hits_blocked
                && ticket
                    .needed_ids
                    .iter()
                    .all(|id| guard.locks.get(id).is_none_or(|s| s.owner.is_null()));
            if all_free {
                for &id in &ticket.needed_ids {
                    guard.locks.insert(
                        id,
                        LockSlot {
                            owner: ticket.task,
                            depth: 1,
                        },
                    );
                }
                ticket.granted.store(true, Ordering::SeqCst);
                to_wake.push((ticket.task, ticket.task_gen));
                guard.waiters.remove(idx);
            } else {
                for &id in &ticket.needed_ids {
                    if !blocked_ids.contains(&id) {
                        blocked_ids.push(id);
                    }
                }
                idx += 1;
            }
        }
    }
}

impl Default for AtomicLockTable {
    fn default() -> Self {
        Self::new()
    }
}

const _: () = assert!(ptr::null::<BexTask>().is_null());
