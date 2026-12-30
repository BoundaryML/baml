//! Handles: values that cross as numbers (function values, futures,
//! instances of opaque and Rust-backed classes).
//!
//! The library calls `pin`
//! (bytes accepted before a release keep the slot; the guard unpins),
//! `release` and `len`; the codec calls `issue` and `resolve`.
//!
//! A handle is a number, never a pointer. The table is a GC root: the
//! collector visits every live slot through a visitor registered with
//! `SafepointCoordinator::add_extra_root_visitor` (public API, no change in
//! the collector), and updates it when it moves the object, so a handle
//! names the same object for as long as it lives. The table registers the
//! visitor itself the first time a decoder runs on the runtime
//! ([`HandleTable::attach`]); it removes it when dropped.
//!
//! Safety with the collector:
//! - only workers insert or read values (encode, decode); they never
//!   allocate on the heap while holding the table lock, so a collection never
//!   waits for a lock its own stopped workers hold;
//! - host threads only release (clear a slot) under the same lock, without
//!   touching the heap;
//! - the collector's visitor takes the lock, so it never races a writer.
//!
//! Handle ids: `weak_bit << 63 | tag << 40 | counter << 24 | (index + 1)`,
//! 1 + 23 + 16 + 24 bits.
//! - `weak_bit` is 0 for strong handles and 1 for weak handles.
//! - `tag` is the library's (23 bits): a mix of the address of this copy of the
//!   code (two loaded libraries differ) and the number of its successful init. An
//!   id from another library, or from before a shutdown and init, matches no
//!   slot.
//! - `counter` changes each time a slot is freed, so a stale id is refused,
//!   never resolved to another object. A slot whose counter would wrap is
//!   retired instead of reused.
//! - at most 2^24 - 1 strong handles and 2^24 - 1 weak handles are live at once.
//!
//! Handles named in accepted bytes: when the library accepts bytes it reads
//! later (an async call's arguments, a host reply), it pins the slot of every
//! handle in them ([`HandleTable::pin`]). A release of a pinned slot is
//! deferred: the host's id stops being releasable at once, but the slot (and
//! its object) stays until the last pin goes (the [`Pinned`] guard drops).
//!
//! A handle whose release is pending resolves only for bytes accepted before
//! the release: every pin and every deferred release takes the next number of
//! one clock (under the lock), the bytes keep their pin's number
//! ([`Accepted`]), and a pending slot resolves for a reader whose number is
//! lower than its release's. Anything that names the id after the release
//! (new bytes, a new reply, a new target) is refused, as for a freed slot.
//!
//! The origin of a function value or future is carried as its declared
//! [`Ty`].

use std::{
    collections::HashMap,
    ffi::c_void,
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
};

use bex2_abi::{OSWorker, Runtime, value_as_raw_ptr};
use bex2_heap::{RootVisitor, SafepointCoordinator};
use bex2_heap_types::Value;

use crate::program::Ty;

/// Where a handle's value came from, for the "issued under this type"
/// check of function values and futures.
#[derive(Clone, Debug)]
pub enum Origin {
    /// An opaque object: any parameter of its class accepts it.
    Object,
    /// A function value or future, issued under this declared type.
    Typed(Ty),
    /// A function value or future returned inside another value (or in a
    /// self-describing position): it can be released, not passed back.
    Untyped,
}

/// When the bytes being read were accepted: the number of the pin taken for
/// them, or [`Accepted::NOW`] for bytes read as they are named (nothing was
/// pinned for them). A handle whose release is pending resolves only for
/// bytes accepted before that release.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Accepted(u64);

impl Accepted {
    pub const NOW: Self = Self(0);
}

/// Handles named in accepted bytes, pinned until those bytes are read or
/// dropped. Dropping it unpins.
#[derive(Default)]
pub struct Pinned {
    pub ids: Vec<u64>,
    /// When the bytes were accepted (give it to the decoder of these bytes).
    pub at: Accepted,
    table: Option<Arc<HandleTable>>,
}

impl std::fmt::Debug for Pinned {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pinned")
            .field("ids", &self.ids)
            .field("at", &self.at)
            .finish_non_exhaustive()
    }
}

impl Drop for Pinned {
    fn drop(&mut self) {
        if let Some(t) = self.table.take() {
            t.unpin(&self.ids);
        }
    }
}

struct Slot {
    value: Value,
    counter: u16,
    used: bool,
    origin: Origin,
    /// The host's references to this handle: one per time its id was
    /// written into bytes the host receives, one fewer per release.
    count: u32,
    /// Pins from accepted bytes that name this handle and are not read yet.
    pins: u32,
    /// The host released the handle while it was pinned: the slot is freed
    /// when the last pin goes.
    release_pending: bool,
    /// The clock's number at that release.
    released_at: u64,
}

