//! Host values (`baml.host.Value`): a token the host owns, held by BAML
//! code. `baml.host.Value` is a `rust "baml_runtime" class`, so an instance is a `RustInstanceObject`; the library allocates
//! it with a Rust payload ([`HostValueToken`]: the token and the call id),
//! whose drop (run by the collector when the instance is unreachable, or
//! when the last [`HostValueHold`] goes) posts `HOST_VALUE_DROPPED` through
//! [`DropSink`].
//!
//! The library implements [`DropSink`] in `library.rs` and installs it with
//! [`install_drop_sink`].
//!
//! Every token in bytes the library accepted gets exactly one report: the
//! payload's drop for a token the decoder made an object for, or
//! [`report_unkept_value`] (and [`report_unkept_fn`] for host function ids)
//! for one it read or found but did not keep.
//!
//! The payload sits behind `baml_native_rt`'s Rust class backing (a boxed
//! `Arc<dyn Any + Send + Sync>`, `box_rust_class_by_class`); reading it back
//! downcasts, so an instance with another payload is never taken for one.

use std::{
    any::Any,
    sync::{Arc, RwLock},
};

use baml_native_rt::__glue as glue;
use bex2_abi::{value_as_raw_ptr, value_layout};
use bex2_heap_types::{ClassObject, ObjectLayout, RustInstanceObject, ThinPtr, Value};

use crate::engine::Cx;

/// Where drop notices go (the library's event queue).
pub trait DropSink: Send + Sync {
    /// The collector freed the host value `token` brought in by `call`.
    fn host_value_dropped(&self, call: u64, token: u64);
    /// The collector freed the closure of host function `host_fn` made by `call`.
    fn host_fn_dropped(&self, call: u64, host_fn: u64);
}

static SINK: RwLock<Option<Arc<dyn DropSink>>> = RwLock::new(None);

/// Installs the sink drop notices go to (`None` at shutdown: values freed
/// later report to the sink current when they were made, which the library
/// makes a no-op once stopped).
pub fn install_drop_sink(sink: Option<Arc<dyn DropSink>>) {
    *SINK
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = sink;
}

fn current_sink() -> Option<Arc<dyn DropSink>> {
    SINK.read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// Reports a host value token the library read (or found in accepted bytes)
/// but made no object for.
pub fn report_unkept_value(call: u64, token: u64) {
    if let Some(s) = current_sink() {
        s.host_value_dropped(call, token);
    }
}

/// Reports a host function id the library read (or found in accepted bytes)
/// but made no closure for.
pub fn report_unkept_fn(call: u64, host_fn: u64) {
    if let Some(s) = current_sink() {
        s.host_fn_dropped(call, host_fn);
    }
}

/// The Rust payload of a `baml.host.Value` the library made. Dropped once:
/// that posts `HOST_VALUE_DROPPED`.
pub struct HostValueToken {
    pub token: u64,
    /// The call whose arguments or host reply brought the token in.
    pub call: u64,
    sink: Option<Arc<dyn DropSink>>,
}

impl Drop for HostValueToken {
    fn drop(&mut self) {
        if let Some(s) = self.sink.take() {
            s.host_value_dropped(self.call, self.token);
        }
    }
}

/// A reference to a host value's payload: while one is alive, the token's
/// dropped notice is held back (bytes that carry the token hold one until
/// they reach the host).
pub type HostValueHold = Arc<dyn Any + Send + Sync>;

/// The `baml.host.Value` class of the program, set by the decoder from the
/// program model the first time it needs it ([`new_host_value`] has no
/// program).
static CLASS: std::sync::atomic::AtomicPtr<u8> =
    std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

/// Records the program's `baml.host.Value` class for [`new_host_value`].
pub fn set_host_value_class(class: ThinPtr<ClassObject>) {
    CLASS.store(
        class.addr().as_ptr().cast::<u8>(),
        std::sync::atomic::Ordering::Release,
    );
}

/// A new `baml.host.Value` holding `token`, brought in by `call`. The caller
/// stores the result into a root before its next allocation.
pub fn new_host_value(cx: &mut Cx, call: u64, token: u64) -> Result<Value, String> {
    let class = CLASS.load(std::sync::atomic::Ordering::Acquire);
    if class.is_null() {
        return Err("this library has no `baml.host.Value`".to_string());
    }
    Ok(new_host_value_of(cx, class.cast_const(), call, token))
}

/// [`new_host_value`] with the class given (`class` is the program's own
/// static class object; the glue call became `unsafe` on the new base).
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub fn new_host_value_of(cx: &mut Cx, class: *const u8, call: u64, token: u64) -> Value {
    let payload = HostValueToken {
        token,
        call,
        sink: current_sink(),
    };
    // SAFETY: a live value of the running worker (the glue function is `unsafe` on the new base).
    learn_drop_fn(unsafe { glue::box_rust_class_by_class(cx.ctx(), class, payload) })
}

/// The payload of a Rust-backed instance `box_rust_class_by_class` made with
/// a `T`, as a new strong `Arc<T>`; `None` for any other object. On the new
/// base the payload is `Arc::into_raw(Arc<T>)` with `arc_payload_vtable::<T>`,
/// whose `type_id` says which `T`.
fn typed_payload<T: Send + Sync + 'static>(value: Value) -> Option<Arc<T>> {
    // SAFETY: reads the header of a live value only.
    if unsafe { value_layout(value) } != Some(ObjectLayout::RustInstance) {
        return None;
    }
    let nn = std::ptr::NonNull::new(value_as_raw_ptr(value).cast::<()>())?;
    // SAFETY: a live Rust instance; its payload is set at allocation and
    // freed only when the collector entombs the object, after it became
    // unreachable (the caller holds the value on a running worker).
    let obj = unsafe { ThinPtr::<RustInstanceObject>::from_addr(nn).as_ref() };
    let p = obj.payload();
    let vt = p.vtable()?;
    if p.data().is_null() || (vt.type_id)() != std::any::TypeId::of::<T>() {
        return None;
    }
    let raw = p.data().cast_const().cast::<T>();
    // SAFETY: `raw` came from `Arc::<T>::into_raw` (the vtable is `T`'s) and
    // the object keeps its strong count while it lives: take one more.
    unsafe {
        Arc::increment_strong_count(raw);
        Some(Arc::from_raw(raw))
    }
}

