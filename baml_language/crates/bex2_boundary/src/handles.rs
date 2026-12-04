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
//! - `counter` changes each time a slot is released, so a stale id is
//!   refused, never resolved to another object. A slot whose counter would
//!   wrap is retired instead of reused.
//! - at most 2^24 - 1 handles are live at once; past that, values that cross
//!   as handles are refused.

use std::{ffi::c_void, sync::Mutex};

use bex2_heap::RootVisitor;
use bex2_heap_types::{exports::FnSig, value::Value};

struct Slot {
    value: Value,
    counter: u16,
    used: bool,
    origin: Origin,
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
        });
        Some(self.id(1, index))
    }

    /// The value and issuing type of a live handle (worker only, as `get`).
    pub fn get_with_origin(&self, handle: u64) -> Option<(Value, Origin)> {
        let (index, counter) = self.split(handle)?;
        let t = self.lock();
        let slot = t.slots.get(index)?;
        (slot.used && slot.counter == counter).then_some((slot.value, slot.origin))
    }

    /// The declared type a live handle was issued under (Rust data only: any
    /// thread may ask).
    pub fn origin(&self, handle: u64) -> Option<Origin> {
        let (index, counter) = self.split(handle)?;
        let t = self.lock();
        let slot = t.slots.get(index)?;
        (slot.used && slot.counter == counter).then_some(slot.origin)
    }

    /// The value a live handle names. Call only on a `RUNNING_BAML` worker,
    /// and store the result into a GC root before the next allocation.
    pub fn get(&self, handle: u64) -> Option<Value> {
        let (index, counter) = self.split(handle)?;
        let t = self.lock();
        let slot = t.slots.get(index)?;
        (slot.used && slot.counter == counter).then_some(slot.value)
    }

    /// Whether a handle is live (any thread; reads no heap memory).
    pub fn contains(&self, handle: u64) -> bool {
        let Some((index, counter)) = self.split(handle) else {
            return false;
        };
        let t = self.lock();
        t.slots
            .get(index)
            .is_some_and(|s| s.used && s.counter == counter)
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
        if !slot.used || slot.counter != counter {
            return false;
        }
        slot.used = false;
        slot.value = Value::NULL;
        // A counter that would wrap retires the slot: an old id must never
        // name a new object.
        let reuse = slot.counter.checked_add(1).map(|next| slot.counter = next);
        t.live -= 1;
        if reuse.is_some() {
            t.free.push(u32::try_from(index).expect("index fits u32"));
        }
        true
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
    fn stale_and_unknown_handles_are_refused() {
        let t = HandleTable::new(1);
        let a = t.insert(Value::int(1), Origin::UNKNOWN).unwrap();
        assert_eq!(t.get(a), Some(Value::int(1)));
        assert!(t.release(a));
        assert!(!t.release(a));
        assert_eq!(t.get(a), None);
        // The slot is reused under a new generation; the old id stays dead.
        let b = t.insert(Value::int(2), Origin::UNKNOWN).unwrap();
        assert_ne!(a, b);
        assert_eq!(t.get(a), None);
        assert_eq!(t.get(b), Some(Value::int(2)));
        assert_eq!(t.get(0), None);
        assert_eq!(t.get(u64::MAX), None);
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
        assert_eq!(second.get(a), None);
        assert!(!second.release(a));
        assert_eq!(second.get(b), Some(Value::int(2)));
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
        assert_eq!(t.get(first), None);
        assert_eq!(t.get(last), None);
    }
}
