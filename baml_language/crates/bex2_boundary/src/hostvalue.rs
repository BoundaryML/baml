//! Host values (`baml.host.Value`, format 5): a token the host owns, held
//! by BAML code. On this base `baml.host.Value` is a `rust "baml_runtime"
//! class`, so an instance is a `RustInstanceObject`; the library allocates
//! it with a Rust payload ([`HostValueToken`]: the token and the call id),
//! whose drop (run by the collector when the instance is unreachable, or
//! when the last [`HostValueHold`] goes) posts `HOST_VALUE_DROPPED` through
//! [`DropSink`].
//!
//! **Seam.** Track C owns this file; track B implements [`DropSink`] in
//! `library.rs` and installs it with [`install_drop_sink`]. The old
//! `hostvalue.rs` (2d7a79548e) is the reference.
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
/// program model the first time it needs it (the frozen [`new_host_value`]
/// has no program).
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

/// [`new_host_value`] with the class given.
pub fn new_host_value_of(cx: &mut Cx, class: *const u8, call: u64, token: u64) -> Value {
    let payload = HostValueToken {
        token,
        call,
        sink: current_sink(),
    };
    learn_drop_fn(glue::box_rust_class_by_class(cx.ctx(), class, payload))
}

/// The boxed `Arc` behind a Rust-backed instance (`baml_native_rt`'s
/// representation), if `value` is one.
fn erased_payload(value: Value) -> Option<&'static Arc<dyn Any + Send + Sync>> {
    let (data, drop_fn) = raw_payload(value)?;
    // Only an object `box_rust_class_by_class` made has that layout: other
    // Rust-backed classes (the runtime's own, `alloc_rust_handle`) box their
    // payload differently. Its drop function says which.
    let ours = OUR_DROP_FN.load(std::sync::atomic::Ordering::Acquire);
    if data.is_null() || ours == 0 || drop_fn != ours {
        return None;
    }
    // SAFETY: `baml_native_rt` boxes an `Arc<dyn Any + Send + Sync>` there.
    Some(unsafe { &*data.cast::<Arc<dyn Any + Send + Sync>>() })
}

/// The payload pointer and drop function of a Rust-backed instance.
fn raw_payload(value: Value) -> Option<(*mut std::ffi::c_void, usize)> {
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
    Some((p.data, p.drop_fn.map_or(0, |f| f as usize)))
}

/// The drop function `baml_native_rt` gives the objects
/// `box_rust_class_by_class` makes, learnt from the first one this module
/// makes (0 before).
static OUR_DROP_FN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn learn_drop_fn(made: Value) -> Value {
    if let Some((_, f)) = raw_payload(made)
        && f != 0
    {
        OUR_DROP_FN.store(f, std::sync::atomic::Ordering::Release);
    }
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
    learn_drop_fn(glue::box_rust_class_by_class(
        cx.ctx(),
        std::ptr::null(),
        payload,
    ))
}

/// A hold on the payload of a Rust-backed object this module made (a host
/// value or a host function's drop notice): its notice waits while the hold
/// lives. Only for a value known to be one of ours (a host closure's notice
/// capture); the drop-function check guards the rest.
pub fn payload_hold(value: Value) -> Option<HostValueHold> {
    let arc = erased_payload(value)?;
    (arc.is::<HostValueToken>() || arc.is::<HostFnNotice>()).then(|| Arc::clone(arc))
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
    erased_payload(value)?
        .downcast_ref::<HostValueToken>()
        .map(|p| p.token)
}

/// The token of a host value with a hold on its payload (see [`HostValueHold`]).
pub fn host_value_hold(value: Value) -> Option<(u64, HostValueHold)> {
    if !is_host_value_instance(value) {
        return None;
    }
    let arc = erased_payload(value)?;
    let token = arc.downcast_ref::<HostValueToken>()?.token;
    Some((token, Arc::clone(arc)))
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
