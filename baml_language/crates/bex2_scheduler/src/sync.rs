//! Synchronization for BAML tasks: the cancellation tree ([`CancelNode`]) and
//! `baml.spawn.CancelToken` ([`CancelTokenInner`]), semaphore slots and
//! `baml.sync.atomic` keys ([`AdmissionTable`]), and channels ([`ChannelInner`]).
//!
//! No lock here is held across a heap allocation, a safepoint or BAML code.
//! Tasks to wake are returned to the caller, which wakes them with no lock held.

use std::{
    cell::UnsafeCell,
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    ptr::{self, NonNull},
    sync::{
        Arc, Weak,
        atomic::{AtomicU8, AtomicUsize, fence},
    },
};

use bex2_abi::{
    array_storage_data_ptr, lazy_object_identity_id_u32, value_as_raw_ptr, value_layout,
};
use bex2_heap::{Heap, RootVisitor};
use bex2_heap_types::{
    ArrayObject, ArrayStorageObject, InstanceObject, ObjectLayout, ThinPtr, TraceRustPayload,
    Value, atomic_load_u128_relaxed,
};
use smallvec::SmallVec;

use crate::{
    scheduler::{SchedulerWakeGate, monotonic_now_ns},
    sync_primitives::{AtomicBool, AtomicPtr, AtomicU64, FastMutex, Mutex, MutexGuard, Ordering},
    task::{
        BexTask, BexTaskRef, CHANNEL_WAIT_CLOSED, CHANNEL_WAIT_OK, CHANNEL_WAIT_TIMED_OUT,
        TASK_PARKED,
    },
};

/// Atomically snapshots `(len, storage_ptr)` from an [`ArrayObject`] and emits
/// an `Acquire` fence so subsequent element reads synchronize with concurrent
/// `Array` growth/publication stores.
#[inline]
pub unsafe fn snapshot_array_len_and_storage(
    arr: *const ArrayObject,
) -> (usize, ThinPtr<ArrayStorageObject>) {
    // SAFETY: Caller guarantees `arr` is a valid aligned `ArrayObject` pointer.
    let raw = unsafe { atomic_load_u128_relaxed((&raw const (*arr).len).cast::<u128>()) };
    fence(Ordering::Acquire);
    #[allow(clippy::cast_possible_truncation)]
    let len = raw as usize;
    #[allow(clippy::cast_possible_truncation)]
    let storage_addr = (raw >> 64) as usize;
    // SAFETY: Non-null `ArrayStorageObject` address loaded atomically with `len`.
    let storage = unsafe { ThinPtr::from_addr(NonNull::new_unchecked(storage_addr as *mut ())) };
    (len, storage)
}

/// The elements of a BAML array, or none if `array` is not one.
///
/// # Safety
/// No collection may run while the iterator is in use.
pub(crate) unsafe fn array_elements(array: Value) -> impl Iterator<Item = Value> {
    let (len, data) = if unsafe { value_layout(array) } == Some(ObjectLayout::Array) {
        let arr = value_as_raw_ptr(array).cast::<ArrayObject>();
        let (len, storage) = unsafe { snapshot_array_len_and_storage(arr) };
        let data = unsafe { array_storage_data_ptr(storage.addr().as_ptr().cast::<u8>()) };
        (len, data)
    } else {
        (0, ptr::null_mut())
    };
    // SAFETY: `data` has `len` elements, which stay in place without a collection.
    (0..len).map(move |i| unsafe { (*data.add(i)).get_relaxed() })
}

/// Lists a node spreads its further children over, once it has
/// [`CANCEL_INLINE_MAX`], so that children finishing on several workers do not
/// contend for one lock.
pub(crate) const CANCEL_SHARD_COUNT: usize = 8;

/// Children a node keeps in its own list, which needs no allocation.
pub const CANCEL_INLINE_MAX: usize = 8;

const CANCELLED: u64 = 1;
const DEAD: u64 = 2;

/// The state of a node in use by `generation`, neither cancelled nor dead.
const fn live(generation: u32) -> u64 {
    (generation as u64) << 32
}

const fn generation_of(state: u64) -> u32 {
    (state >> 32) as u32
}

struct Children {
    head: *mut CancelNode,
    len: usize,
}

// SAFETY: the nodes are never freed while a list can reach them, and their
// links are used only under the lock of that list.
unsafe impl Send for Children {}

/// The children of one node, or one shard of them.
struct ChildList(Mutex<Children>);

#[repr(align(128))]
struct Shard(ChildList);

impl ChildList {
    fn new() -> Self {
        Self(Mutex::new(Children {
            head: ptr::null_mut(),
            len: 0,
        }))
    }

    /// Adds `node`. `children` must be this list, locked, and `node` must be on
    /// no other list whose lock the caller does not hold.
    unsafe fn push(&self, children: &mut Children, node: *mut CancelNode) {
        unsafe {
            *(*node).links.get() = Links {
                prev: ptr::null_mut(),
                next: children.head,
            };
            if !children.head.is_null() {
                (*(*children.head).links.get()).prev = node;
            }
            (*node)
                .on
                .store(ptr::from_ref(self).cast_mut(), Ordering::Release);
        }
        children.head = node;
        children.len += 1;
    }
}

impl Children {
    /// Takes `node` out. The caller must change `node.on` before it unlocks.
    unsafe fn remove(&mut self, node: *mut CancelNode) {
        unsafe {
            let Links { prev, next } = *(*node).links.get();
            if prev.is_null() {
                self.head = next;
            } else {
                (*(*prev).links.get()).next = next;
            }
            if !next.is_null() {
                (*(*next).links.get()).prev = prev;
            }
        }
        self.len -= 1;
    }

    /// As [`Self::remove`], for the first node.
    unsafe fn pop(&mut self) -> Option<*mut CancelNode> {
        let node = self.head;
        (!node.is_null()).then(|| {
            unsafe { self.remove(node) };
            node
        })
    }
}

#[derive(Clone, Copy)]
struct Links {
    prev: *mut CancelNode,
    next: *mut CancelNode,
}

/// A task's place in the cancellation tree: cancelling a node cancels every
/// node below it.
///
/// Whoever takes a node off a list either puts it on another or cancels it
/// before unlocking the list, so a cancellation never misses a node on the
/// move. In particular, a finishing node moves its children to its own parent.
///
/// Lock order: the list of an ancestor, the list of a descendant, the tokens of
/// a node, the state of a token.
pub struct CancelNode {
    /// `generation << 32 | DEAD | CANCELLED`. Set before the lists are searched,
    /// and read again under their locks.
    state: AtomicU64,
    /// The task this node is part of. Set once, before the node is shared.
    owner: UnsafeCell<*mut BexTask>,
    /// The list this node is on. Changes only under the lock of that list, and
    /// once null stays null for this generation.
    on: AtomicPtr<ChildList>,
    /// Guarded by the lock of the list this node is on.
    links: UnsafeCell<Links>,
    inline: ChildList,
    /// Whether this generation uses `shards`. Set under the lock of `inline`.
    sharded: AtomicBool,
    /// Allocated on first use and kept until the node is dropped, so a child
    /// can always lock the list it read from `on`.
    shards: AtomicPtr<[Shard; CANCEL_SHARD_COUNT]>,
    tokens: Mutex<Vec<Arc<CancelTokenInner>>>,
}