impl Slot {
    /// Whether id `counter` names this slot for bytes accepted at `at`.
    fn resolves(&self, counter: u16, at: Accepted) -> bool {
        self.used
            && self.counter == counter
            && (!self.release_pending || (at != Accepted::NOW && self.released_at > at.0))
    }
}

/// Result of attempting to upgrade a weak handle on a live worker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpgradeResult {
    /// The weak handle id is unknown, invalid, or already released.
    Unknown,
    /// The weak handle is valid, but its target object was already collected by GC.
    Collected,
    /// The target object is still alive; upgraded to strong handle id (retaining
    /// any existing strong handle via `by_addr` to preserve 1:1 identity).
    Live(u64),
}

struct WeakSlot {
    value: Value,
    origin: Origin,
    counter: u16,
    used: bool,
}

const INDEX_BITS: u32 = 24;
const COUNTER_BITS: u32 = 16;
const TAG_BITS: u32 = 23;
const WEAK_BIT: u64 = 1u64 << 63;
const TAG_MASK: u64 = (1u64 << TAG_BITS) - 1;
const MAX_SLOTS: usize = (1 << INDEX_BITS) - 1;

#[derive(Default)]
struct Inner {
    slots: Vec<Slot>,
    free: Vec<u32>,
    live: usize,
    weak_slots: Vec<WeakSlot>,
    weak_free: Vec<u32>,
    weak_live: usize,
    /// Numbers pins and deferred releases, in the order they happen.
    clock: u64,
    /// The slot of each object the host holds a handle to, by the object's
    /// address as of collection epoch `by_addr_epoch`.
    by_addr: HashMap<usize, u32>,
    by_addr_epoch: u64,
    /// Counts the collections that visited the table (a collection may move
    /// objects, which makes `by_addr` stale).
    epoch: u64,
    /// Per running call, the `baml.host.Value` object made for each token
    /// in it, so a token that arrives again within the call (another
    /// argument, a list item, a host function's reply) is the same object.
    /// Rooted until the call ends (`forget_call_host_values`).
    call_host_values: HashMap<u64, Vec<(u64, Value)>>,
}

impl Inner {
    /// The slot the host holds for the object at `addr`, `by_addr` rebuilt
    /// first if a collection ran since it was built.
    fn held(&mut self, addr: usize) -> Option<usize> {
        if self.by_addr_epoch != self.epoch {
            self.by_addr.clear();
            for (i, s) in self.slots.iter().enumerate() {
                if s.used && !s.release_pending && s.value.is_object() {
                    let index = u32::try_from(i).expect("index fits u32");
                    self.by_addr
                        .insert(value_as_raw_ptr(s.value) as usize, index);
                }
            }
            self.by_addr_epoch = self.epoch;
        }
        self.by_addr.get(&addr).map(|&i| i as usize)
    }

    /// Forgets the address entry of slot `index` (its object is no longer
    /// held by the host).
    fn forget_addr(&mut self, index: usize) {
        let value = self.slots[index].value;
        if self.by_addr_epoch == self.epoch && value.is_object() {
            let addr = value_as_raw_ptr(value) as usize;
            if self.by_addr.get(&addr) == Some(&(index as u32)) {
                self.by_addr.remove(&addr);
            }
        }
    }
}

pub struct HandleTable {
    inner: Mutex<Inner>,
    /// This library's tag (23 bits), in every strong and weak id it issues.
    tag: u64,
    /// The collector this table is a root of, once attached.
    attached: OnceLock<Arc<SafepointCoordinator>>,
}

// SAFETY: All `Value` slots inside `inner` are protected by `Mutex` and visited/forwarded
// in place during Stop-The-World GC via `HandleTable::visit_roots`.
unsafe impl Send for HandleTable {}
unsafe impl Sync for HandleTable {}

impl Default for HandleTable {
    fn default() -> Self {
        Self::new(0)
    }
}

