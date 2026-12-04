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
//! Handle ids: `generation << 32 | (index + 1)`. A released slot's generation
//! changes, so a stale id is refused, never resolved to another object.

use std::{ffi::c_void, sync::Mutex};

use bex2_heap::RootVisitor;
use bex2_heap_types::{exports::FnSig, value::Value};

struct Slot {
    value: Value,
    generation: u32,
    used: bool,
    origin: Origin,
}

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
#[derive(Default)]
pub struct HandleTable {
    inner: Mutex<Inner>,
}

fn split(handle: u64) -> Option<(usize, u32)> {
    let index = (handle & 0xffff_ffff).checked_sub(1)?;
    Some((usize::try_from(index).ok()?, (handle >> 32) as u32))
}

impl HandleTable {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Keeps `value` alive and returns its handle.
    ///
    /// Call only on a registered worker that is `RUNNING_BAML` (the value must
    /// not move while it is stored), with `value` live.
    pub fn insert(&self, value: Value, origin: Origin) -> u64 {
        let mut t = self.lock();
        t.live += 1;
        if let Some(index) = t.free.pop() {
            let slot = &mut t.slots[index as usize];
            slot.value = value;
            slot.used = true;
            slot.origin = origin;
            return (u64::from(slot.generation) << 32) | (u64::from(index) + 1);
        }
        let index = u32::try_from(t.slots.len()).expect("too many handles");
        t.slots.push(Slot {
            value,
            generation: 1,
            used: true,
            origin,
        });
        (1u64 << 32) | (u64::from(index) + 1)
    }

    /// The value and issuing type of a live handle (worker only, as `get`).
    pub fn get_with_origin(&self, handle: u64) -> Option<(Value, Origin)> {
        let (index, generation) = split(handle)?;
        let t = self.lock();
        let slot = t.slots.get(index)?;
        (slot.used && slot.generation == generation).then_some((slot.value, slot.origin))
    }

    /// The value a live handle names. Call only on a `RUNNING_BAML` worker,
    /// and store the result into a GC root before the next allocation.
    pub fn get(&self, handle: u64) -> Option<Value> {
        let (index, generation) = split(handle)?;
        let t = self.lock();
        let slot = t.slots.get(index)?;
        (slot.used && slot.generation == generation).then_some(slot.value)
    }

    /// Whether a handle is live (any thread; reads no heap memory).
    pub fn contains(&self, handle: u64) -> bool {
        let Some((index, generation)) = split(handle) else {
            return false;
        };
        let t = self.lock();
        t.slots
            .get(index)
            .is_some_and(|s| s.used && s.generation == generation)
    }

    /// Forgets a handle (any thread). Returns `false` for an unknown or
    /// already released handle.
    pub fn release(&self, handle: u64) -> bool {
        let Some((index, generation)) = split(handle) else {
            return false;
        };
        let mut t = self.lock();
        let Some(slot) = t.slots.get_mut(index) else {
            return false;
        };
        if !slot.used || slot.generation != generation {
            return false;
        }
        slot.used = false;
        slot.value = Value::NULL;
        slot.generation = slot.generation.wrapping_add(1).max(1);
        t.free.push(u32::try_from(index).expect("index fits u32"));
        t.live -= 1;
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
        let t = HandleTable::default();
        let a = t.insert(Value::int(1), Origin::UNKNOWN);
        assert_eq!(t.get(a), Some(Value::int(1)));
        assert!(t.release(a));
        assert!(!t.release(a));
        assert_eq!(t.get(a), None);
        // The slot is reused under a new generation; the old id stays dead.
        let b = t.insert(Value::int(2), Origin::UNKNOWN);
        assert_ne!(a, b);
        assert_eq!(t.get(a), None);
        assert_eq!(t.get(b), Some(Value::int(2)));
        assert_eq!(t.get(0), None);
        assert_eq!(t.get(u64::MAX), None);
        assert!(!t.release(12345));
        assert_eq!(t.live(), 1);
    }
}