// SAFETY: see the guards documented on each field.
unsafe impl Send for CancelNode {}
// SAFETY: as above.
unsafe impl Sync for CancelNode {}

impl Drop for CancelNode {
    fn drop(&mut self) {
        let shards = self.shards.load(Ordering::Acquire);
        if !shards.is_null() {
            // SAFETY: allocated by `link_child`, and nobody else uses the node now.
            drop(unsafe { Box::from_raw(shards) });
        }
    }
}

impl CancelNode {
    /// Creates a dead node, to be activated for each task that uses it.
    pub fn new(owner_task: *mut BexTask) -> Self {
        Self {
            state: AtomicU64::new(DEAD),
            owner: UnsafeCell::new(owner_task),
            on: AtomicPtr::new(ptr::null_mut()),
            links: UnsafeCell::new(Links {
                prev: ptr::null_mut(),
                next: ptr::null_mut(),
            }),
            inline: ChildList::new(),
            sharded: AtomicBool::new(false),
            shards: AtomicPtr::new(ptr::null_mut()),
            tokens: Mutex::new(Vec::new()),
        }
    }

    /// # Safety
    /// Must only be called before the node is shared.
    #[inline]
    pub unsafe fn set_owner_task(&self, owner_task: *mut BexTask) {
        // SAFETY: not shared yet.
        unsafe { *self.owner.get() = owner_task };
    }

    /// Returns the task this node is part of.
    #[inline]
    pub fn owner_task(&self) -> *mut BexTask {
        // SAFETY: never changes once the node is shared.
        unsafe { *self.owner.get() }
    }

    /// Prepares this new or finished node for a task of generation `new_gen`.
    #[inline]
    pub fn activate(&self, new_gen: u32) {
        self.on.store(ptr::null_mut(), Ordering::Relaxed);
        self.sharded.store(false, Ordering::Relaxed);
        self.state.store(live(new_gen), Ordering::Release);
    }

    /// Whether this node was cancelled. `SeqCst`, because a parking task reads
    /// this after it stores its state, and a canceller does the reverse.
    #[inline]
    pub fn is_cancelled(&self) -> bool {
        self.state.load(Ordering::SeqCst) & CANCELLED != 0
    }

    /// Whether this node has had more than [`CANCEL_INLINE_MAX`] children at once.
    #[inline]
    pub fn is_sharded(&self) -> bool {
        self.sharded.load(Ordering::Acquire)
    }

    fn generation(&self) -> u32 {
        generation_of(self.state.load(Ordering::SeqCst))
    }