impl HandleTable {
    /// A table for the library started as successful init number `library_tag`.
    pub fn new(library_tag: u16) -> Self {
        static HERE: u8 = 0;
        // FNV-1a over the address of a static of this copy of the code.
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in (std::ptr::addr_of!(HERE) as usize).to_le_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        let tag = ((h >> 40) ^ h).wrapping_add(u64::from(library_tag)) & TAG_MASK;
        Self {
            inner: Mutex::new(Inner::default()),
            tag,
            attached: OnceLock::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn id(&self, counter: u16, index: usize) -> u64 {
        (self.tag << (INDEX_BITS + COUNTER_BITS))
            | (u64::from(counter) << INDEX_BITS)
            | (index as u64 + 1)
    }

    fn weak_id(&self, counter: u16, index: usize) -> u64 {
        WEAK_BIT | self.id(counter, index)
    }

    /// `(index, counter)` of a strong id this table could have issued.
    fn split(&self, handle: u64) -> Option<(usize, u16)> {
        if (handle & WEAK_BIT) != 0 {
            return None;
        }
        if (handle >> (INDEX_BITS + COUNTER_BITS)) != self.tag {
            return None;
        }
        let index = (handle & ((1 << INDEX_BITS) - 1)).checked_sub(1)?;
        let counter = (handle >> INDEX_BITS) as u16;
        Some((usize::try_from(index).ok()?, counter))
    }

    /// `(index, counter)` of a weak id this table could have issued.
    fn split_weak(&self, handle: u64) -> Option<(usize, u16)> {
        if (handle & WEAK_BIT) == 0 {
            return None;
        }
        let stripped = handle & !WEAK_BIT;
        if (stripped >> (INDEX_BITS + COUNTER_BITS)) != self.tag {
            return None;
        }
        let index = (stripped & ((1 << INDEX_BITS) - 1)).checked_sub(1)?;
        let counter = (stripped >> INDEX_BITS) as u16;
        Some((usize::try_from(index).ok()?, counter))
    }

    /// Makes the table a root of `runtime`'s collector (once; later calls do
    /// nothing). Called on a worker that holds no unrooted value: it waits
    /// for a running collection, so it parks the worker in the native state
    /// meanwhile.
    pub fn attach_from_worker(&self, worker: &mut OSWorker) {
        if self.attached.get().is_some() {
            return;
        }
        let sp = Arc::clone(worker.safepoint());
        let _native = worker.native_guard();
        self.attach(&sp);
    }

    /// Makes the table a root of the collector of `safepoint` (once). From
    /// a thread that is not a running mutator (or one in the native state).
    pub fn attach(&self, safepoint: &Arc<SafepointCoordinator>) {
        self.attached.get_or_init(|| {
            // SAFETY: the table removes both visitors in `Drop`, before its
            // memory goes; the context is this table's stable address.
            // Registered inside `get_or_init` so no concurrent caller passes
            // the `attached.get().is_some()` fast path before GC sees the table.
            unsafe {
                safepoint.add_extra_root_visitor(visit_table, std::ptr::from_ref(self).cast());
                safepoint
                    .add_extra_weak_root_visitor(visit_table_weak, std::ptr::from_ref(self).cast());
            }
            Arc::clone(safepoint)
        });
    }

    /// Makes the table a root of `runtime`'s collector (once), from a thread
    /// that is not a running mutator.
    pub fn attach_runtime(&self, runtime: &Runtime) {
        self.attach(&runtime.safepoint);
    }

    /// Attaches this table to `worker`'s collector if needed, then issues a
    /// strong handle for `value`. Enforces H5 by construction so no handle
    /// can ever be issued before GC root registration.
    pub fn issue_on_worker(
        &self,
        worker: &mut OSWorker,
        value: Value,
        origin: Origin,
    ) -> Result<u64, String> {
        let mark = worker.root_mark();
        let r = worker.push_root(value);
        self.attach_from_worker(worker);
        let live_val = worker.get_root(r);
        worker.pop_roots_to(mark);
        self.issue(live_val, origin)
    }

    fn issue_locked(&self, t: &mut Inner, value: Value, origin: Origin) -> Result<u64, String> {
        let addr = value.is_object().then(|| value_as_raw_ptr(value) as usize);
        if let Some(index) = addr.and_then(|a| t.held(a)) {
            let slot = &mut t.slots[index];
            if slot.count == u32::MAX {
                return Err("a handle was sent 2^32 - 1 times without a release".to_string());
            }
            slot.count += 1;
            slot.origin = merge_origin(&slot.origin, origin);
            let counter = slot.counter;
            return Ok(self.id(counter, index));
        }
        let index = if let Some(index) = t.free.pop() {
            let slot = &mut t.slots[index as usize];
            slot.value = value;
            slot.used = true;
            slot.origin = origin;
            slot.count = 1;
            slot.pins = 0;
            slot.release_pending = false;
            slot.released_at = 0;
            index as usize
        } else {
            let index = t.slots.len();
            if index >= MAX_SLOTS {
                return Err("too many live handles (2^24 - 1): release some".to_string());
            }
            t.slots.push(Slot {
                value,
                counter: 1,
                used: true,
                origin,
                count: 1,
                pins: 0,
                release_pending: false,
                released_at: 0,
            });
            index
        };
        t.live += 1;
        if let Some(a) = addr
            && t.by_addr_epoch == t.epoch
        {
            t.by_addr
                .insert(a, u32::try_from(index).expect("index fits u32"));
        }
        let counter = t.slots[index].counter;
        Ok(self.id(counter, index))
    }

    /// The handle of `value` for bytes the host receives (rooted by the
    /// table from now on): the id the host already holds for this object,
    /// its count one higher, or a new id with a count of one. Call on a
    /// running worker with `value` live and no allocation since it was read.
    ///
    /// The object is found by its address, through a map rebuilt after any
    /// collection that visited the table: a running worker stops no
    /// collection's progress while it holds the table lock, and a
    /// collection that moves objects visits the table (updating its slots)
    /// before any later call reads the map, so an address in the map is
    /// always the object's current one.
    pub fn issue(&self, value: Value, origin: Origin) -> Result<u64, String> {
        let mut t = self.lock();
        self.issue_locked(&mut t, value, origin)
    }

    /// Increments the host reference count of live strong handle `id` by 1.
    /// Returns `Ok(false)` for an unknown, stale, or weak handle; `Err` on overflow.
    /// Lock-only (never touches heap or blocks on STW GC).
    pub fn retain(&self, id: u64) -> Result<bool, String> {
        let Some((index, counter)) = self.split(id) else {
            return Ok(false);
        };
        let mut t = self.lock();
        let Some(slot) = t.slots.get_mut(index) else {
            return Ok(false);
        };
        if !slot.used || slot.counter != counter || slot.release_pending {
            return Ok(false);
        }
        if slot.count == u32::MAX {
            return Err("handle retain count overflow (2^32 - 1)".to_string());
        }
        slot.count += 1;
        Ok(true)
    }

    /// Checks whether two live strong handles refer to the same underlying object.
    /// Returns `None` if either handle is unknown, stale, or weak.
    pub fn same(&self, a: u64, b: u64) -> Option<bool> {
        let (idx_a, ctr_a) = self.split(a)?;
        let (idx_b, ctr_b) = self.split(b)?;
        let t = self.lock();
        let sa = t.slots.get(idx_a)?;
        let sb = t.slots.get(idx_b)?;
        if !sa.resolves(ctr_a, Accepted::NOW) || !sb.resolves(ctr_b, Accepted::NOW) {
            return None;
        }
        Some(idx_a == idx_b)
    }

    /// Creates a weak handle referencing the object behind live strong handle
    /// `strong_id`. MUST run on a `RUNNING` mutator (`on_guest_blocking`) so it
    /// cannot race with STW GC between `visit_roots` and `visit_weak_roots`.
    pub fn downgrade_on_worker(
        &self,
        worker: &mut OSWorker,
        strong_id: u64,
    ) -> Result<Option<u64>, String> {
        self.attach_from_worker(worker);
        let Some((index, counter)) = self.split(strong_id) else {
            return Ok(None);
        };
        let mut t = self.lock();
        let Some(slot) = t.slots.get(index) else {
            return Ok(None);
        };
        if !slot.resolves(counter, Accepted::NOW) {
            return Ok(None);
        }
        let value = slot.value;
        let origin = slot.origin.clone();
        let widx = if let Some(free_idx) = t.weak_free.pop() {
            let ws = &mut t.weak_slots[free_idx as usize];
            ws.value = value;
            ws.origin = origin;
            ws.used = true;
            free_idx as usize
        } else {
            let idx = t.weak_slots.len();
            if idx >= MAX_SLOTS {
                return Err("too many live weak handles (2^24 - 1)".to_string());
            }
            t.weak_slots.push(WeakSlot {
                value,
                origin,
                counter: 1,
                used: true,
            });
            idx
        };
        t.weak_live += 1;
        let wctr = t.weak_slots[widx].counter;
        Ok(Some(self.weak_id(wctr, widx)))
    }

    /// Attempts to upgrade weak handle `weak_id` to a live strong handle.
    /// MUST run on a `RUNNING` mutator (`on_guest_blocking`) so it cannot
    /// resurrect an unmarked/unforwarded object during STW GC (H2).
    ///
    /// Preserves 1:1 identity by routing through `issue_locked` (`by_addr`).
    pub fn upgrade_on_worker(
        &self,
        worker: &mut OSWorker,
        weak_id: u64,
    ) -> Result<UpgradeResult, String> {
        self.attach_from_worker(worker);
        let Some((index, counter)) = self.split_weak(weak_id) else {
            return Ok(UpgradeResult::Unknown);
        };
        let mut t = self.lock();
        let Some(ws) = t.weak_slots.get(index) else {
            return Ok(UpgradeResult::Unknown);
        };
        if !ws.used || ws.counter != counter {
            return Ok(UpgradeResult::Unknown);
        }
        if ws.value.is_null() {
            return Ok(UpgradeResult::Collected);
        }
        let value = ws.value;
        let origin = ws.origin.clone();
        let strong = self.issue_locked(&mut t, value, origin)?;
        Ok(UpgradeResult::Live(strong))
    }

    /// Releases a weak handle. Lock-only (never touches heap or blocks on STW GC).
    pub fn weak_release(&self, weak_id: u64) -> bool {
        let Some((index, counter)) = self.split_weak(weak_id) else {
            return false;
        };
        let mut t = self.lock();
        let Some(ws) = t.weak_slots.get_mut(index) else {
            return false;
        };
        if !ws.used || ws.counter != counter {
            return false;
        }
        ws.used = false;
        ws.value = Value::NULL;
        ws.origin = Origin::Object;
        let reuse = ws.counter.checked_add(1).map(|next| ws.counter = next);
        t.weak_live -= 1;
        if reuse.is_some() {
            t.weak_free
                .push(u32::try_from(index).expect("index fits u32"));
        }
        true
    }

    /// Live weak slots (for `baml_lib_stats` and tests).
    pub fn weak_len(&self) -> usize {
        self.lock().weak_live
    }

    /// The value behind `id` and where it came from, for bytes accepted at
    /// `at`, if it is live and was not released (or its release is pending
    /// and the bytes were accepted before it). On a running worker: store the
    /// value into a root before the next allocation.
    pub fn resolve(&self, id: u64, at: Accepted) -> Option<(Value, Origin)> {
        let (index, counter) = self.split(id)?;
        let t = self.lock();
        let slot = t.slots.get(index)?;
        slot.resolves(counter, at)
            .then(|| (slot.value, slot.origin.clone()))
    }

    /// The declared type a live handle was issued under, its release pending
    /// or not (Rust data only: any thread may ask).
    pub fn origin(&self, id: u64) -> Option<Origin> {
        let (index, counter) = self.split(id)?;
        let t = self.lock();
        let slot = t.slots.get(index)?;
        (slot.used && slot.counter == counter).then(|| slot.origin.clone())
    }

    /// Whether a host may name a handle now: live and not released (any
    /// thread; reads no heap memory).
    pub fn contains(&self, id: u64) -> bool {
        let Some((index, counter)) = self.split(id) else {
            return false;
        };
        self.lock()
            .slots
            .get(index)
            .is_some_and(|s| s.resolves(counter, Accepted::NOW))
    }

    /// Gives back one of the host's counts of `id` (one per time the id
    /// reached the host); the handle is released when the last one goes.
    /// False for an unknown or released id.
    pub fn release(&self, id: u64) -> bool {
        let Some((index, counter)) = self.split(id) else {
            return false;
        };
        let mut t = self.lock();
        let Some(slot) = t.slots.get_mut(index) else {
            return false;
        };
        if !slot.used || slot.counter != counter || slot.release_pending {
            return false;
        }
        slot.count = slot.count.saturating_sub(1);
        if slot.count > 0 {
            return true;
        }
        // The host holds no reference any more: a later crossing of the
        // object gets a new id.
        t.forget_addr(index);
        if t.slots[index].pins > 0 {
            // Bytes the library accepted still name it: freed when they are
            // read or dropped. Bytes accepted from now on do not resolve it.
            t.slots[index].release_pending = true;
            t.clock += 1;
            let now = t.clock;
            t.slots[index].released_at = now;
            return true;
        }
        Self::free_slot(&mut t, index);
        true
    }

    /// Frees slot `index` (used, unpinned) under the lock.
    fn free_slot(t: &mut Inner, index: usize) {
        t.forget_addr(index);
        let slot = &mut t.slots[index];
        slot.used = false;
        slot.release_pending = false;
        slot.value = Value::NULL;
        slot.origin = Origin::Object;
        // A counter that would wrap retires the slot: an old id must never
        // name a new object.
        let reuse = slot.counter.checked_add(1).map(|next| slot.counter = next);
        t.live -= 1;
        if reuse.is_some() {
            t.free.push(u32::try_from(index).expect("index fits u32"));
        }
    }

    /// Pins every id in `ids` that is live and not released (an unknown,
    /// stale or released id is skipped: the decoder refuses it); the returned
    /// guard unpins, and carries when the bytes were accepted, for reading
    /// them. Any thread; reads no heap memory.
    pub fn pin(self: &Arc<Self>, ids: &[u64]) -> Pinned {
        if ids.is_empty() {
            return Pinned::default();
        }
        let mut pinned = ids.to_vec();
        let at = {
            let mut t = self.lock();
            t.clock += 1;
            let at = Accepted(t.clock);
            pinned.retain(|&h| {
                let Some((index, counter)) = self.split(h) else {
                    return false;
                };
                match t.slots.get_mut(index) {
                    Some(slot) if slot.used && slot.counter == counter && !slot.release_pending => {
                        slot.pins = slot.pins.saturating_add(1);
                        true
                    }
                    _ => false,
                }
            });
            at
        };
        Pinned {
            ids: pinned,
            at,
            table: Some(Arc::clone(self)),
        }
    }

    /// Gives back pins taken by [`Self::pin`]; a slot whose release was
    /// deferred is freed with its last pin. Any thread.
    fn unpin(&self, ids: &[u64]) {
        if ids.is_empty() {
            return;
        }
        let mut t = self.lock();
        for &h in ids {
            let Some((index, counter)) = self.split(h) else {
                continue;
            };
            let Some(slot) = t.slots.get_mut(index) else {
                continue;
            };
            if !slot.used || slot.counter != counter || slot.pins == 0 {
                continue;
            }
            slot.pins -= 1;
            if slot.pins == 0 && slot.release_pending {
                Self::free_slot(&mut t, index);
            }
        }
    }

    /// Live slots, one per distinct id (for `baml_lib_stats`).
    pub fn len(&self) -> usize {
        self.lock().live
    }

    /// The `baml.host.Value` object call `call` already made for `token`.
    /// Read it before the next allocation (a collection may move it).
    pub fn call_host_value(&self, call: u64, token: u64) -> Option<Value> {
        self.lock()
            .call_host_values
            .get(&call)?
            .iter()
            .find(|(t, _)| *t == token)
            .map(|(_, v)| *v)
    }

    /// Opens call `call`'s table. Only the call's own argument decode does
    /// this: a decode after the call ended (a host function's reply in a
    /// task the call spawned) finds no table and adds to none, so nothing
    /// is rooted for a call that is over.
    pub fn open_call_host_values(&self, call: u64) {
        self.lock().call_host_values.entry(call).or_default();
    }

    /// Records `value` for `(call, token)` atomically under the table lock,
    /// returning the canonical object for that pair (an already-recorded object
    /// if a concurrent task raced to allocate the same token, or `value`).
    pub fn remember_call_host_value(&self, call: u64, token: u64, value: Value) -> Value {
        let mut guard = self.lock();
        if let Some(t) = guard.call_host_values.get_mut(&call) {
            if let Some((_, existing)) = t.iter().find(|(tok, _)| *tok == token) {
                return *existing;
            }
            t.push((token, value));
        }
        value
    }

    /// The call is over: its host value objects are no longer rooted here
    /// (BAML keeps what it still uses).
    pub fn forget_call_host_values(&self, call: u64) {
        self.lock().call_host_values.remove(&call);
    }

    /// Host value objects rooted for running calls (for `baml_lib_stats`).
    pub fn call_host_value_count(&self) -> usize {
        self.lock().call_host_values.values().map(Vec::len).sum()
    }

    /// The host's counts over all live ids (for `baml_lib_stats`).
    pub fn counts(&self) -> u64 {
        self.lock()
            .slots
            .iter()
            .filter(|s| s.used && !s.release_pending)
            .map(|s| u64::from(s.count))
            .sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Visits every rooted strong value (called from the collector's root visitor).
    pub fn visit_roots(&self, visit: &mut dyn FnMut(*mut Value)) {
        let mut t = self.lock();
        // Objects may move: the address map is rebuilt before its next use.
        t.epoch = t.epoch.wrapping_add(1);
        for slot in t.slots.iter_mut().filter(|s| s.used) {
            visit(&raw mut slot.value);
        }
        for (_, v) in t.call_host_values.values_mut().flatten() {
            visit(v);
        }
    }

    /// Visits every live weak value slot (called from the collector's weak root
    /// visitor after strong tracing/evacuation completes).
    pub fn visit_weak_roots(&self, visit: &mut dyn FnMut(*mut Value)) {
        let mut t = self.lock();
        for ws in t
            .weak_slots
            .iter_mut()
            .filter(|s| s.used && !s.value.is_null())
        {
            visit(&raw mut ws.value);
        }
    }
}

/// The origin of a handle that crossed again: upgrades `Untyped`/`Object` to
/// `Typed`, and upgrades `Class(id)` to `Generic(id, args)`.
fn merge_origin(old: &Origin, new: Origin) -> Origin {
    match (old, new) {
        (Origin::Untyped | Origin::Object, Origin::Typed(t)) => Origin::Typed(t),
        (Origin::Typed(Ty::Class(a)), Origin::Typed(Ty::Generic(b, args))) if *a == b => {
            Origin::Typed(Ty::Generic(b, args))
        }
        (old, _) => old.clone(),
    }
}

impl Drop for HandleTable {
    fn drop(&mut self) {
        if let Some(sp) = self.attached.get() {
            sp.remove_extra_root_visitor(visit_table, std::ptr::from_ref(self).cast());
            sp.remove_extra_weak_root_visitor(visit_table_weak, std::ptr::from_ref(self).cast());
        }
    }
}

/// The strong root visitor registered with the collector.
///
/// # Safety
/// `ctx` points to a live `HandleTable`; called only during a collection.
unsafe fn visit_table(ctx: *const c_void, visitor: &mut dyn RootVisitor) {
    // SAFETY: caller contract (the table unregisters before it is freed).
    let table = unsafe { &*ctx.cast::<HandleTable>() };
    table.visit_roots(&mut |slot| {
        // SAFETY: the slot holds a live value; the collector updates it in place.
        unsafe { visitor.visit_value(slot, false) };
    });
}

/// The weak root visitor registered with the collector.
///
/// # Safety
/// `ctx` points to a live `HandleTable`; called only during a collection after
/// strong tracing/evacuation completes.
unsafe fn visit_table_weak(ctx: *const c_void, visit: &mut dyn FnMut(*mut Value)) {
    // SAFETY: caller contract (the table unregisters before it is freed).
    let table = unsafe { &*ctx.cast::<HandleTable>() };
    table.visit_weak_roots(visit);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(t: &HandleTable, id: u64, at: Accepted) -> Option<i64> {
        t.resolve(id, at).and_then(|(v, _)| v.as_int())
    }

    #[test]
    fn a_pinned_release_is_deferred() {
        let t = Arc::new(HandleTable::new(3));
        let a = t.issue(Value::int(1), Origin::Object).unwrap();
        let first = t.pin(&[a, a, 12345]);
        assert_eq!(first.ids, vec![a, a]);
        let second = t.pin(&[a]);
        assert!(t.release(a));
        // Released for the host (a second release is refused), still alive
        // for the bytes accepted before the release.
        assert!(!t.release(a));
        assert_eq!(get(&t, a, first.at), Some(1));
        assert_eq!(get(&t, a, second.at), Some(1));
        assert_eq!(t.len(), 1);
        // Anything naming it after the release is refused: new bytes cannot
        // pin it or read it, and it is no longer a target.
        let late = t.pin(&[a]);
        assert!(late.ids.is_empty());
        assert_eq!(get(&t, a, late.at), None);
        assert_eq!(get(&t, a, Accepted::NOW), None);
        assert!(!t.contains(a));
        let second_at = second.at;
        drop(first);
        assert_eq!(t.len(), 1);
        assert_eq!(get(&t, a, second_at), Some(1));
        drop(second);
        assert_eq!(t.len(), 0);
        assert_eq!(get(&t, a, second_at), None);
        let b = t.issue(Value::int(2), Origin::Object).unwrap();
        assert_ne!(a, b);
        assert_eq!(get(&t, a, Accepted::NOW), None);
        assert_eq!(get(&t, b, Accepted::NOW), Some(2));
    }

    #[test]
    fn stale_and_unknown_handles_are_refused() {
        let t = HandleTable::new(1);
        let a = t.issue(Value::int(1), Origin::Object).unwrap();
        assert_eq!(get(&t, a, Accepted::NOW), Some(1));
        assert!(t.release(a));
        assert!(!t.release(a));
        assert_eq!(get(&t, a, Accepted::NOW), None);
        // The slot is reused under a new counter; the old id stays dead.
        let b = t.issue(Value::int(2), Origin::Object).unwrap();
        assert_ne!(a, b);
        assert_eq!(a & 0xff_ffff, b & 0xff_ffff, "same slot");
        assert_eq!(get(&t, a, Accepted::NOW), None);
        assert_eq!(get(&t, b, Accepted::NOW), Some(2));
        assert_eq!(get(&t, 0, Accepted::NOW), None);
        assert_eq!(get(&t, u64::MAX, Accepted::NOW), None);
        assert!(!t.release(12345));
        assert_eq!(t.len(), 1);
    }

    #[test]
    fn ids_of_another_init_or_library_are_refused() {
        let first = HandleTable::new(1);
        let second = HandleTable::new(2);
        let a = first.issue(Value::int(1), Origin::Object).unwrap();
        let b = second.issue(Value::int(2), Origin::Object).unwrap();
        // Same slot, same counter: only the tag differs.
        assert_eq!(a & 0xff_ffff_ffff, b & 0xff_ffff_ffff);
        assert_eq!(get(&second, a, Accepted::NOW), None);
        assert!(!second.release(a));
        assert_eq!(get(&second, b, Accepted::NOW), Some(2));
    }

    #[test]
    fn a_slot_whose_counter_would_wrap_is_retired() {
        let t = HandleTable::new(7);
        let first = t.issue(Value::int(0), Origin::Object).unwrap();
        let mut last = first;
        for i in 1..u32::from(u16::MAX) {
            assert!(t.release(last));
            last = t.issue(Value::int(i64::from(i)), Origin::Object).unwrap();
            assert_ne!(last, first, "an id came back after {i} reuses");
        }
        // The slot is retired after its last counter: a new slot is used.
        assert!(t.release(last));
        let next = t.issue(Value::int(-1), Origin::Object).unwrap();
        assert_eq!(next & 0xff_ffff, 2, "index of the second slot");
        assert_eq!(get(&t, first, Accepted::NOW), None);
        assert_eq!(get(&t, last, Accepted::NOW), None);
    }

    /// A fake object value at `addr` (the table reads only its bits).
    fn obj(addr: usize) -> Value {
        // SAFETY: never dereferenced: the table compares and stores it.
        unsafe {
            Value::object(
                bex2_abi::TAG_OBJ_GENERIC,
                bex2_heap_types::ThinPtr::from_addr(std::ptr::NonNull::new_unchecked(
                    std::ptr::with_exposed_provenance_mut::<()>(addr),
                )),
            )
        }
    }

    #[test]
    fn one_object_has_one_id_and_a_count() {
        let t = HandleTable::new(4);
        let a = t.issue(obj(0x1000), Origin::Object).unwrap();
        assert_eq!(t.issue(obj(0x1000), Origin::Object).unwrap(), a);
        let b = t.issue(obj(0x2000), Origin::Object).unwrap();
        assert_ne!(a, b);
        assert_eq!((t.len(), t.counts()), (2, 3));
        assert!(t.release(a));
        assert!(t.contains(a));
        assert!(t.release(a));
        assert!(!t.contains(a));
        assert!(!t.release(a));
        // A crossing after the last release gets a new id.
        let c = t.issue(obj(0x1000), Origin::Object).unwrap();
        assert_ne!(c, a);
        assert_eq!((t.len(), t.counts()), (2, 2));
    }

    #[test]
    fn the_object_is_found_after_a_collection_moved_it() {
        let t = HandleTable::new(5);
        let a = t.issue(obj(0x1000), Origin::Object).unwrap();
        // A collection moves the object: the visitor updates the slot.
        t.visit_roots(&mut |slot| {
            // SAFETY: a slot of the table, written as the collector would.
            unsafe { *slot = obj(0x9000) };
        });
        assert_eq!(t.issue(obj(0x9000), Origin::Object).unwrap(), a);
        // The old address names nothing any more.
        assert_ne!(t.issue(obj(0x1000), Origin::Object).unwrap(), a);
    }

    #[test]
    fn a_last_release_while_pinned_gives_a_new_id_to_the_next_crossing() {
        let t = Arc::new(HandleTable::new(6));
        let a = t.issue(obj(0x3000), Origin::Object).unwrap();
        let pinned = t.pin(&[a]);
        assert!(t.release(a));
        // Pending: still alive for the pinned bytes, not for a new crossing.
        let b = t.issue(obj(0x3000), Origin::Object).unwrap();
        assert_ne!(a, b);
        assert!(t.resolve(a, pinned.at).is_some());
        drop(pinned);
        assert!(t.resolve(a, Accepted::NOW).is_none());
        assert_eq!(t.issue(obj(0x3000), Origin::Object).unwrap(), b);
    }

    #[test]
    fn a_typed_crossing_gives_an_untyped_handle_its_type() {
        let t = HandleTable::new(8);
        let f = Ty::Future(Box::new(Ty::Int), Box::new(Ty::Never));
        let a = t.issue(obj(0x4000), Origin::Untyped).unwrap();
        assert!(matches!(t.origin(a), Some(Origin::Untyped)));
        assert_eq!(t.issue(obj(0x4000), Origin::Typed(f)).unwrap(), a);
        assert!(matches!(t.origin(a), Some(Origin::Typed(_))));
        // An untyped crossing does not take it away.
        assert_eq!(t.issue(obj(0x4000), Origin::Untyped).unwrap(), a);
        assert!(matches!(t.origin(a), Some(Origin::Typed(_))));
    }

    #[test]
    fn origins_are_kept() {
        let t = HandleTable::new(9);
        let f = t
            .issue(
                Value::int(5),
                Origin::Typed(Ty::Future(Box::new(Ty::Int), Box::new(Ty::Never))),
            )
            .unwrap();
        assert!(matches!(t.origin(f), Some(Origin::Typed(Ty::Future(..)))));
        assert!(t.release(f));
        assert!(t.origin(f).is_none());
    }
}
