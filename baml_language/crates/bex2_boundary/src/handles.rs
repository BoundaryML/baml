//! The handle table: numbered slots holding BAML values a host refers to.
//!
//! A handle is a number, never a pointer. The table is a GC root: the
//! collector visits every live slot (through the scheduler's extra-roots list)
//! and updates it when it moves the object, so a handle names the same object
//! for as long as it lives. Values a host never releases live until shutdown.
//!
//! Safety with the collector:
//! - only registered, `RUNNING_BAML` workers insert or read values (encode,
//!   decode, call setup); they never allocate on the heap while holding the
//!   table lock, so a collection never waits for a lock its own stopped
//!   workers hold;
//! - host threads only release (clear a slot) under the same lock, without
//!   touching the heap;
//! - the collector's visitor takes the lock, so it never races a writer.
//!
//! Handle ids: `tag << 40 | counter << 24 | (index + 1)`, 24 + 16 + 24 bits.
//! - `tag` is the library's: a mix of the address of this copy of the code
//!   (two loaded libraries differ) and the number of its successful init
//!   (each init of one library differs, for 2^24 inits). An id from another
//!   library, or from before a shutdown and init, matches no slot.
//! - `counter` changes each time a slot is freed, so a stale id is refused,
//!   never resolved to another object. A slot whose counter would wrap is
//!   retired instead of reused.
//! - at most 2^24 - 1 handles are live at once; past that, values that cross
//!   as handles are refused.
//!
//! Handles named in accepted bytes: when the library accepts bytes it reads
//! later (an async call's arguments, a host reply), it pins the slot of every
//! handle in them ([`HandleTable::pin`]). A release of a pinned slot is
//! deferred: the host's id stops being releasable at once, but the slot (and
//! its object) stays until the last pin goes ([`HandleTable::unpin`]), when
//! the bytes were decoded or dropped. Pins never allocate under the lock (the
//! caller builds the id list first), and a pinned slot stays `used`, so the
//! collector's visitor still sees and updates it.
//!
//! A handle whose release is pending resolves only for bytes accepted before
//! the release: every pin and every deferred release takes the next number of
//! one clock (under the lock), the bytes keep their pin's number
//! ([`Accepted`]), and a pending slot resolves for a reader whose number is
//! lower than its release's. Anything that names the id after the release
//! (new bytes, a new reply, a new target) is refused, as for a freed slot.

use std::{ffi::c_void, sync::Mutex};

use bex2_heap::RootVisitor;
use bex2_heap_types::{exports::FnSig, value::Value};

struct Slot {
    value: Value,
    counter: u16,
    used: bool,
    origin: Origin,
    /// Pins from accepted bytes that name this handle and are not read yet.
    pins: u32,
    /// The host released the handle while it was pinned: the slot is freed
    /// when the last pin goes.
    release_pending: bool,
    /// The clock's number at that release.
    released_at: u64,
}

const INDEX_BITS: u32 = 24;
const COUNTER_BITS: u32 = 16;
const MAX_SLOTS: usize = (1 << INDEX_BITS) - 1;

/// The declared type a handle was issued under, when the library knows it:
/// the exact type's hash, and its signature for a function value. Function
/// values and futures carry no type at run time, so this is the only way to
/// check one the host passes back.
#[derive(Clone, Copy)]
pub struct Origin {
    pub type_hash: u64,
    pub sig: *const FnSig,
}

impl Origin {
    pub const UNKNOWN: Self = Self {
        type_hash: 0,
        sig: std::ptr::null(),
    };
}

// SAFETY: `sig` points to static `.rodata` of the program.
unsafe impl Send for Origin {}

#[derive(Default)]
struct Inner {
    slots: Vec<Slot>,
    free: Vec<u32>,
    live: usize,
    /// Numbers pins and deferred releases, in the order they happen.
    clock: u64,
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

/// The handles pinned for one piece of accepted bytes, and when they were
/// accepted.
#[derive(Default, Debug)]
pub struct Pinned {
    ids: Vec<u64>,
    pub at: Accepted,
}

impl Slot {
    /// Whether id `counter` names this slot for bytes accepted at `at`.
    fn resolves(&self, counter: u16, at: Accepted) -> bool {
        self.used
            && self.counter == counter
            && (!self.release_pending || (at != Accepted::NOW && self.released_at > at.0))
    }
}

/// The library's handle table.
pub struct HandleTable {
    inner: Mutex<Inner>,
    /// This library's tag (24 bits), in every id it issues.
    tag: u64,
}

impl HandleTable {
    /// A table for the library started as successful init number `init`.
    pub fn new(init: u64) -> Self {
        static HERE: u8 = 0;
        // FNV-1a over the address of a static of this copy of the code.
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in (std::ptr::addr_of!(HERE) as usize).to_le_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        let tag = ((h >> 40) ^ h).wrapping_add(init) & ((1 << INDEX_BITS) - 1);
        Self {
            inner: Mutex::new(Inner::default()),
            tag,
        }
    }