    /// Cancels this node alone, if `generation` is alive and not cancelled yet.
    fn mark(&self, generation: u32) -> bool {
        let old = live(generation);
        self.state
            .compare_exchange(old, old | CANCELLED, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }

    /// Every list of children. The caller must lock each before it asks for the
    /// next: `sharded` is only certain once `inline` has been locked.
    fn lists(&self) -> impl Iterator<Item = &ChildList> {
        let shards = std::iter::once_with(|| {
            self.is_sharded()
                // SAFETY: set before `sharded`, and never freed while in use.
                .then(|| unsafe { &*self.shards.load(Ordering::Acquire) })
        });
        std::iter::once(&self.inline).chain(shards.flatten().flatten().map(|shard| &shard.0))
    }

    /// Links the new `child` below `parent`, or cancels it if `parent` is
    /// cancelled. `shard` spreads the children of one parent over its lists.
    ///
    /// # Safety
    /// Both must be live nodes that never move. The caller must be the task that
    /// owns `parent`, and `child` must never have been linked.
    pub unsafe fn link_child(
        parent: *mut Self,
        child: *mut Self,
        shard: usize,
        to_wake: &mut Vec<(*mut BexTask, u32)>,
    ) {
        let p = unsafe { &*parent };
        let mut list = &p.inline;
        let mut children = list.0.lock();
        if children.len >= CANCEL_INLINE_MAX {
            // Set up under the inline lock. A canceller drains the inline list
            // first, so it either sees the shards or has already set CANCELLED.
            let mut shards = p.shards.load(Ordering::Acquire);
            if shards.is_null() {
                shards = Box::into_raw(Box::new(std::array::from_fn(|_| Shard(ChildList::new()))));
                p.shards.store(shards, Ordering::Release);
            }
            p.sharded.store(true, Ordering::Release);
            drop(children);
            // SAFETY: never freed while `parent` is in use.
            list = unsafe { &(&*shards)[shard % CANCEL_SHARD_COUNT].0 };
            children = list.0.lock();
        }
        if p.is_cancelled() {
            drop(children);
            unsafe { Self::cancel_subtree(child, (*child).generation(), to_wake) };
        } else {
            unsafe { list.push(&mut children, child) };
        }
    }

    /// Cancels `root` and everything below it, if `expected_gen` is alive and
    /// not cancelled yet; returns whether it was. Adds the cancelled tasks to
    /// `to_wake`.
    ///
    /// # Safety
    /// `root` must be a node that never moves.
    pub unsafe fn cancel_subtree(
        root: *mut Self,
        expected_gen: u32,
        to_wake: &mut Vec<(*mut BexTask, u32)>,
    ) -> bool {
        let marked = unsafe { (*root).mark(expected_gen) };
        if marked {
            unsafe { Self::cancel_below(vec![(root, expected_gen)], to_wake) };
        }
        marked
    }

    /// Cancels everything below the nodes in `marked`, which are cancelled
    /// already, and adds them all to `to_wake`.
    unsafe fn cancel_below(
        mut marked: Vec<(*mut Self, u32)>,
        to_wake: &mut Vec<(*mut BexTask, u32)>,
    ) {
        while let Some((node, generation)) = marked.pop() {
            let n = unsafe { &*node };
            to_wake.push((n.owner_task(), generation));
            for list in n.lists() {
                let mut children = list.0.lock();
                // If the node has finished, it cancelled its children itself,
                // and these may belong to the next task that uses it.
                if n.generation() != generation {
                    break;
                }
                while let Some(child) = unsafe { children.pop() } {
                    let c = unsafe { &*child };
                    let child_gen = c.generation();
                    if c.mark(child_gen) {
                        marked.push((child, child_gen));
                    }
                    c.on.store(ptr::null_mut(), Ordering::Release);
                }
            }
        }
    }

    /// Takes `self` off the list it is on, and returns that list, still locked.
    fn leave_list(&self) -> Option<(&ChildList, MutexGuard<'_, Children>)> {
        loop {
            // SAFETY: lists live as long as the nodes, which outlast this call.
            let list = unsafe { self.on.load(Ordering::Acquire).as_ref() }?;
            let mut children = list.0.lock();
            if ptr::eq(self.on.load(Ordering::Relaxed), list) {
                unsafe { children.remove(ptr::from_ref(self).cast_mut()) };
                self.on.store(ptr::null_mut(), Ordering::Relaxed);
                return Some((list, children));
            }
        }
    }

    /// Ends this generation of `node`. Its children, which outlive it, get its
    /// tokens and move to its parent, or are cancelled if it was.
    ///
    /// # Safety
    /// `node` must be a node that never moves, and the caller the task that owns it.
    pub unsafe fn finish(node: *mut Self, to_wake: &mut Vec<(*mut BexTask, u32)>) {
        let n = unsafe { &*node };
        let mut parent = n.leave_list();
        let state = n.state.fetch_or(DEAD, Ordering::SeqCst);
        let tokens = std::mem::take(&mut *n.tokens.lock());
        let mut cancelled = Vec::new();
        for list in n.lists() {
            let mut children = list.0.lock();
            while let Some(child) = unsafe { children.pop() } {
                let c = unsafe { &*child };
                let child_gen = c.generation();
                let fired = tokens
                    .iter()
                    .any(|token| c.add_token(child_gen, token) == Some(true));
                if state & CANCELLED != 0 || fired {
                    if c.mark(child_gen) {
                        cancelled.push((child, child_gen));
                    }
                    c.on.store(ptr::null_mut(), Ordering::Release);
                } else if let Some((parent_list, siblings)) = &mut parent {
                    unsafe { parent_list.push(siblings, child) };
                } else {
                    c.on.store(ptr::null_mut(), Ordering::Release);
                }
            }
        }
        drop(parent);
        for token in &tokens {
            token.unregister_task(n.owner_task(), generation_of(state));
        }
        unsafe { Self::cancel_below(cancelled, to_wake) };
    }

    /// Registers `generation` with `token`, once. Returns whether the token has
    /// already fired, or `None` if `generation` has finished.
    fn add_token(&self, generation: u32, token: &Arc<CancelTokenInner>) -> Option<bool> {
        let mut tokens = self.tokens.lock();
        // `finish` sets DEAD before it takes the tokens.
        if self.state.load(Ordering::SeqCst) & !CANCELLED != live(generation) {
            return None;
        }
        // A child can get a token from its spawn and from each ancestor that finishes.
        if tokens.iter().any(|held| Arc::ptr_eq(held, token)) {
            return Some(false);
        }
        let fired = token.register_task(self.owner_task(), generation);
        if !fired {
            tokens.push(Arc::clone(token));
        }
        Some(fired)
    }

    /// Makes `token` cancel `node` when it fires, or now if it already has.
    /// Returns `false` if `node_gen` has finished.
    ///
    /// # Safety
    /// `node` must be a node that never moves.
    pub unsafe fn attach_ext_token(
        node: *mut Self,
        node_gen: u32,
        token: &Arc<CancelTokenInner>,
        to_wake: &mut Vec<(*mut BexTask, u32)>,
    ) -> bool {
        let added = unsafe { (*node).add_token(node_gen, token) };
        if added == Some(true) {
            unsafe { Self::cancel_subtree(node, node_gen, to_wake) };
        }
        added.is_some()
    }
}

#[derive(Default)]
struct CancelTokenState {
    children: Vec<Weak<CancelTokenInner>>,
    /// Tokens that fire this one. They only refer back weakly, so without this
    /// an `any` between two tokens would die with the program's last reference
    /// to it and cut them apart. Emptied when this token fires.
    parents: Vec<Arc<CancelTokenInner>>,
    tasks: HashSet<BexTaskRef>,
}

/// A `baml.spawn.CancelToken`. Tasks spawned without one do not need it: they
/// are cancelled through their [`CancelNode`].
pub struct CancelTokenInner {
    /// Set before `state` is emptied, and read again under its lock.
    cancelled: AtomicBool,
    state: Mutex<CancelTokenState>,
}

impl Drop for CancelTokenInner {
    /// Frees a chain of parents one at a time instead of recursively, since
    /// `token = CancelToken.any([token, ..])` in a loop makes one of any length.
    fn drop(&mut self) {
        let mut pending = std::mem::take(&mut self.state.lock().parents);
        while let Some(parent) = pending.pop() {
            if let Some(last) = Arc::into_inner(parent) {
                pending.append(&mut last.state.lock().parents);
            }
        }
    }
}

impl CancelTokenInner {
    /// Creates a token that has not fired.
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            cancelled: AtomicBool::new(false),
            state: Mutex::new(CancelTokenState::default()),
        })
    }

    /// Creates a token that fires when any of `parents` does. Firing it does
    /// not affect them.
    pub fn any(parents: &[Arc<Self>]) -> Arc<Self> {
        let child = Self::new();
        for parent in parents {
            Self::link_child(parent, &child);
        }
        child
    }

    /// Whether this token has fired. `SeqCst` as in [`CancelNode::is_cancelled`].
    #[inline]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Makes `parent` fire `child` when it fires, or now if it already has;
    /// returns the tasks that cancels. `child` keeps `parent` alive until it
    /// fires, so links must not form a cycle.
    pub fn link_child(parent: &Arc<Self>, child: &Arc<Self>) -> Vec<(*mut BexTask, u32)> {
        let mut tasks = Vec::new();
        if Arc::ptr_eq(parent, child) {
            return tasks;
        }
        let mut state = parent.state.lock();
        if parent.is_cancelled() {
            drop(state);
            child.fire(&mut tasks);
            return tasks;
        }
        if state.children.len() >= 16 {
            state.children.retain(|weak| weak.strong_count() > 0);
        }
        state.children.push(Arc::downgrade(child));
        drop(state);
        let mut state = child.state.lock();
        // A token that has fired needs no parents.
        if !child.is_cancelled() {
            state.parents.push(Arc::clone(parent));
        }
        tasks
    }

    /// Adds a task for [`Self::fire`] to report. Returns `true`, and does
    /// nothing, if this token has already fired.
    pub fn register_task(&self, task: *mut BexTask, task_gen: u32) -> bool {
        let mut state = self.state.lock();
        let fired = self.is_cancelled();
        if !fired {
            state.tasks.insert(BexTaskRef::new(task, task_gen));
        }
        fired
    }

    /// Removes a task that has finished.
    pub fn unregister_task(&self, task: *mut BexTask, task_gen: u32) {
        let mut state = self.state.lock();
        state.tasks.remove(&BexTaskRef::new(task, task_gen));
    }

    /// Fires this token and those below it, and adds their tasks to `tasks`,
    /// for the caller to cancel. Returns whether this token had not fired yet.
    pub fn fire(self: &Arc<Self>, tasks: &mut Vec<(*mut BexTask, u32)>) -> bool {
        let mut fired = false;
        let mut pending = vec![Arc::clone(self)];
        while let Some(token) = pending.pop() {
            if token.cancelled.swap(true, Ordering::SeqCst) {
                continue;
            }
            fired = true;
            // Its parents are dropped after its lock is released.
            let state = std::mem::take(&mut *token.state.lock());
            tasks.extend(state.tasks.iter().map(|task| (task.ptr, task.generation)));
            pending.extend(state.children.iter().filter_map(Weak::upgrade));
        }
        fired
    }
}

/// Tasks to wake once the lock that let them go on is released. Mostly one,
/// which needs no allocation.
#[derive(Default)]
pub struct WakeList {
    first: Option<(*mut BexTask, u32)>,
    rest: Vec<(*mut BexTask, u32)>,
}