/// Kept for the call sites: the new base needs nothing learnt from the first
/// object made (the payload's vtable names its type).
fn learn_drop_fn(made: Value) -> Value {
    made
}

/// The Rust payload of a host function closure's drop notice (a capture of
/// the closure). Dropped once, when the collector frees the closure and no
/// host call holds it any more: that posts `HOST_FN_DROPPED`.
pub struct HostFnNotice {
    pub host_fn: u64,
    /// The call whose arguments brought the host function in.
    pub call: u64,
    sink: Option<Arc<dyn DropSink>>,
}

impl Drop for HostFnNotice {
    fn drop(&mut self) {
        if let Some(s) = self.sink.take() {
            s.host_fn_dropped(self.call, self.host_fn);
        }
    }
}

/// A new drop notice for host function `host_fn` made by `call`: a
/// Rust-backed object of the runtime's anonymous class. The caller stores it
/// into a root (a closure capture) before its next allocation.
pub fn new_host_fn_notice(cx: &mut Cx, call: u64, host_fn: u64) -> Value {
    let payload = HostFnNotice {
        host_fn,
        call,
        sink: current_sink(),
    };
    // SAFETY: a live value of the running worker (the glue function is `unsafe` on the new base).
    learn_drop_fn(unsafe { glue::box_rust_class_by_class(cx.ctx(), std::ptr::null(), payload) })
}

/// A hold on the payload of a Rust-backed object this module made (a host
/// value or a host function's drop notice): its notice waits while the hold
/// lives. Only for a value known to be one of ours (a host closure's notice
/// capture); the drop-function check guards the rest.
pub fn payload_hold(value: Value) -> Option<HostValueHold> {
    typed_payload::<HostValueToken>(value)
        .map(|a| a as HostValueHold)
        .or_else(|| typed_payload::<HostFnNotice>(value).map(|a| a as HostValueHold))
}

/// Whether `value` is an instance of the program's `baml.host.Value` class
/// (what makes it a host value: its class, never its layout; every other
/// Rust-backed instance is an opaque object, a handle).
fn is_host_value_instance(value: Value) -> bool {
    let class = CLASS.load(std::sync::atomic::Ordering::Acquire);
    !class.is_null()
        && crate::encode::class_of(value).is_some_and(|c| c.addr().as_ptr().cast::<u8>() == class)
}

/// The token of a `baml.host.Value` instance, or `None` for anything else.
pub fn host_value_token(value: Value) -> Option<u64> {
    if !is_host_value_instance(value) {
        return None;
    }
    typed_payload::<HostValueToken>(value).map(|p| p.token)
}

/// The token of a host value with a hold on its payload (see [`HostValueHold`]).
pub fn host_value_hold(value: Value) -> Option<(u64, HostValueHold)> {
    if !is_host_value_instance(value) {
        return None;
    }
    let arc = typed_payload::<HostValueToken>(value)?;
    Some((arc.token, arc as HostValueHold))
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    #[derive(Default)]
    struct Log(Mutex<Vec<(u64, u64, bool)>>);

    impl DropSink for Log {
        fn host_value_dropped(&self, call: u64, token: u64) {
            self.0.lock().unwrap().push((call, token, true));
        }
        fn host_fn_dropped(&self, call: u64, host_fn: u64) {
            self.0.lock().unwrap().push((call, host_fn, false));
        }
    }

    #[test]
    fn a_payload_reports_once_when_its_last_hold_goes() {
        let log = Arc::new(Log::default());
        let p: HostValueHold = Arc::new(HostValueToken {
            token: 7,
            call: 3,
            sink: Some(log.clone()),
        });
        let hold = Arc::clone(&p);
        drop(p);
        assert!(log.0.lock().unwrap().is_empty(), "held back by the hold");
        drop(hold);
        assert_eq!(*log.0.lock().unwrap(), vec![(3, 7, true)]);
    }
}
