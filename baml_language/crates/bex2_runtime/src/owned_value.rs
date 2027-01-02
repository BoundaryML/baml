//! Linear Rust/BAML drop-boundary types (`OwnedValue` and `DropSink`).
//!
//! Rust runtime ops cannot run arbitrary BAML `baml.Drop` hooks inline because a
//! drop hook may suspend on the scheduler (requiring zero Rust frames on the task
//! stack). Instead, owned BAML values entering Rust are wrapped in [`OwnedValue`]
//! (non-`Copy`, non-`Clone`, `#[must_use]`, debug-panics on unconsumed drop) and
//! must be explicitly:
//! - returned to the BAML caller ([`OwnedValue::into_return`]),
//! - transferred into a GC container/instance slot ([`OwnedValue::store_into`]), or
//! - queued onto the worker's GC-rooted task-local [`DropSink`]
//!   ([`OwnedValue::drop_with`]) so BAML drains them deterministically in normal
//!   resumable context via `baml._drain_pending_drops`.

use std::mem::ManuallyDrop;

use bex2_abi::{OSWorker, write_out};
use bex2_heap_types::Value;

/// Task-local sink for owned BAML values queued by Rust runtime ops for
/// deterministic drop when control returns to resumable BAML code.
pub struct DropSink<'a>(&'a mut Vec<Value>);

impl<'a> DropSink<'a> {
    #[inline]
    pub fn new(pending: &'a mut Vec<Value>) -> Self {
        Self(pending)
    }

    /// Queues `value` for deterministic drop if it is an owned, potentially
    /// droppable heap value. Instant no-op for primitives, `null`, `BORROWED`
    /// values, and non-droppable heap objects.
    #[inline]
    pub fn push(&mut self, value: Value) {
        // SAFETY: `value` is a live BAML `Value` owned by the caller on this worker.
        if unsafe { crate::ops::is_potentially_droppable_value(value) } {
            self.0.push(value);
        }
    }
}

/// Linear ownership handle for a BAML [`Value`] crossing into Rust runtime code.
///
/// Intentionally does not implement `Copy` or `Clone`, and is marked `#[must_use]`.
/// In debug builds, dropping an unconsumed `OwnedValue` panics (unless the thread
/// is already unwinding) so Rust ops cannot silently leak `baml.Drop` values.
#[must_use = "OwnedValue must be returned, stored, or dropped via drop_with(sink)"]
pub struct OwnedValue(Value);

impl OwnedValue {
    #[inline]
    pub const fn new(value: Value) -> Self {
        Self(value)
    }

    #[inline]
    pub const fn peek(&self) -> Value {
        self.0
    }

    /// Transfers ownership back to the BAML caller as a return value.
    #[inline]
    pub fn into_return(self) -> Value {
        let this = ManuallyDrop::new(self);
        this.0
    }

    /// Transfers the value into a GC container or instance slot, preserving
    /// any `BORROWED` bit (view arrays `[x]` and view maps `{ "k": x }` store
    /// `BORROWED = 1` elements through `array_push` / `map_set` so
    /// `baml_rt_drop_step` skips them when the view container drops).
    #[inline]
    pub fn store_into(self) -> Value {
        let this = ManuallyDrop::new(self);
        this.0
    }

    /// Disposes of this owned value by queueing it on `sink` for deterministic
    /// BAML drop if it is owned and potentially droppable.
    #[inline]
    pub fn drop_with(self, sink: &mut DropSink<'_>) {
        let this = ManuallyDrop::new(self);
        sink.push(this.0);
    }
}

#[cfg(debug_assertions)]
impl Drop for OwnedValue {
    fn drop(&mut self) {
        assert!(
            std::thread::panicking(),
            "OwnedValue dropped without being returned, stored, or passed to drop_with(sink)"
        );
    }
}

/// Borrows the current worker's GC-rooted task-local [`DropSink`].
#[inline]
pub fn worker_drop_sink(w: &mut OSWorker) -> DropSink<'_> {
    DropSink::new(&mut w.ext.pending_drops)
}

/// Leaf runtime check: returns `1` iff the current task's `pending_drops` queue
/// is non-empty, else `0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_has_pending_drops(worker: *mut OSWorker) -> u64 {
    let w = unsafe { &*worker };
    u64::from(!w.ext.pending_drops.is_empty())
}