impl WakeList {
    fn push(&mut self, task: BexTaskRef) {
        let task = (task.ptr, task.generation);
        if self.first.is_none() {
            self.first = Some(task);
        } else {
            self.rest.push(task);
        }
    }
}

impl IntoIterator for WakeList {
    type Item = (*mut BexTask, u32);
    type IntoIter =
        std::iter::Chain<std::option::IntoIter<Self::Item>, std::vec::IntoIter<Self::Item>>;

    fn into_iter(self) -> Self::IntoIter {
        self.first.into_iter().chain(self.rest)
    }
}

/// A `baml.sync.Semaphore`. The counts change only under the lock of the
/// [`AdmissionTable`] and can be read without it.
pub struct SemaphoreInner {
    /// `u64`, not `usize`: the program's `int` must read back unchanged on wasm32.
    capacity: u64,
    active: AtomicUsize,
    queued: AtomicUsize,
}

impl SemaphoreInner {
    pub fn new(capacity: u64) -> Arc<Self> {
        Arc::new(Self {
            capacity,
            active: AtomicUsize::new(0),
            queued: AtomicUsize::new(0),
        })
    }

    #[inline]
    pub fn capacity(&self) -> u64 {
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

/// One thing a [`Ticket`] waits for.
pub enum Need {
    /// A slot of a semaphore.
    Slot(Arc<SemaphoreInner>),
    /// An object for `baml.sync.atomic`, named by [`atomic_key_id`].
    Key(u64),
}

impl Need {
    /// One slot of each of `semaphores`, however often it is listed.
    pub fn slots(mut semaphores: Vec<Arc<SemaphoreInner>>) -> impl Iterator<Item = Self> {
        semaphores.sort_unstable_by_key(Arc::as_ptr);
        semaphores.dedup_by(|a, b| Arc::ptr_eq(a, b));
        semaphores.into_iter().map(Self::Slot)
    }

    /// Distinct for every semaphore and key in use: an address, or an odd number.
    fn id(&self) -> u64 {
        match self {
            Self::Slot(semaphore) => Arc::as_ptr(semaphore) as u64,
            Self::Key(id) => *id,
        }
    }
}

/// Nearly every ticket has one need, which then takes no allocation of its own.
type Needs = SmallVec<[Need; 1]>;

const TICKET_WAITING: u8 = 0;
const TICKET_GRANTED: u8 = 1;
const TICKET_RELEASED: u8 = 2;
const TICKET_WITHDRAWN: u8 = 3;

/// A request for everything in `needs` at once. Holds none of it while it waits.
pub struct Ticket {
    needs: Needs,
    /// Woken when the ticket is granted.
    task: BexTaskRef,
    arrival: u64,
    /// `TICKET_*`. Changes only under the lock of the [`AdmissionTable`].
    state: AtomicU8,
}

impl Ticket {
    /// Whether this was granted. Stays true once it is given back, so a task that
    /// is still about to look does not wait for it again.
    #[inline]
    pub fn is_granted(&self) -> bool {
        matches!(
            self.state.load(Ordering::SeqCst),
            TICKET_GRANTED | TICKET_RELEASED
        )
    }

    /// Whether this waits for `baml.sync.atomic` keys and not semaphore slots.
    pub fn is_for_keys(&self) -> bool {
        matches!(self.needs[..], [Need::Key(_), ..])
    }
}

struct KeyHold {
    owner: BexTaskRef,
    /// `atomic` blocks the owner is inside of on this key.
    depth: u32,
}

#[derive(Default)]
struct Admissions {
    held_keys: HashMap<u64, KeyHold>,
    /// Waiting tickets by `(need, arrival)`, once for each of their needs.
    waiting: BTreeMap<(u64, u64), Arc<Ticket>>,
    arrivals: u64,
}

impl Admissions {
    fn has_room(&self, need: &Need) -> bool {
        match need {
            Need::Slot(semaphore) => (semaphore.active_count() as u64) < semaphore.capacity,
            Need::Key(id) => !self.held_keys.contains_key(id),
        }
    }

    fn try_take(&mut self, needs: &[Need], owner: BexTaskRef) -> bool {
        if !needs.iter().all(|need| self.has_room(need)) {
            return false;
        }
        for need in needs {
            match need {
                Need::Slot(semaphore) => {
                    semaphore.active.fetch_add(1, Ordering::Release);
                }
                Need::Key(id) => {
                    self.held_keys.insert(*id, KeyHold { owner, depth: 1 });
                }
            }
        }
        true
    }

    fn ticket(&mut self, needs: Needs, task: BexTaskRef, state: u8) -> Arc<Ticket> {
        self.arrivals += 1;
        Arc::new(Ticket {
            needs,
            task,
            arrival: self.arrivals,
            state: AtomicU8::new(state),
        })
    }

    fn enqueue(&mut self, needs: Needs, task: BexTaskRef) -> Arc<Ticket> {
        let ticket = self.ticket(needs, task, TICKET_WAITING);
        for need in &ticket.needs {
            if let Need::Slot(semaphore) = need {
                semaphore.queued.fetch_add(1, Ordering::Release);
            }
            self.waiting
                .insert((need.id(), ticket.arrival), Arc::clone(&ticket));
        }
        ticket
    }

    fn dequeue(&mut self, ticket: &Ticket) {
        for need in &ticket.needs {
            if let Need::Slot(semaphore) = need {
                semaphore.queued.fetch_sub(1, Ordering::Release);
            }
            self.waiting.remove(&(need.id(), ticket.arrival));
        }
    }

    /// Grants tickets waiting for `need`, in order of arrival, while it has
    /// room. A ticket that also waits for something else is passed over, so it
    /// does not hold up the others.
    fn admit(&mut self, need: &Need, wakes: &mut WakeList) {
        let id = need.id();
        let mut next = 0;
        while self.has_room(need)
            && let Some((&(_, arrival), ticket)) =
                self.waiting.range((id, next)..=(id, u64::MAX)).next()
        {
            #[cfg(test)]
            admission_tests::VISITS.with(|visits| visits.set(visits.get() + 1));
            let ticket = Arc::clone(ticket);
            next = arrival + 1;
            if self.try_take(&ticket.needs, ticket.task) {
                self.dequeue(&ticket);
                ticket.state.store(TICKET_GRANTED, Ordering::SeqCst);
                wakes.push(ticket.task);
            }
        }
    }

    fn release(&mut self, ticket: &Ticket, wakes: &mut WakeList) {
        match ticket.state.load(Ordering::SeqCst) {
            TICKET_WAITING => {
                ticket.state.store(TICKET_WITHDRAWN, Ordering::SeqCst);
                self.dequeue(ticket);
            }
            TICKET_GRANTED => {
                ticket.state.store(TICKET_RELEASED, Ordering::SeqCst);
                for need in &ticket.needs {
                    match need {
                        Need::Slot(semaphore) => {
                            semaphore.active.fetch_sub(1, Ordering::Release);
                        }
                        Need::Key(id) => {
                            self.held_keys.remove(id);
                        }
                    }
                }
                for need in &ticket.needs {
                    self.admit(need, wakes);
                }
            }
            _ => {}
        }
    }
}

/// Who holds, and who waits for, the semaphores and `baml.sync.atomic` keys of
/// a [`crate::Scheduler`].
#[derive(Default)]
pub struct AdmissionTable(FastMutex<Admissions>);

impl AdmissionTable {
    /// Asks for all of `needs` for a task. If the ticket is not granted yet, the
    /// task is woken when it is.
    pub fn request(
        &self,
        needs: impl IntoIterator<Item = Need>,
        task: *mut BexTask,
        task_gen: u32,
    ) -> Arc<Ticket> {
        let needs = needs.into_iter().collect::<Needs>();
        let task = BexTaskRef::new(task, task_gen);
        let mut table = self.0.lock();
        if table.try_take(&needs, task) {
            table.ticket(needs, task, TICKET_GRANTED)
        } else {
            table.enqueue(needs, task)
        }
    }

    /// Gives back what `ticket` holds, or withdraws it if it is still waiting.
    /// Does nothing the second time.
    pub fn release(&self, ticket: &Ticket) -> WakeList {
        let mut wakes = WakeList::default();
        self.0.lock().release(ticket, &mut wakes);
        wakes
    }

    /// Implements `baml.sync._enter`: re-enters the keys the task holds and takes
    /// the others, or returns a ticket for them if any is held by another task.
    pub fn enter(
        &self,
        task: *mut BexTask,
        task_gen: u32,
        mut keys: Vec<u64>,
    ) -> Option<Arc<Ticket>> {
        let owner = BexTaskRef::new(task, task_gen);
        let mut table = self.0.lock();
        keys.retain(|key| match table.held_keys.get_mut(key) {
            Some(hold) if hold.owner == owner => {
                hold.depth += 1;
                false
            }
            _ => true,
        });
        let needs: Needs = keys.into_iter().map(Need::Key).collect();
        (!table.try_take(&needs, owner)).then(|| table.enqueue(needs, owner))
    }

    /// Implements `baml.sync._exit`: leaves those of `keys` that the task holds.
    pub fn exit(&self, task: *mut BexTask, task_gen: u32, keys: &[u64]) -> WakeList {
        let owner = BexTaskRef::new(task, task_gen);
        let mut wakes = WakeList::default();
        let mut table = self.0.lock();
        let mut freed = Vec::new();
        for &key in keys {
            if let Some(hold) = table.held_keys.get_mut(&key)
                && hold.owner == owner
            {
                hold.depth -= 1;
                if hold.depth == 0 {
                    table.held_keys.remove(&key);
                    freed.push(Need::Key(key));
                }
            }
        }
        for key in &freed {
            table.admit(key, &mut wakes);
        }
        wakes
    }

    /// Releases every key the task holds or waits for.
    pub fn release_keys_of(&self, task: *mut BexTask, task_gen: u32) -> WakeList {
        let owner = BexTaskRef::new(task, task_gen);
        let mut wakes = WakeList::default();
        let mut table = self.0.lock();
        let waiting: Vec<_> = table
            .waiting
            .values()
            .filter(|ticket| ticket.task == owner && ticket.is_for_keys())
            .cloned()
            .collect();
        for ticket in waiting {
            table.release(&ticket, &mut wakes);
        }
        let held: Vec<_> = table
            .held_keys
            .extract_if(|_, hold| hold.owner == owner)
            .map(|(key, _)| Need::Key(key))
            .collect();
        for key in &held {
            table.admit(key, &mut wakes);
        }
        wakes
    }

    /// Every `(waiting_task, holding_task)` pair of `baml.sync.atomic` right now,
    /// once each.
    pub fn blocked_by(&self) -> Vec<(BexTaskRef, BexTaskRef)> {
        let table = self.0.lock();
        let mut seen = HashSet::new();
        table
            .waiting
            .iter()
            .filter_map(|((id, _), ticket)| Some((ticket.task, table.held_keys.get(id)?.owner)))
            .filter(|pair| seen.insert(*pair))
            .collect()
    }
}

/// The payload of a `Permit`. Gives its slot back when it is collected.
pub(crate) struct PermitDropGuard {
    pub ticket: Arc<Ticket>,
    pub admissions: Arc<AdmissionTable>,
    pub wake_gate: Arc<SchedulerWakeGate>,
}

impl Drop for PermitDropGuard {
    fn drop(&mut self) {
        // Runs after the world resumes, or when the heap is dropped, which can
        // be after the scheduler is gone. The gate allows for both.
        for (task, task_gen) in self.admissions.release(&self.ticket) {
            unsafe { self.wake_gate.wake_task(task, task_gen) };
        }
    }
}

/// Names `inst` for `baml.sync.atomic`: the same number for as long as it lives,
/// although collections move it.
///
/// Objects outside the heap never move, and may be read-only, so they are named
/// by their address, which is even. Others get a number of their own, made odd.
///
/// # Safety
/// `inst` must point to a valid [`InstanceObject`].
pub unsafe fn atomic_key_id(inst: ThinPtr<InstanceObject>, heap: &Heap) -> u64 {
    let addr = inst.addr().as_ptr() as usize;
    if heap.contains(addr) {
        let id = lazy_object_identity_id_u32(unsafe { inst.as_ref().identity_id() });
        (u64::from(id) << 1) | 1
    } else {
        addr as u64
    }
}

/// The distinct keys named by the argument of `baml.sync.atomic`, an instance or
/// an array of them.
pub fn extract_atomic_key_ids(key: Value, heap: &Heap) -> Vec<u64> {
    let key_id = |value: Value| {
        // SAFETY: a value of this layout is an instance.
        (unsafe { value_layout(value) } == Some(ObjectLayout::Instance))
            .then(|| unsafe { atomic_key_id(value.as_object().cast::<InstanceObject>(), heap) })
    };
    // SAFETY: nothing here allocates on the heap.
    let elements = unsafe { array_elements(key) };
    let mut ids: Vec<u64> = std::iter::once(key)
        .chain(elements)
        .filter_map(key_id)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// How an attempt to send or receive ended.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum ChannelStatus {
    Ok = CHANNEL_WAIT_OK,
    /// It could not be done in the time allowed, which is none for
    /// [`ChannelInner::try_send`] and [`ChannelInner::try_recv`].
    TimedOut = CHANNEL_WAIT_TIMED_OUT,
    /// The channel is closed and, for a receiver, empty.
    Closed = CHANNEL_WAIT_CLOSED,
    /// The task was cancelled.
    Cancelled,
}

/// Who waits on a channel, and how.
#[derive(Clone, Copy)]
pub(crate) struct ChannelRequest {
    pub(crate) is_send: bool,
    pub(crate) shielded: bool,
    /// `0` and `u64::MAX` mean never.
    pub(crate) deadline_ns: u64,
    pub(crate) task: BexTaskRef,
}

impl ChannelRequest {
    pub(crate) fn deadline(&self) -> Option<u64> {
        (self.deadline_ns != 0 && self.deadline_ns != u64::MAX).then_some(self.deadline_ns)
    }

    pub(crate) fn is_expired(&self) -> bool {
        self.deadline()
            .is_some_and(|deadline| monotonic_now_ns() >= deadline)
    }

    fn is_cancelled(&self) -> bool {
        // SAFETY: a task stays in place, and in use while it waits.
        !self.shielded && unsafe { self.task.ptr.as_ref() }.is_some_and(BexTask::is_cancelled)
    }
}

struct WaiterState {
    status: ChannelStatus,
    /// What a sender offers, or what a receiver was given.
    value: Value,
    prev: *const ChannelWaiter,
    next: *const ChannelWaiter,
}

/// A task's place in the queue of the one channel it can wait on at a time.
/// Part of the [`BexTask`], so it never moves.
pub struct ChannelWaiter {
    /// Set last by whoever takes this off the queue, who must not touch it after.
    done: AtomicBool,
    /// Set by the task before it queues, and unchanged until it is done.
    request: UnsafeCell<Option<(Arc<ChannelInner>, ChannelRequest)>>,
    /// Guarded by the channel until `done`, then used by the task alone.
    state: UnsafeCell<WaiterState>,
}

// SAFETY: see the guards documented on each field.
unsafe impl Send for ChannelWaiter {}
// SAFETY: as above.
unsafe impl Sync for ChannelWaiter {}

impl Default for ChannelWaiter {
    fn default() -> Self {
        Self {
            done: AtomicBool::new(false),
            request: UnsafeCell::new(None),
            state: UnsafeCell::new(WaiterState {
                status: ChannelStatus::Ok,
                value: Value::NULL,
                prev: ptr::null(),
                next: ptr::null(),
            }),
        }
    }
}

impl Drop for ChannelWaiter {
    /// A channel can outlive the scheduler whose tasks wait on it.
    fn drop(&mut self) {
        unsafe { self.poll(Some(ChannelStatus::Cancelled)) };
    }
}

impl ChannelWaiter {
    #[inline]
    pub(crate) fn is_done(&self) -> bool {
        self.done.load(Ordering::SeqCst)
    }

    /// The wait in progress.
    ///
    /// # Safety
    /// Only for the waiting task, or with the channel locked and this queued.
    pub(crate) unsafe fn request(&self) -> Option<&ChannelRequest> {
        unsafe { (*self.request.get()).as_ref() }.map(|(_, request)| request)
    }

    /// Returns how the wait ended, with the value received. If it has not, ends
    /// it with `stop`, or returns `None` if that is `None`. A wait that
    /// completed first keeps its outcome, so no value is lost.
    ///
    /// # Safety
    /// Only for the waiting task.
    pub(crate) unsafe fn poll(
        &self,
        stop: Option<ChannelStatus>,
    ) -> Option<(ChannelStatus, Value)> {
        let (channel, _) = unsafe { (*self.request.get()).as_ref() }?;
        if !self.is_done() {
            let status = stop?;
            let mut state = channel.state.lock();
            if !self.is_done() {
                unsafe {
                    state.waiters.remove(self);
                    self.finish(status, Value::NULL);
                }
            }
        }
        unsafe {
            *self.request.get() = None;
            let state = &mut *self.state.get();
            Some((
                state.status,
                std::mem::replace(&mut state.value, Value::NULL),
            ))
        }
    }

    /// Ends the wait of a waiter just taken off its queue.
    unsafe fn finish(&self, status: ChannelStatus, value: Value) {
        unsafe {
            (*self.state.get()).status = status;
            (*self.state.get()).value = value;
        }
        self.done.store(true, Ordering::SeqCst);
    }

    /// # Safety
    /// Only while the world is stopped.
    pub(crate) unsafe fn visit_value(&self, visitor: &mut dyn RootVisitor) {
        unsafe { visitor.visit_value(&raw mut (*self.state.get()).value, false) };
    }
}

/// Waiters in order of arrival. A list, so that one can leave from the middle.
struct WaiterQueue {
    head: *const ChannelWaiter,
    tail: *const ChannelWaiter,
}

impl WaiterQueue {
    unsafe fn push(&mut self, waiter: &ChannelWaiter) {
        unsafe {
            (*waiter.state.get()).prev = self.tail;
            (*waiter.state.get()).next = ptr::null();
            if self.tail.is_null() {
                self.head = waiter;
            } else {
                (*(*self.tail).state.get()).next = waiter;
            }
        }
        self.tail = waiter;
    }

    unsafe fn remove(&mut self, waiter: &ChannelWaiter) {
        unsafe {
            let WaiterState { prev, next, .. } = *waiter.state.get();
            if prev.is_null() {
                self.head = next;
            } else {
                (*(*prev).state.get()).next = next;
            }
            if next.is_null() {
                self.tail = prev;
            } else {
                (*(*next).state.get()).prev = prev;
            }
        }
    }

    /// The caller must hold the lock of the channel, or have stopped the world.
    unsafe fn iter(&self) -> impl Iterator<Item = &ChannelWaiter> {
        std::iter::successors(unsafe { self.head.as_ref() }, |waiter| unsafe {
            (*waiter.state.get()).next.as_ref()
        })
    }
}

/// Waiting receivers mean an empty buffer, and waiting senders a full one.
struct ChannelState {
    closed: bool,
    buffer: VecDeque<Value>,
    /// Only senders or only receivers: an arrival pairs up with one of the other
    /// kind instead of queueing.
    waiters: WaiterQueue,
}

// SAFETY: a queued waiter stays in place until it leaves the queue.
unsafe impl Send for ChannelState {}

impl ChannelState {
    /// Takes the first sender or receiver off the queue. Ends the waits of those
    /// before it that are cancelled or out of time.
    fn pop_waiter<'a>(&mut self, sender: bool, wakes: &mut WakeList) -> Option<&'a ChannelWaiter> {
        loop {
            // SAFETY: queued, and we hold the lock.
            let waiter = unsafe { self.waiters.head.as_ref() }?;
            let request = unsafe { waiter.request() }?;
            if request.is_send != sender {
                return None;
            }
            unsafe { self.waiters.remove(waiter) };
            wakes.push(request.task);
            let status = if request.is_cancelled() {
                ChannelStatus::Cancelled
            } else if request.is_expired() {
                ChannelStatus::TimedOut
            } else {
                return Some(waiter);
            };
            unsafe { waiter.finish(status, Value::NULL) };
        }
    }
}

/// A `baml.sync.Channel`: a queue of at most `capacity` items, or of any number
/// if that is `None`. With `0`, each send waits for a receiver.
pub struct ChannelInner {
    /// `u64`, not `usize`, for the reason given on [`SemaphoreInner::capacity`].
    capacity: Option<u64>,
    state: FastMutex<ChannelState>,
    /// See [`TraceRustPayload::gc_nursery_dirty`].
    gc_nursery_dirty: AtomicU8,
}

impl ChannelInner {
    pub fn new(capacity: Option<u64>) -> Arc<Self> {
        Arc::new(Self {
            capacity,
            state: FastMutex::new(ChannelState {
                closed: false,
                buffer: VecDeque::with_capacity(capacity.unwrap_or(0).min(64) as usize),
                waiters: WaiterQueue {
                    head: ptr::null(),
                    tail: ptr::null(),
                },
            }),
            gc_nursery_dirty: AtomicU8::new(0),
        })
    }

    #[inline]
    pub fn capacity(&self) -> Option<u64> {
        self.capacity
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.state.lock().buffer.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline]
    pub fn is_closed(&self) -> bool {
        self.state.lock().closed
    }

    /// How many tasks are parked in a send, or in a receive.
    pub fn parked_waiter_count(&self, is_send: bool) -> usize {
        let state = self.state.lock();
        // SAFETY: we hold the lock, and `request` is set while queued.
        unsafe { state.waiters.iter().filter_map(|waiter| waiter.request()) }
            .filter(|request| {
                let task = unsafe { request.task.ptr.as_ref() };
                request.is_send == is_send
                    && task.is_some_and(|task| task.state(Ordering::Acquire) == TASK_PARKED)
            })
            .count()
    }

    fn buffer(&self, state: &mut ChannelState, heap: &Heap, value: Value) {
        state.buffer.push_back(value);
        self.remember(heap, value);
    }

    /// Tells the heap that this channel, which may be old, now refers to `value`.
    fn remember(&self, heap: &Heap, value: Value) {
        // SAFETY: a `ChannelInner` is only ever made in an `Arc`.
        unsafe { heap.mark_traced_payload_ref_dirty_if_nursery(self, value) };
    }

    fn send_locked(
        &self,
        state: &mut ChannelState,
        heap: &Heap,
        value: Value,
        wakes: &mut WakeList,
    ) -> ChannelStatus {
        if state.closed {
            return ChannelStatus::Closed;
        }
        if let Some(receiver) = state.pop_waiter(false, wakes) {
            // SAFETY: just taken off the queue.
            unsafe { receiver.finish(ChannelStatus::Ok, value) };
        } else if self
            .capacity
            .is_none_or(|cap| (state.buffer.len() as u64) < cap)
        {
            self.buffer(state, heap, value);
        } else {
            return ChannelStatus::TimedOut;
        }
        ChannelStatus::Ok
    }

    fn recv_locked(
        &self,
        state: &mut ChannelState,
        heap: &Heap,
        wakes: &mut WakeList,
    ) -> (ChannelStatus, Value) {
        let mut received = state.buffer.pop_front();
        if let Some(sender) = state.pop_waiter(true, wakes) {
            // SAFETY: just taken off the queue.
            let sent = unsafe { (*sender.state.get()).value };
            unsafe { sender.finish(ChannelStatus::Ok, Value::NULL) };
            if received.is_some() {
                self.buffer(state, heap, sent);
            } else {
                received = Some(sent);
            }
        }
        match received {
            Some(value) => (ChannelStatus::Ok, value),
            None if state.closed => (ChannelStatus::Closed, Value::NULL),
            None => (ChannelStatus::TimedOut, Value::NULL),
        }
    }

    /// Sends without waiting.
    #[inline]
    pub fn try_send(&self, heap: &Heap, value: Value, wakes: &mut WakeList) -> ChannelStatus {
        self.send_locked(&mut self.state.lock(), heap, value, wakes)
    }

    /// Receives without waiting.
    #[inline]
    pub fn try_recv(&self, heap: &Heap, wakes: &mut WakeList) -> (ChannelStatus, Value) {
        self.recv_locked(&mut self.state.lock(), heap, wakes)
    }

    /// Sends `value`, or receives, as `request` says. If that has to wait, queues
    /// `waiter`, the task's own, and returns `None`; [`ChannelWaiter::poll`] then
    /// has the outcome.
    #[allow(
        clippy::inline_always,
        reason = "measured: every task step pays for the call"
    )]
    #[inline(always)]
    pub(crate) fn start(
        self: &Arc<Self>,
        heap: &Heap,
        waiter: &ChannelWaiter,
        request: ChannelRequest,
        value: Value,
        wakes: &mut WakeList,
    ) -> Option<(ChannelStatus, Value)> {
        let mut state = self.state.lock();
        if state.closed && (request.is_send || state.buffer.is_empty()) {
            return Some((ChannelStatus::Closed, Value::NULL));
        }
        if request.is_expired() {
            return Some((ChannelStatus::TimedOut, Value::NULL));
        }
        let (status, received) = if request.is_send {
            (
                self.send_locked(&mut state, heap, value, wakes),
                Value::NULL,
            )
        } else {
            self.recv_locked(&mut state, heap, wakes)
        };
        if status != ChannelStatus::TimedOut {
            return Some((status, received));
        }
        // SAFETY: `waiter` is not queued, so only this task uses it.
        unsafe {
            *waiter.request.get() = Some((Arc::clone(self), request));
            (*waiter.state.get()).value = value;
            waiter.done.store(false, Ordering::SeqCst);
            state.waiters.push(waiter);
        }
        self.remember(heap, value);
        None
    }