    fn id(&self, counter: u16, index: usize) -> u64 {
        (self.tag << (INDEX_BITS + COUNTER_BITS))
            | (u64::from(counter) << INDEX_BITS)
            | (index as u64 + 1)
    }

    /// `(index, counter)` of an id this table could have issued.
    fn split(&self, handle: u64) -> Option<(usize, u16)> {
        if handle >> (INDEX_BITS + COUNTER_BITS) != self.tag {
            return None;
        }
        let index = (handle & ((1 << INDEX_BITS) - 1)).checked_sub(1)?;
        let counter = (handle >> INDEX_BITS) as u16;
        Some((usize::try_from(index).ok()?, counter))
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Keeps `value` alive and returns its handle.
    ///
    /// Call only on a registered worker that is `RUNNING_BAML` (the value must
    /// not move while it is stored), with `value` live.
    /// `None` when 2^24 - 1 handles are live.
    pub fn insert(&self, value: Value, origin: Origin) -> Option<u64> {
        let mut t = self.lock();
        if let Some(index) = t.free.pop() {
            t.live += 1;
            let slot = &mut t.slots[index as usize];
            slot.value = value;
            slot.used = true;
            slot.origin = origin;
            slot.pins = 0;
            slot.release_pending = false;
            slot.released_at = 0;
            let counter = slot.counter;
            return Some(self.id(counter, index as usize));
        }
        let index = t.slots.len();
        if index >= MAX_SLOTS {
            return None;
        }
        t.live += 1;
        t.slots.push(Slot {
            value,
            counter: 1,
            used: true,
            origin,
            pins: 0,
            release_pending: false,
            released_at: 0,
        });
        Some(self.id(1, index))
    }

    /// The value and issuing type of a live handle, for bytes accepted at
    /// `at` (worker only, as `get`).
    pub fn get_with_origin(&self, handle: u64, at: Accepted) -> Option<(Value, Origin)> {
        let (index, counter) = self.split(handle)?;
        let t = self.lock();
        let slot = t.slots.get(index)?;
        slot.resolves(counter, at)
            .then_some((slot.value, slot.origin))
    }

    /// The declared type a live handle was issued under, its release pending
    /// or not (Rust data only: any thread may ask).
    pub fn origin(&self, handle: u64) -> Option<Origin> {
        let (index, counter) = self.split(handle)?;
        let t = self.lock();
        let slot = t.slots.get(index)?;
        (slot.used && slot.counter == counter).then_some(slot.origin)
    }

    /// The value a live handle names, for bytes accepted at `at`. Call only
    /// on a `RUNNING_BAML` worker, and store the result into a GC root before
    /// the next allocation.
    pub fn get(&self, handle: u64, at: Accepted) -> Option<Value> {
        let (index, counter) = self.split(handle)?;
        let t = self.lock();
        let slot = t.slots.get(index)?;
        slot.resolves(counter, at).then_some(slot.value)
    }

    /// Whether a host may name a handle now: live and not released (any
    /// thread; reads no heap memory).
    pub fn contains(&self, handle: u64) -> bool {
        let Some((index, counter)) = self.split(handle) else {
            return false;
        };
        let t = self.lock();
        t.slots
            .get(index)
            .is_some_and(|s| s.resolves(counter, Accepted::NOW))
    }

    /// Forgets a handle (any thread). Returns `false` for an unknown or
    /// already released handle.
    pub fn release(&self, handle: u64) -> bool {
        let Some((index, counter)) = self.split(handle) else {
            return false;
        };
        let mut t = self.lock();
        let Some(slot) = t.slots.get_mut(index) else {
            return false;
        };
        if !slot.used || slot.counter != counter || slot.release_pending {
            return false;
        }
        if slot.pins > 0 {
            // Bytes the library accepted still name it: freed when they are
            // read or dropped (`unpin`). Bytes accepted from now on do not
            // resolve it.
            slot.release_pending = true;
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
        let slot = &mut t.slots[index];
        slot.used = false;
        slot.release_pending = false;
        slot.value = Value::NULL;
        // A counter that would wrap retires the slot: an old id must never
        // name a new object.
        let reuse = slot.counter.checked_add(1).map(|next| slot.counter = next);
        t.live -= 1;
        if reuse.is_some() {
            t.free.push(u32::try_from(index).expect("index fits u32"));
        }
    }

    /// Pins the slots of `handles` (ids found in bytes the library accepted
    /// and reads later), so a release meanwhile is deferred. Returns the ids
    /// pinned, to give to [`Self::unpin`], and when the bytes were accepted,
    /// for reading them; an unknown, stale or already released id is skipped
    /// (the decoder refuses it). Any thread; reads no heap memory and
    /// allocates nothing under the lock.
    pub fn pin(&self, handles: Vec<u64>) -> Pinned {
        if handles.is_empty() {
            return Pinned::default();
        }
        let mut pinned = handles;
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
        Pinned { ids: pinned, at }
    }

    /// Gives back pins taken by [`Self::pin`]; a slot whose release was
    /// deferred is freed with its last pin. Any thread.
    pub fn unpin(&self, pinned: &Pinned) {
        if pinned.ids.is_empty() {
            return;
        }
        let mut t = self.lock();
        for &h in &pinned.ids {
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

    pub fn live(&self) -> usize {
        self.lock().live
    }
}

/// Root visitor registered with the scheduler (`add_extra_roots`).
///
/// # Safety
/// `ctx` must point to a live `HandleTable`; called only during a collection.
pub unsafe fn visit_handles(ctx: *const c_void, visitor: &mut dyn RootVisitor) {
    // SAFETY: caller contract.
    let table = unsafe { &*ctx.cast::<HandleTable>() };
    let mut t = table.lock();
    for slot in t.slots.iter_mut().filter(|s| s.used) {
        // SAFETY: the slot holds a live value; the collector updates it in place.
        unsafe { visitor.visit_value(&raw mut slot.value, false) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pinned_release_is_deferred() {
        let t = HandleTable::new(3);
        let a = t.insert(Value::int(1), Origin::UNKNOWN).unwrap();
        let first = t.pin(vec![a, a, 12345]);
        assert_eq!(first.ids, vec![a, a]);
        let second = t.pin(vec![a]);
        assert!(t.release(a));
        // Released for the host (a second release is refused), still alive
        // for the bytes accepted before the release.
        assert!(!t.release(a));
        assert_eq!(t.get(a, first.at), Some(Value::int(1)));
        assert_eq!(t.get(a, second.at), Some(Value::int(1)));
        assert_eq!(t.live(), 1);
        // Anything naming it after the release is refused: new bytes cannot
        // pin it or read it, and it is no longer a target.
        let late = t.pin(vec![a]);
        assert!(late.ids.is_empty());
        assert_eq!(t.get(a, late.at), None);
        assert_eq!(t.get(a, Accepted::NOW), None);
        assert_eq!(t.get_with_origin(a, Accepted::NOW).map(|(v, _)| v), None);
        assert!(!t.contains(a));
        t.unpin(&first);
        assert_eq!(t.live(), 1);
        assert_eq!(t.get(a, second.at), Some(Value::int(1)));
        t.unpin(&second);
        assert_eq!(t.live(), 0);
        assert_eq!(t.get(a, second.at), None);
        // Unpinning a stale id does nothing.
        t.unpin(&first);
        let b = t.insert(Value::int(2), Origin::UNKNOWN).unwrap();
        assert_ne!(a, b);
        assert_eq!(t.get(a, Accepted::NOW), None);
    }

    #[test]
    fn stale_and_unknown_handles_are_refused() {
        let t = HandleTable::new(1);
        let a = t.insert(Value::int(1), Origin::UNKNOWN).unwrap();
        assert_eq!(t.get(a, Accepted::NOW), Some(Value::int(1)));
        assert!(t.release(a));
        assert!(!t.release(a));
        assert_eq!(t.get(a, Accepted::NOW), None);
        // The slot is reused under a new generation; the old id stays dead.
        let b = t.insert(Value::int(2), Origin::UNKNOWN).unwrap();
        assert_ne!(a, b);
        assert_eq!(t.get(a, Accepted::NOW), None);
        assert_eq!(t.get(b, Accepted::NOW), Some(Value::int(2)));
        assert_eq!(t.get(0, Accepted::NOW), None);
        assert_eq!(t.get(u64::MAX, Accepted::NOW), None);
        assert!(!t.release(12345));
        assert_eq!(t.live(), 1);
    }
}

#[cfg(test)]
mod id_tests {
    use super::*;

    #[test]
    fn ids_of_another_init_or_library_are_refused() {
        let first = HandleTable::new(1);
        let second = HandleTable::new(2);
        let a = first.insert(Value::int(1), Origin::UNKNOWN).unwrap();
        let b = second.insert(Value::int(2), Origin::UNKNOWN).unwrap();
        // Same slot, same counter: only the tag differs.
        assert_eq!(a & 0xff_ffff_ffff, b & 0xff_ffff_ffff);
        assert_eq!(second.get(a, Accepted::NOW), None);
        assert!(!second.release(a));
        assert_eq!(second.get(b, Accepted::NOW), Some(Value::int(2)));
    }

    #[test]
    fn a_slot_whose_counter_would_wrap_is_retired() {
        let t = HandleTable::new(7);
        let first = t.insert(Value::int(0), Origin::UNKNOWN).unwrap();
        let mut last = first;
        for i in 1..u32::from(u16::MAX) {
            assert!(t.release(last));
            last = t.insert(Value::int(i64::from(i)), Origin::UNKNOWN).unwrap();
            assert_ne!(last, first, "an id came back after {i} reuses");
        }
        // The slot is retired after its last counter: a new slot is used.
        assert!(t.release(last));
        let next = t.insert(Value::int(-1), Origin::UNKNOWN).unwrap();
        assert_eq!(next & 0xff_ffff, 2, "index of the second slot");
        assert_eq!(t.get(first, Accepted::NOW), None);
        assert_eq!(t.get(last, Accepted::NOW), None);
    }
}
