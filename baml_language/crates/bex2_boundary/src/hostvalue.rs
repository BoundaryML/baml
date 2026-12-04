//! Host values: values the host owns, which BAML code holds and passes on but
//! cannot build or look into (`baml.host.Value`, a `@@rust_type` class).
//!
//! On the wire a host value is a `u64` token the host chose (tag 17, see the
//! crate README); the library never interprets it. Each token the host sends
//! becomes one `baml.host.Value` instance whose `@@rust_type` slot (slot 0,
//! which the compiler emits for such classes and the collector traces) holds
//! an owned object. The owned object's data is a [`Notice`] with the token,
//! and its drop function posts `HOST_VALUE_DROPPED` when the collector frees
//! it: the owned-object sweep that also reports freed host functions, run
//! after the collection, outside the stop-the-world pause. A host value
//! crossing back out is written from the token in the notice; no handle is
//! made, so nothing is counted on the way out.
//!
//! Collector safety: the owned object is rooted while the instance is
//! allocated, and the instance is stored in a GC-scanned slot by the caller
//! before its next allocation. Reading a token back (on a running worker, which
//! no collection can move objects under, since encoding never allocates)
//! follows the instance's slot to the owned object and its notice, which lives
//! until the drop function runs, after the object became unreachable.

use std::{
    ffi::c_void,
    sync::{Arc, Weak},
};

use bex2_heap::OSWorker;
use bex2_heap_types::{
    object::{ClassObject, InstanceObject, OwnedObject},
    value::{Value, atomic_load_value_relaxed, atomic_store_value_pub, tag},
};

use crate::library::{EVENT_HOST_VALUE_DROPPED, Event, EventSink, Status};

/// The data of a host value's owned object.
struct Notice {
    sink: Weak<EventSink>,
    token: u64,
    /// The call whose arguments or host reply brought the token in.
    call: u64,
}

/// Posts `HOST_VALUE_DROPPED` for a token the library read but did not keep
/// (it refused the bytes before making the token's object), so every token
/// it read gets exactly one event.
pub fn report_unkept(sink: &EventSink, token: u64, call: u64) {
    sink.push(dropped_event(token, call));
}

fn dropped_event(token: u64, call: u64) -> Event {
    Event {
        call,
        kind: EVENT_HOST_VALUE_DROPPED,
        status: Status::Returned,
        bytes: Vec::new(),
        reply: 0,
        host_fn: token,
    }
}

/// Builds a `baml.host.Value` (class `class`) holding `token`.
///
/// # Safety
/// `worker` is a registered, running worker; `class` is the program's
/// `baml.host.Value` class (a `@@rust_type` class with one slot). The caller
/// stores the result in a GC-scanned slot before its next allocation.
pub unsafe fn new_host_value(
    worker: &mut OSWorker,
    sink: &Arc<EventSink>,
    class: *const ClassObject,
    token: u64,
    call: u64,
) -> Value {
    let notice = Box::into_raw(Box::new(Notice {
        sink: Arc::downgrade(sink),
        token,
        call,
    }));
    let owned = worker.alloc_owned(notice.cast::<c_void>(), Some(host_value_dropped));
    let mark = worker.root_mark();
    let r_owned = worker.push_root(owned);
    // SAFETY: caller contract (a valid class object).
    let inst = unsafe { worker.alloc_instance(class) };
    let owned = worker.get_root(r_owned);
    worker.pop_roots_to(mark);
    let p = inst.as_ptr_unchecked().cast::<InstanceObject>();
    // SAFETY: a fresh instance of a class with one slot (the compiler emits
    // slot 0 for a `@@rust_type` class); nothing allocated since.
    unsafe {
        debug_assert!((*(*p).class).slot_count() >= 1);
        atomic_store_value_pub(InstanceObject::slots_ptr(p), owned);
    }
    inst
}

/// The token of a `baml.host.Value` instance the library made, or `None`
/// when its slot holds something else.
///
/// # Safety
/// `v` is a live instance of the program's `baml.host.Value` class, read on a
/// running worker that does not allocate before it is done with the result.
pub unsafe fn host_value_token(v: Value) -> Option<u64> {
    let p = v.as_ptr_unchecked().cast::<InstanceObject>();
    // SAFETY: caller contract: an instance with at least one slot.
    let slot = unsafe { atomic_load_value_relaxed(InstanceObject::slots_ptr(p)) };
    if slot.type_id() != tag::OWNED {
        return None;
    }
    let owned = slot.as_ptr_unchecked().cast::<OwnedObject>();
    // SAFETY: a live owned object; only the library makes owned objects with
    // this drop function, and their data is a `Notice` until it runs.
    unsafe {
        let ours = (*owned).drop_fn.is_some_and(|f| {
            std::ptr::fn_addr_eq(f, host_value_dropped as unsafe extern "C" fn(_))
        });
        if !ours || (*owned).data.is_null() {
            return None;
        }
        Some((*(*owned).data.cast::<Notice>()).token)
    }
}

/// Runs after the collection that found the owned object unreachable (or at
/// shutdown, when the sink is gone and nothing is posted).
unsafe extern "C" fn host_value_dropped(data: *mut c_void) {
    if data.is_null() {
        return;
    }
    // SAFETY: `data` is the `Box<Notice>` made in `new_host_value`, dropped once.
    let notice = unsafe { Box::from_raw(data.cast::<Notice>()) };
    if let Some(sink) = notice.sink.upgrade() {
        sink.push(dropped_event(notice.token, notice.call));
    }
}