    /// Closes the channel. Buffered items can still be received.
    pub fn close(&self) -> WakeList {
        let mut wakes = WakeList::default();
        let mut state = self.state.lock();
        state.closed = true;
        // Waiting receivers mean that nothing is left for them.
        // SAFETY: queued, and we hold the lock.
        while let Some(waiter) = unsafe { state.waiters.head.as_ref() } {
            unsafe {
                state.waiters.remove(waiter);
                if let Some(request) = waiter.request() {
                    wakes.push(request.task);
                }
                waiter.finish(ChannelStatus::Closed, Value::NULL);
            }
        }
        wakes
    }
}

impl TraceRustPayload for ChannelInner {
    unsafe fn visit_roots(&self, visitor: &mut dyn RootVisitor) {
        let mut state = self
            .state
            .try_lock()
            .expect("STW GC: ChannelInner::state held across safepoint");
        for value in &mut state.buffer {
            unsafe { visitor.visit_value(value, false) };
        }
        unsafe {
            for waiter in state.waiters.iter() {
                waiter.visit_value(visitor);
            }
        }
    }

    #[inline]
    fn gc_nursery_dirty(&self) -> &AtomicU8 {
        &self.gc_nursery_dirty
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TaskIdInner(pub u64);

#[cfg(test)]
mod admission_tests {
    use std::cell::Cell;

    use super::*;

    thread_local! {
        /// Queue entries looked at by `Admissions::admit` on this thread.
        pub(super) static VISITS: Cell<usize> = const { Cell::new(0) };
    }

    fn task(i: usize) -> *mut BexTask {
        ptr::without_provenance_mut(i * 256)
    }

    #[test]
    fn releasing_a_slot_does_not_scan_the_whole_queue() {
        const WAITERS: usize = 1_000;
        let table = AdmissionTable::default();
        let sem = SemaphoreInner::new(1);
        let request = |i| table.request(Need::slots(vec![Arc::clone(&sem)]), task(i), 1);
        let tickets: Vec<_> = (1..WAITERS + 2).map(request).collect();
        assert!(tickets[0].is_granted(), "the semaphore is free");
        assert!(!tickets[1].is_granted(), "the semaphore is full");
        VISITS.set(0);
        for (i, ticket) in tickets[..WAITERS].iter().enumerate() {
            let woken: Vec<_> = table.release(ticket).into_iter().collect();
            assert_eq!(woken, [(task(i + 2), 1)], "waiters are admitted in order");
        }
        let visits = VISITS.get();
        assert!(
            visits <= 2 * WAITERS,
            "{visits} queue entries visited to admit {WAITERS} waiters"
        );
    }

    #[test]
    fn a_ticket_gives_back_a_grant_that_raced_with_its_cancellation() {
        let table = AdmissionTable::default();
        let sem = SemaphoreInner::new(1);
        let request = |i| table.request(Need::slots(vec![Arc::clone(&sem); 2]), task(i), 1);
        let (first, second, third) = (request(1), request(2), request(3));
        assert_eq!((sem.active_count(), sem.queued_count()), (1, 2));
        assert_eq!(table.release(&first).into_iter().count(), 1);
        assert!(second.is_granted());
        let woken: Vec<_> = table.release(&second).into_iter().collect();
        assert_eq!(woken, [(task(3), 1)]);
        assert_eq!(table.release(&second).into_iter().count(), 0);
        assert_eq!((sem.active_count(), sem.queued_count()), (1, 0));
        table.release(&third);
        assert_eq!(sem.active_count(), 0);
    }

    #[test]
    fn a_withdrawn_ticket_leaves_every_queue() {
        let table = AdmissionTable::default();
        let (a, b) = (SemaphoreInner::new(1), SemaphoreInner::new(1));
        let held = table.request(vec![Need::Slot(Arc::clone(&a))], task(1), 1);
        let both = Need::slots(vec![Arc::clone(&a), Arc::clone(&b)]);
        let waiting = table.request(both, task(2), 1);
        assert_eq!((a.queued_count(), b.queued_count()), (1, 1));
        table.release(&waiting);
        assert_eq!((a.queued_count(), b.queued_count()), (0, 0));
        assert_eq!(table.release(&held).into_iter().count(), 0);
        assert!(table.0.lock().waiting.is_empty());
    }
}

#[cfg(test)]
mod channel_unit_tests {
    use super::*;

    const OK: ChannelStatus = ChannelStatus::Ok;

    /// Boxed, because the channel's queue points at it.
    #[allow(clippy::unnecessary_box_returns)]
    fn wait(
        channel: &Arc<ChannelInner>,
        heap: &Heap,
        send: Option<Value>,
        deadline_ns: u64,
    ) -> Box<ChannelWaiter> {
        let waiter = Box::new(ChannelWaiter::default());
        let request = ChannelRequest {
            is_send: send.is_some(),
            shielded: false,
            deadline_ns,
            task: BexTaskRef::NONE,
        };
        let value = send.unwrap_or(Value::NULL);
        let done = channel.start(heap, &waiter, request, value, &mut WakeList::default());
        assert!(done.is_none(), "expected to wait, got {done:?}");
        waiter
    }

    fn poll(waiter: &ChannelWaiter, stop: ChannelStatus) -> (ChannelStatus, Option<i64>) {
        let (status, value) = unsafe { waiter.poll(Some(stop)) }.expect("still waiting");
        (status, value.as_int())
    }

    fn try_send(channel: &ChannelInner, heap: &Heap, value: i64) -> ChannelStatus {
        channel.try_send(heap, Value::int(value), &mut WakeList::default())
    }

    fn try_recv(channel: &ChannelInner, heap: &Heap) -> (ChannelStatus, Option<i64>) {
        let (status, value) = channel.try_recv(heap, &mut WakeList::default());
        (status, value.as_int())
    }

    fn waiter_count(channel: &ChannelInner) -> usize {
        unsafe { channel.state.lock().waiters.iter().count() }
    }

    fn in_a_minute() -> u64 {
        monotonic_now_ns().saturating_add(60_000_000_000)
    }

    #[test]
    fn expired_rendezvous_sender_is_not_accepted_by_later_recv() {
        let heap = Heap::new();
        let ch = ChannelInner::new(Some(0));
        let sender = wait(&ch, &heap, Some(Value::int(42)), in_a_minute());
        // Push its deadline into the past before matching.
        unsafe { (*sender.request.get()).as_mut().unwrap().1.deadline_ns = 1 };
        assert_eq!(try_recv(&ch, &heap), (ChannelStatus::TimedOut, None));
        assert_eq!(waiter_count(&ch), 0);
        let outcome = poll(&sender, ChannelStatus::Cancelled);
        assert_eq!(outcome, (ChannelStatus::TimedOut, None));
    }

    #[test]
    fn on_time_committed_handoff_survives_late_timeout_resume() {
        let heap = Heap::new();
        let ch = ChannelInner::new(None);
        let receiver = wait(&ch, &heap, None, in_a_minute());
        assert_eq!(try_send(&ch, &heap, 77), OK);
        assert_eq!(poll(&receiver, ChannelStatus::TimedOut), (OK, Some(77)));
        assert!(ch.is_empty());
    }

    #[test]
    fn closed_and_drained_channel_never_resurrects_items_after_receiver_cancel() {
        let heap = Heap::new();
        let ch = ChannelInner::new(Some(1));
        let receiver = wait(&ch, &heap, None, u64::MAX);
        assert_eq!(try_send(&ch, &heap, 99), OK);
        ch.close();
        assert_eq!(try_recv(&ch, &heap), (ChannelStatus::Closed, None));
        assert_eq!(poll(&receiver, ChannelStatus::Cancelled), (OK, Some(99)));
        assert_eq!(try_recv(&ch, &heap), (ChannelStatus::Closed, None));
    }

    #[test]
    fn multiple_committed_handoffs_preserve_fifo_and_o1_middle_unlink_scales() {
        let heap = Heap::new();
        let ch = ChannelInner::new(None);
        let first = wait(&ch, &heap, None, u64::MAX);
        let second = wait(&ch, &heap, None, u64::MAX);
        assert_eq!(try_send(&ch, &heap, 1), OK);
        assert_eq!(try_send(&ch, &heap, 2), OK);
        assert_eq!(poll(&second, ChannelStatus::Cancelled), (OK, Some(2)));
        assert_eq!(poll(&first, ChannelStatus::Cancelled), (OK, Some(1)));
        assert!(ch.is_empty());

        let rch = ChannelInner::new(Some(0));
        let senders: Vec<_> = (0..1000i64)
            .map(|i| wait(&rch, &heap, Some(Value::int(i)), u64::MAX))
            .collect();
        assert_eq!(waiter_count(&rch), 1000);
        for sender in senders.iter().step_by(2) {
            let outcome = poll(sender, ChannelStatus::TimedOut);
            assert_eq!(outcome, (ChannelStatus::TimedOut, None));
        }
        assert_eq!(waiter_count(&rch), 500);
        for expected in (1..1000i64).step_by(2) {
            assert_eq!(try_recv(&rch, &heap), (OK, Some(expected)));
        }
        assert_eq!(waiter_count(&rch), 0);
    }

    #[test]
    fn dropping_a_waiting_task_takes_it_off_the_channel() {
        let heap = Heap::new();
        let ch = ChannelInner::new(Some(0));
        let waiters = [1, 2, 3].map(|i| wait(&ch, &heap, Some(Value::int(i)), u64::MAX));
        let [first, second, third] = waiters;
        drop(second);
        assert_eq!(try_recv(&ch, &heap), (OK, Some(1)));
        assert_eq!(try_recv(&ch, &heap), (OK, Some(3)));
        assert_eq!(waiter_count(&ch), 0);
        drop((first, third));
    }
}
