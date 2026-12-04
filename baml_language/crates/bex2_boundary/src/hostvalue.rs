//! Host values: values the host owns, which BAML code holds and passes on but
//! cannot build or look into (`baml.host.Value`, a `@@rust_type` class).
//!
//! On the wire a host value is a `u64` token the host chose (tag 17, see the
//! crate README); the library never interprets it. Each token the host sends
//! becomes one `baml.host.Value` instance whose `@@rust_type` slot (slot 0,
//! which the compiler emits for such classes and the collector traces) holds
//! an owned object. The owned object's data is a boxed [`Pin`] of the token's
//! [`Notice`]; its drop function drops that pin when the collector frees the
//! object (the owned-object sweep, run after the collection, outside the
//! stop-the-world pause).
//!
//! `HOST_VALUE_DROPPED` is posted when the notice itself is dropped, that is
//! when its last pin goes. Besides the object, every piece of bytes that
//! carries the token holds a pin until it reaches the host: an event until it
//! is popped, a result until `call_sync` hands it over or `take` copies it, an
//! unhandled-failure report until it is posted. So the dropped event for a
//! token always comes after every event or result that names it, whatever
//! order the collector frees things in.
//!
//! Collector safety: the owned object is rooted while the instance is
//! allocated, and the instance is stored in a GC-scanned slot by the caller
//! before its next allocation. Reading a token back (on a running worker, which
//! no collection can move objects under, since encoding never allocates)
//! follows the instance's slot to the owned object and its pin, which lives
//! until the drop function runs, after the object became unreachable.
//!
//! Lock rule: dropping a pin can post an event, which takes the event queue's
//! lock. Never drop a pin (or anything holding one) while holding that lock.

use std::{
    ffi::c_void,
    sync::{Arc, Weak},
};

use bex2_heap::OSWorker;
use bex2_heap_types::{
    object::{ClassObject, InstanceObject, OwnedObject},
    value::{Value, atomic_load_value_relaxed, atomic_store_value_pub, tag},
};

use crate::library::{EVENT_HOST_FN_DROPPED, EVENT_HOST_VALUE_DROPPED, Event, EventSink, Status};

/// One host value token (or host function id) the library holds: dropped,
/// and the host told (`HOST_VALUE_DROPPED`, or `HOST_FN_DROPPED` for a host
/// function's closure), when the last [`Pin`] to it goes.
pub struct Notice {
    sink: Weak<EventSink>,
    /// `EVENT_HOST_VALUE_DROPPED` or `EVENT_HOST_FN_DROPPED`.
    kind: u32,
    token: u64,
    /// The call whose arguments or host reply brought the token in.
    call: u64,
}

impl Drop for Notice {
    fn drop(&mut self) {
        // After shutdown the sink is gone: no event (documented).
        if let Some(sink) = self.sink.upgrade() {
            sink.push(dropped_event(self.kind, self.token, self.call));
        }
    }
}

/// A fresh notice for a host function's closure (id `host_fn`, made by call
/// `call`), boxed for an owned object whose drop function is [`drop_pin`].
pub fn host_fn_pin(sink: &Arc<EventSink>, host_fn: u64, call: u64) -> *mut c_void {
    Box::into_raw(Box::new(Arc::new(Notice {
        sink: Arc::downgrade(sink),
        kind: EVENT_HOST_FN_DROPPED,
        token: host_fn,
        call,
    })))
    .cast::<c_void>()
}

/// A pin of the notice an owned object made by this module holds, when it
/// is one.
///
/// # Safety
/// `owned` is a live owned object, read on a running worker.
pub unsafe fn owned_pin(owned: Value) -> Option<Pin> {
    if owned.type_id() != tag::OWNED {
        return None;
    }
    let o = owned.as_ptr_unchecked().cast::<OwnedObject>();
    // SAFETY: caller contract; only this module makes owned objects with
    // `drop_pin`, and their data is a boxed `Pin` until it runs.
    unsafe {
        let ours = (*o)
            .drop_fn
            .is_some_and(|f| std::ptr::fn_addr_eq(f, drop_pin as unsafe extern "C" fn(_)));
        if !ours || (*o).data.is_null() {
            return None;
        }
        Some(Arc::clone(&*(*o).data.cast::<Pin>()))
    }
}

/// A reference that keeps a token's dropped event from being posted.
pub type Pin = Arc<Notice>;

/// The pins of the tokens in one piece of bytes.
pub type Pins = Vec<Pin>;

/// Posts `HOST_VALUE_DROPPED` for a token the library read (or found in bytes
/// it accepted) but did not keep, so every such token gets exactly one event.
pub fn report_unkept(sink: &EventSink, token: u64, call: u64) {
    sink.push(dropped_event(EVENT_HOST_VALUE_DROPPED, token, call));
}

/// Posts `HOST_FN_DROPPED` for a host function id the library read (or
/// found in bytes it accepted) but made no closure for.
pub fn report_unkept_fn(sink: &EventSink, host_fn: u64, call: u64) {
    sink.push(dropped_event(EVENT_HOST_FN_DROPPED, host_fn, call));
}

fn dropped_event(kind: u32, token: u64, call: u64) -> Event {
    Event {
        call,
        kind,
        status: Status::Returned,
        bytes: Vec::new(),
        reply: 0,
        host_fn: token,
        pins: Vec::new(),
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
    let pin: Box<Pin> = Box::new(Arc::new(Notice {
        sink: Arc::downgrade(sink),
        kind: EVENT_HOST_VALUE_DROPPED,
        token,
        call,
    }));
    let data = Box::into_raw(pin);
    let owned = worker.alloc_owned(data.cast::<c_void>(), Some(drop_pin));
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

/// The token of a `baml.host.Value` instance the library made, with a pin
/// that holds back its dropped event, or `None` when its slot holds
/// something else.
///
/// # Safety
/// `v` is a live instance of the program's `baml.host.Value` class, read on a
/// running worker that does not allocate before it is done with the result.
pub unsafe fn host_value_token(v: Value) -> Option<(u64, Pin)> {
    let p = v.as_ptr_unchecked().cast::<InstanceObject>();
    // SAFETY: caller contract: an instance with at least one slot.
    let slot = unsafe { atomic_load_value_relaxed(InstanceObject::slots_ptr(p)) };
    // SAFETY: reachable from a live instance.
    let pin = unsafe { owned_pin(slot) }?;
    (pin.kind == EVENT_HOST_VALUE_DROPPED).then(|| (pin.token, pin))
}

/// Runs after the collection that found the owned object (of a host value
/// or a host function's closure) unreachable, or at shutdown: drops the
/// object's pin, which posts the event unless bytes or host calls that name
/// the token still hold one.
pub unsafe extern "C" fn drop_pin(data: *mut c_void) {
    if data.is_null() {
        return;
    }
    // SAFETY: `data` is a `Box<Pin>` made in this module, dropped once.
    drop(unsafe { Box::from_raw(data.cast::<Pin>()) });
}
