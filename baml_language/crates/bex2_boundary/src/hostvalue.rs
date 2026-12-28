//! Host values (`baml.host.Value`) and host function drop notices, stored
//! safely via BEP-092's typed `Arc<T>` payload vtable (`bex2_embed::heap::Worker::box_rust`
//! / `Worker::rust_payload`).

use std::{
    any::Any,
    ptr::NonNull,
    sync::{
        Arc, RwLock,
        atomic::{AtomicPtr, Ordering},
    },
};

use bex2_embed::heap::{ClassRef, Value, Worker};

use crate::engine::Cx;

/// Where drop notices go (the library's event queue).
pub trait DropSink: Send + Sync {
    /// The collector freed the host value `token` brought in by `call`.
    fn host_value_dropped(&self, call: u64, token: u64);
    /// The collector freed the closure of host function `host_fn` made by `call`.
    fn host_fn_dropped(&self, call: u64, host_fn: u64);
}

static SINK: RwLock<Option<Arc<dyn DropSink>>> = RwLock::new(None);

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

pub fn report_unkept_value(call: u64, token: u64) {
    if let Some(s) = current_sink() {
        s.host_value_dropped(call, token);
    }
}

pub fn report_unkept_fn(call: u64, host_fn: u64) {
    if let Some(s) = current_sink() {
        s.host_fn_dropped(call, host_fn);
    }
}

/// The Rust payload of a `baml.host.Value` the library made.
pub struct HostValueToken {
    pub token: u64,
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

/// A hold on a host value's or host function's drop notice payload.
pub type HostValueHold = Arc<dyn Any + Send + Sync>;

static CLASS: AtomicPtr<u8> = AtomicPtr::new(std::ptr::null_mut());

/// Records the program's `baml.host.Value` class for [`new_host_value`].
pub fn set_host_value_class(class: ClassRef) {
    CLASS.store(class.addr().as_ptr().cast::<u8>(), Ordering::Release);
}

pub fn new_host_value(cx: &mut Cx, call: u64, token: u64) -> Result<Value, String> {
    let class = CLASS.load(Ordering::Acquire);
    if class.is_null() {
        return Err("this library has no `baml.host.Value`".to_string());
    }
    Ok(new_host_value_of(cx, class.cast_const(), call, token))
}

pub fn new_host_value_of(cx: &mut Cx, class: *const u8, call: u64, token: u64) -> Value {
    let payload = Arc::new(HostValueToken {
        token,
        call,
        sink: current_sink(),
    });
    let mut w = cx.embed_worker();
    if let Some(nn) = NonNull::new(class.cast_mut().cast::<()>()) {
        let cls = unsafe { ClassRef::from_addr(nn) };
        w.box_rust(cls, payload)
    } else {
        w.box_rust_anonymous(payload)
    }
}

/// The Rust payload of a host function closure's drop notice.
pub struct HostFnNotice {
    pub host_fn: u64,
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

pub fn new_host_fn_notice(cx: &mut Cx, call: u64, host_fn: u64) -> Value {
    let payload = Arc::new(HostFnNotice {
        host_fn,
        call,
        sink: current_sink(),
    });
    cx.embed_worker().box_rust_anonymous(payload)
}

/// A hold on the payload of a Rust-backed object this module made.
pub fn payload_hold(value: Value) -> Option<HostValueHold> {
    if let Some(tok) = Worker::rust_payload::<HostValueToken>(value) {
        return Some(tok);
    }
    if let Some(notice) = Worker::rust_payload::<HostFnNotice>(value) {
        return Some(notice);
    }
    None
}

fn is_host_value_instance(value: Value) -> bool {
    let class = CLASS.load(Ordering::Acquire);
    !class.is_null()
        && crate::encode::class_of(value).is_some_and(|c| c.addr().as_ptr().cast::<u8>() == class)
}

pub fn host_value_token(value: Value) -> Option<u64> {
    if !is_host_value_instance(value) {
        return None;
    }
    Worker::rust_payload::<HostValueToken>(value).map(|p| p.token)
}

pub fn host_value_hold(value: Value) -> Option<(u64, HostValueHold)> {
    if !is_host_value_instance(value) {
        return None;
    }
    let arc = Worker::rust_payload::<HostValueToken>(value)?;
    let token = arc.token;
    Some((token, arc))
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