/// Leaf runtime op: pops the next queued [`Value`] from the current task's
/// `pending_drops` queue, writing `Value::NULL` when empty.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_pop_pending_drop(worker: *mut OSWorker, out: *mut Value) {
    let w = unsafe { &mut *worker };
    let val = w.ext.pending_drops.pop().unwrap_or(Value::NULL);
    unsafe { write_out(out, val) };
}

#[cfg(test)]
mod tests {
    use std::ptr;

    use bex2_abi::OSWorker;
    use bex2_heap::StackMaps;
    use bex2_heap_types::Value;

    use super::*;

    fn make_worker() -> Box<OSWorker> {
        OSWorker::new_standalone(0, StackMaps::default(), ptr::null())
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "OwnedValue dropped without")]
    fn unconsumed_owned_value_panics_in_debug() {
        let _leaked = OwnedValue::new(Value::NULL);
    }

    #[test]
    fn into_return_and_store_into_consume_cleanly() {
        let mut w = make_worker();
        let unk = w.sentinels().unknown_type;
        let arr = w.alloc_array_val(0, unk);

        let ov = OwnedValue::new(arr);
        assert_eq!(ov.peek().to_words(), arr.to_words());
        let ret = ov.into_return();
        assert_eq!(ret.to_words(), arr.to_words());

        let borrowed = arr.with_borrowed();
        assert!(borrowed.is_borrowed());
        let stored = OwnedValue::new(borrowed).store_into();
        assert!(stored.is_borrowed());
        assert_eq!(stored.to_words(), borrowed.to_words());
    }

    #[test]
    fn drop_with_filters_non_droppable_and_borrowed_and_queues_owned_droppable() {
        let mut w = make_worker();
        let unk = w.sentinels().unknown_type;

        let s = w.alloc_string_val("hello");
        let r_s = w.push_root(s);
        let arr1 = w.alloc_array_val(0, unk);
        let r_arr1 = w.push_root(arr1);
        let arr2 = w.alloc_array_val(0, unk);
        let r_arr2 = w.push_root(arr2);

        assert_eq!(unsafe { baml_rt_has_pending_drops(&raw mut *w) }, 0);

        {
            let mut sink = worker_drop_sink(&mut w);
            OwnedValue::new(Value::NULL).drop_with(&mut sink);
            OwnedValue::new(Value::int(42)).drop_with(&mut sink);
            OwnedValue::new(Value::boolean(true)).drop_with(&mut sink);
        }
        assert_eq!(unsafe { baml_rt_has_pending_drops(&raw mut *w) }, 0);

        let s_val = w.get_root(r_s);
        let borrowed_arr = w.get_root(r_arr1).with_borrowed();
        {
            let mut sink = worker_drop_sink(&mut w);
            OwnedValue::new(s_val).drop_with(&mut sink);
            OwnedValue::new(borrowed_arr).drop_with(&mut sink);
        }
        assert_eq!(unsafe { baml_rt_has_pending_drops(&raw mut *w) }, 0);

        let owned1 = w.get_root(r_arr1);
        let owned2 = w.get_root(r_arr2);
        {
            let mut sink = worker_drop_sink(&mut w);
            OwnedValue::new(owned1).drop_with(&mut sink);
            OwnedValue::new(owned2).drop_with(&mut sink);
        }
        assert_eq!(unsafe { baml_rt_has_pending_drops(&raw mut *w) }, 1);
        assert_eq!(w.ext.pending_drops.len(), 2);

        let mut popped = Value::NULL;
        unsafe { baml_rt_pop_pending_drop(&raw mut *w, &raw mut popped) };
        assert_eq!(popped.to_words(), owned2.to_words());
        assert_eq!(unsafe { baml_rt_has_pending_drops(&raw mut *w) }, 1);

        unsafe { baml_rt_pop_pending_drop(&raw mut *w, &raw mut popped) };
        assert_eq!(popped.to_words(), owned1.to_words());
        assert_eq!(unsafe { baml_rt_has_pending_drops(&raw mut *w) }, 0);

        unsafe { baml_rt_pop_pending_drop(&raw mut *w, &raw mut popped) };
        assert!(popped.is_null());

        w.pop_roots_to(0);
    }

    #[test]
    fn map_ops_queue_evicted_droppable_keys_and_defaults_without_tuples() {
        let mut w = make_worker();
        let unk = w.sentinels().unknown_type;
        let m = w.alloc_map_val(4, unk, unk);
        let r_m = w.push_root(m);

        // Two equal tuple keys `(1,)` (droppable `ObjectLayout::Tuple`).
        let k1 = w.alloc_tuple_val(&[(unk, Value::int(1))]);
        let r_k1 = w.push_root(k1);
        let k2 = w.alloc_tuple_val(&[(unk, Value::int(1))]);
        let r_k2 = w.push_root(k2);
        let k3 = w.alloc_tuple_val(&[(unk, Value::int(1))]);
        let r_k3 = w.push_root(k3);
        let default_arr = w.alloc_array_val(0, unk);
        let r_def = w.push_root(default_arr);

        // 1. Insert new entry: nothing queued, returns NULL.
        let (cur_m, cur_k1) = (w.get_root(r_m), w.get_root(r_k1));
        let prev = unsafe { crate::ops::map_set_fast(&mut w, cur_m, cur_k1, Value::int(10)) }
            .expect("fast path");
        assert!(prev.is_null());
        assert!(w.ext.pending_drops.is_empty());

        // 2. Replace existing entry: discarded `k2` queued, returns `10` directly.
        let (cur_m, cur_k2) = (w.get_root(r_m), w.get_root(r_k2));
        let prev = unsafe { crate::ops::map_set_fast(&mut w, cur_m, cur_k2, Value::int(20)) }
            .expect("fast path");
        assert_eq!(prev.as_int(), Some(10));
        assert_eq!(w.ext.pending_drops.len(), 1);
        assert_eq!(
            w.ext.pending_drops.pop().unwrap().to_words(),
            w.get_root(r_k2).to_words()
        );

        // 3. `get_or_insert` on existing key: both discarded `k3` and `default_arr` queued!
        let (cur_m, cur_k3, cur_def) = (w.get_root(r_m), w.get_root(r_k3), w.get_root(r_def));
        let existing =
            unsafe { crate::ops::map_get_or_insert_fast(&mut w, cur_m, cur_k3, cur_def) }
                .expect("fast path");
        assert_eq!(existing.as_int(), Some(20));
        assert_eq!(w.ext.pending_drops.len(), 2);
        let mut popped = Value::NULL;
        unsafe { baml_rt_pop_pending_drop(&raw mut *w, &raw mut popped) };
        assert_eq!(popped.to_words(), w.get_root(r_def).to_words());
        unsafe { baml_rt_pop_pending_drop(&raw mut *w, &raw mut popped) };
        assert_eq!(popped.to_words(), w.get_root(r_k3).to_words());
        assert!(w.ext.pending_drops.is_empty());

        // 4. Delete existing entry: removed stored key `k1` queued, returns `20` directly.
        let (cur_m, cur_k1) = (w.get_root(r_m), w.get_root(r_k1));
        let removed =
            unsafe { crate::ops::map_remove_fast(&mut w, cur_m, cur_k1) }.expect("fast path");
        assert_eq!(removed.as_int(), Some(20));
        assert_eq!(w.ext.pending_drops.len(), 1);
        assert_eq!(
            w.ext.pending_drops.pop().unwrap().to_words(),
            w.get_root(r_k1).to_words()
        );

        w.pop_roots_to(0);
    }

    #[test]
    fn map_set_drops_overwritten_val_and_preserve_borrowed_keeps_flag() {
        let mut w = make_worker();
        let unk = w.sentinels().unknown_type;
        let str_ty = w.sentinels().string_type;
        let m = w.alloc_map_val(4, str_ty, unk);
        let r_m = w.push_root(m);
        let k = w.alloc_string_val("g");
        let r_k = w.push_root(k);
        let a1 = w.alloc_array_val(0, unk);
        let r_a1 = w.push_root(a1);
        let a2 = w.alloc_array_val(0, unk);
        let r_a2 = w.push_root(a2);

        let (cm, ck, ca1) = (w.get_root(r_m), w.get_root(r_k), w.get_root(r_a1));
        unsafe { crate::ops::map_set(&mut w, cm, ck, ca1) };
        assert!(w.ext.pending_drops.is_empty());

        // Overwriting a1 with a2 via `map_set` must queue a1 onto pending_drops.
        let (cm, ck, ca2) = (w.get_root(r_m), w.get_root(r_k), w.get_root(r_a2));
        unsafe { crate::ops::map_set(&mut w, cm, ck, ca2) };
        assert_eq!(w.ext.pending_drops.len(), 1);
        assert_eq!(
            w.ext.pending_drops.pop().unwrap().to_words(),
            w.get_root(r_a1).to_words()
        );

        // `map_set_preserve_borrowed` must preserve BORROWED = 1 so dropping the map skips it.
        let m2 = w.alloc_map_val(4, str_ty, unk);
        let r_m2 = w.push_root(m2);
        let borrowed_a1 = w.get_root(r_a1).with_borrowed();
        let (cm2, ck) = (w.get_root(r_m2), w.get_root(r_k));
        unsafe { crate::ops::map_set_preserve_borrowed(&mut w, cm2, ck, borrowed_a1) };
        let (cm2, ck) = (w.get_root(r_m2), w.get_root(r_k));
        let got = unsafe { crate::ops::map_get(&mut w, cm2, ck) };
        assert!(got.is_borrowed());

        let stack = w.alloc_array_val(4, unk);
        let r_stack = w.push_root(stack);
        let (mh, mp) = bex2_abi::value_to_parts(w.get_root(r_m2));
        let (sh, sp) = bex2_abi::value_to_parts(w.get_root(r_stack));
        let mut thunk = Value::NULL;
        unsafe { crate::ops::baml_rt_drop_step(&raw mut *w, mh, mp, sh, sp, &raw mut thunk) };
        assert_eq!(unsafe { crate::ops::array_len(w.get_root(r_stack)) }, 0);

        w.pop_roots_to(0);
    }

    #[test]
    fn array_ops_preserve_borrowed_and_drop_evicted_or_unconsumed_values() {
        let mut w = make_worker();
        let unk = w.sentinels().unknown_type;
        let arr = w.alloc_array_val(4, unk);
        let r_arr = w.push_root(arr);
        let a1 = w.alloc_array_val(0, unk);
        let r_a1 = w.push_root(a1);
        let a2 = w.alloc_array_val(0, unk);
        let r_a2 = w.push_root(a2);

        // `array_push` preserves BORROWED so view arrays `[x]` do not drop borrowed elements.
        let view_arr = w.alloc_array_val(2, unk);
        let r_view = w.push_root(view_arr);
        let (cv, v1_b) = (w.get_root(r_view), w.get_root(r_a1).with_borrowed());
        unsafe { crate::ops::array_push(&mut w, cv, v1_b) };
        let cv = w.get_root(r_view);
        let stored_b = unsafe { crate::ops::array_get(&mut w, cv, 0) };
        assert!(stored_b.is_borrowed());
        let stack = w.alloc_array_val(4, unk);
        let r_stack = w.push_root(stack);
        let (vh, vp) = bex2_abi::value_to_parts(w.get_root(r_view));
        let (sh, sp) = bex2_abi::value_to_parts(w.get_root(r_stack));
        let mut thunk = Value::NULL;
        unsafe { crate::ops::baml_rt_drop_step(&raw mut *w, vh, vp, sh, sp, &raw mut thunk) };
        assert_eq!(unsafe { crate::ops::array_len(w.get_root(r_stack)) }, 0);

        // Owned push into `arr`.
        let (ca, v1) = (w.get_root(r_arr), w.get_root(r_a1));
        unsafe { crate::ops::array_push(&mut w, ca, v1) };
        let ca = w.get_root(r_arr);
        let stored = unsafe { crate::ops::array_get(&mut w, ca, 0) };
        assert!(!stored.is_borrowed());

        // `array_set` OOB queues unconsumed owned val.
        let (ca, v2) = (w.get_root(r_arr), w.get_root(r_a2));
        unsafe { crate::ops::array_set(&mut w, ca, 99, v2) };
        assert!(w.has_exception());
        w.clear_exception();
        assert_eq!(w.ext.pending_drops.len(), 1);
        assert_eq!(
            w.ext.pending_drops.pop().unwrap().to_words(),
            w.get_root(r_a2).to_words()
        );

        // `array_insert` OOB queues unconsumed item.
        let (ca, v2) = (w.get_root(r_arr), w.get_root(r_a2));
        unsafe { crate::ops::array_insert(&mut w, ca, v2, 99) };
        assert!(w.has_exception());
        w.clear_exception();
        assert_eq!(w.ext.pending_drops.len(), 1);
        assert_eq!(
            w.ext.pending_drops.pop().unwrap().to_words(),
            w.get_root(r_a2).to_words()
        );

        // `array_splice` invalid count queues unconsumed replace array.
        let (ca, rep) = (w.get_root(r_arr), w.get_root(r_a2));
        unsafe { crate::ops::array_splice(&mut w, ca, 0, -1, rep) };
        assert!(w.has_exception());
        w.clear_exception();
        assert_eq!(w.ext.pending_drops.len(), 1);
        assert_eq!(
            w.ext.pending_drops.pop().unwrap().to_words(),
            w.get_root(r_a2).to_words()
        );

        // `baml_native_rt_array_set` queues overwritten element; `clear` queues remaining.
        let v2 = w.get_root(r_a2);
        let ok = unsafe {
            crate::native_abi::baml_native_rt_array_set(&raw mut *w, r_arr, 0, &raw const v2)
        };
        assert_eq!(ok, 1);
        assert_eq!(w.ext.pending_drops.len(), 1);
        assert_eq!(
            w.ext.pending_drops.pop().unwrap().to_words(),
            w.get_root(r_a1).to_words()
        );

        unsafe { crate::native_abi::baml_native_rt_array_clear(&raw mut *w, r_arr) };
        assert_eq!(w.ext.pending_drops.len(), 1);
        assert_eq!(
            w.ext.pending_drops.pop().unwrap().to_words(),
            w.get_root(r_a2).to_words()
        );

        w.pop_roots_to(0);
    }

    #[test]
    fn drop_step_future_coordinates_handle_dropped_and_payload_claim() {
        let mut w = make_worker();
        let unk = w.sentinels().unknown_type;
        let stack = w.alloc_array_val(4, unk);
        let r_stack = w.push_root(stack);

        // 1. Pending future: drop_step sets HANDLE_DROPPED without pushing anything.
        let fut_pending = w.alloc_future_val(0);
        let r_fp = w.push_root(fut_pending);
        let (fh, fp) = bex2_abi::value_to_parts(w.get_root(r_fp));
        let (sh, sp) = bex2_abi::value_to_parts(w.get_root(r_stack));
        let mut thunk = Value::NULL;
        unsafe { crate::ops::baml_rt_drop_step(&raw mut *w, fh, fp, sh, sp, &raw mut thunk) };
        let fp_ptr = bex2_scheduler::value_as_future(w.get_root(r_fp)).unwrap();
        let flags = unsafe { (*fp_ptr).flags.load(std::sync::atomic::Ordering::SeqCst) };
        assert_ne!(
            flags & bex2_heap_types::FutureFlags::HANDLE_DROPPED.bits(),
            0
        );
        assert_eq!(unsafe { crate::ops::array_len(w.get_root(r_stack)) }, 0);

        // 2. Settled future: drop_step claims payload and pushes it; settler claim returns None.
        let fut_ready = w.alloc_future_val(0);
        let r_fr = w.push_root(fut_ready);
        let payload = w.alloc_array_val(0, unk);
        let r_pay = w.push_root(payload);
        let fr_ptr = bex2_scheduler::value_as_future(w.get_root(r_fr)).unwrap();
        let pool = bex2_scheduler::WaiterPool::new();
        assert!(unsafe {
            bex2_scheduler::future_settle(
                w.heap(),
                fr_ptr,
                bex2_heap_types::FUTURE_READY,
                w.get_root(r_pay),
                Value::NULL,
                &pool,
                |_, _| {},
            )
        });
        let (fh, fp) = bex2_abi::value_to_parts(w.get_root(r_fr));
        let (sh, sp) = bex2_abi::value_to_parts(w.get_root(r_stack));
        unsafe { crate::ops::baml_rt_drop_step(&raw mut *w, fh, fp, sh, sp, &raw mut thunk) };
        assert_eq!(unsafe { crate::ops::array_len(w.get_root(r_stack)) }, 1);
        let cur_stack = w.get_root(r_stack);
        let pushed = unsafe { crate::ops::array_get(&mut w, cur_stack, 0) };
        assert_eq!(pushed.to_words(), w.get_root(r_pay).to_words());
        let fr_ptr = bex2_scheduler::value_as_future(w.get_root(r_fr)).unwrap();
        assert!(unsafe { bex2_scheduler::future_take_dropped_handle_payload(fr_ptr) }.is_none());

        w.pop_roots_to(0);
    }
}
