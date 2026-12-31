use std::{
    any::Any,
    collections::HashMap,
    ptr::NonNull,
    sync::{
        Arc, Mutex, PoisonError, RwLock,
        atomic::{AtomicBool, AtomicPtr, Ordering},
    },
};

use bex2_abi::OSWorker;
use bex2_embed::heap::{ClassRef, Value, Worker};
use bex2_heap::GcHandle;

use crate::engine::Cx;

/// Per-call `baml.host.Value` GC roots, keeping the canonical object made for
/// each `(call, token)` pair alive until the call finishes.
///
/// Backed by Layer 1 [`GcHandle`]s so it requires no custom GC root visitor,
/// and enforces zero nested locks (never holds `by_call` while calling
/// `GcRootTable` methods or dropping `GcHandle`s).
#[derive(Default)]
pub struct CallHostValues {
    by_call: Mutex<HashMap<u64, Vec<(u64, GcHandle)>>>,
}

impl CallHostValues {
    /// Opens call `call`'s table. Only the call's own argument decode does
    /// this: a decode after the call ended (a host function's reply in a
    /// task the call spawned) finds no table and adds to none, so nothing
    /// is rooted for a call that is over.
    pub fn open(&self, call: u64) {
        self.by_call
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(call)
            .or_default();
    }

    /// Returns the `baml.host.Value` object call `call` already made for
    /// `token`, resolved on `worker` (valid until the next allocation).
    pub fn get(&self, worker: &OSWorker, call: u64, token: u64) -> Option<Value> {
        let handle = {
            let guard = self.by_call.lock().unwrap_or_else(PoisonError::into_inner);
            guard
                .get(&call)?
                .iter()
                .find(|(t, _)| *t == token)
                .map(|(_, h)| h.clone())
        }?;
        let val = worker.resolve_root(&handle);
        drop(handle);
        Some(val)
    }

    /// Records `value` for `(call, token)` atomically, returning the canonical
    /// object for that pair (an already-recorded object if a concurrent task
    /// raced to allocate the same token, or `value`).
    pub fn remember(&self, worker: &mut OSWorker, call: u64, token: u64, value: Value) -> Value {
        let new_handle = worker.root(value);
        let existing = {
            let mut guard = self.by_call.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(entries) = guard.get_mut(&call) {
                if let Some((_, existing)) = entries.iter().find(|(tok, _)| *tok == token) {
                    Some(existing.clone())
                } else {
                    entries.push((token, new_handle));
                    return value;
                }
            } else {
                None
            }
        };
        // Lock released before dropping `new_handle` or resolving `existing`.
        drop(new_handle);
        match existing {
            Some(h) => {
                let v = worker.resolve_root(&h);
                drop(h);
                v
            }
            None => value,
        }
    }

    /// Drops all GC roots held for `call` (strictly outside the lock).
    pub fn forget(&self, call: u64) {
        let removed = self
            .by_call
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&call);
        drop(removed);
    }

    /// Drops all GC roots held for all calls (on shutdown, strictly outside the lock).
    pub fn clear(&self) {
        let drained: Vec<Vec<(u64, GcHandle)>> = {
            let mut guard = self.by_call.lock().unwrap_or_else(PoisonError::into_inner);
            guard.drain().map(|(_, v)| v).collect()
        };
        drop(drained);
    }

    /// Total `baml.host.Value` objects currently rooted for running calls (for `baml_lib_stats`).
    pub fn count(&self) -> usize {
        self.by_call
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .map(Vec::len)
            .sum()
    }
}

pub trait DropSink: Send + Sync {
    fn host_value_dropped(&self, call: u64, token: u64);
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

pub struct HostValueToken {
    pub token: u64,
    pub call: u64,
    sink: Option<Arc<dyn DropSink>>,
    disarmed: AtomicBool,
}

impl HostValueToken {
    /// Suppresses the drop notification when a synchronous host operation fails
    /// and the host rolls back the token's refcount itself.
    pub fn disarm(&self) {
        self.disarmed.store(true, Ordering::Release);
    }
}

impl Drop for HostValueToken {
    fn drop(&mut self) {
        if !self.disarmed.load(Ordering::Acquire)
            && let Some(s) = self.sink.take()
        {
            s.host_value_dropped(self.call, self.token);
        }
    }
}

pub type HostValueHold = Arc<dyn Any + Send + Sync>;

static CLASS: AtomicPtr<u8> = AtomicPtr::new(std::ptr::null_mut());

/// Records the program's `baml.host.Value` class for [`new_host_value_of`].
pub fn set_host_value_class(class: ClassRef) {
    CLASS.store(class.addr().as_ptr().cast::<u8>(), Ordering::Release);
}

pub fn new_host_value_of(
    cx: &mut Cx,
    class: *const u8,
    call: u64,
    token: u64,
) -> (Value, Arc<HostValueToken>) {
    let payload = Arc::new(HostValueToken {
        token,
        call,
        sink: current_sink(),
        disarmed: AtomicBool::new(false),
    });
    let tracked = Arc::clone(&payload);
    let mut w = cx.embed_worker();
    let val = if let Some(nn) = NonNull::new(class.cast_mut().cast::<()>()) {
        let cls = unsafe { ClassRef::from_addr(nn) };
        w.box_rust(cls, payload)
    } else {
        w.box_rust_anonymous(payload)
    };
    (val, tracked)
}

pub struct HostFnNotice {
    pub host_fn: u64,
    pub call: u64,
    sink: Option<Arc<dyn DropSink>>,
    disarmed: AtomicBool,
}

impl HostFnNotice {
    /// Suppresses the drop notification when a synchronous host operation fails
    /// and the host rolls back the callback registration itself.
    pub fn disarm(&self) {
        self.disarmed.store(true, Ordering::Release);
    }
}

impl Drop for HostFnNotice {
    fn drop(&mut self) {
        if !self.disarmed.load(Ordering::Acquire)
            && let Some(s) = self.sink.take()
        {
            s.host_fn_dropped(self.call, self.host_fn);
        }
    }
}

pub fn new_host_fn_notice(cx: &mut Cx, call: u64, host_fn: u64) -> (Value, Arc<HostFnNotice>) {
    let payload = Arc::new(HostFnNotice {
        host_fn,
        call,
        sink: current_sink(),
        disarmed: AtomicBool::new(false),
    });
    let tracked = Arc::clone(&payload);
    let val = cx.embed_worker().box_rust_anonymous(payload);
    (val, tracked)
}

/// Transaction guard for synchronous handle operations (`baml_lib_alloc`,
/// `baml_lib_alloc_typed`, `field_set`, `list_*`, `map_*`) where returning a
/// non-OK status transfers cleanup ownership back to the host's synchronous
/// rollback (`Sent::undo` / `frame.rollback`).
///
/// - On [`Self::commit`]: drops tracked `Arc`s while leaving their payloads
///   armed so future GC collection notifies the host, and flushes any deferred
///   unkept notices (such as duplicate `HOST_VALUE` tokens deduplicated within
///   one allocation payload).
/// - On `Drop` without `commit`: disarms every `HostValueToken` and
///   `HostFnNotice` allocated during the failed operation so later GC
///   collection of those unreachable objects emits zero notifications, and
///   suppresses all deferred unkept notices so the host's rollback is the sole
///   cleanup owner.
#[derive(Default)]
pub struct SyncDecodeTx {
    created_values: Vec<Arc<HostValueToken>>,
    created_fns: Vec<Arc<HostFnNotice>>,
    unkept_values: Vec<(u64, u64)>,
    unkept_fns: Vec<(u64, u64)>,
    committed: bool,
}

impl SyncDecodeTx {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn track_value(&mut self, token: Arc<HostValueToken>) {
        self.created_values.push(token);
    }

    pub fn track_fn(&mut self, notice: Arc<HostFnNotice>) {
        self.created_fns.push(notice);
    }

    pub fn defer_unkept_value(&mut self, call: u64, token: u64) {
        self.unkept_values.push((call, token));
    }

    pub fn defer_unkept_fn(&mut self, call: u64, host_fn: u64) {
        self.unkept_fns.push((call, host_fn));
    }

    pub fn commit(mut self) {
        self.committed = true;
        self.created_values.clear();
        self.created_fns.clear();
        for (call, token) in self.unkept_values.drain(..) {
            report_unkept_value(call, token);
        }
        for (call, host_fn) in self.unkept_fns.drain(..) {
            report_unkept_fn(call, host_fn);
        }
    }
}

impl Drop for SyncDecodeTx {
    fn drop(&mut self) {
        if !self.committed {
            for tok in &self.created_values {
                tok.disarm();
            }
            for notice in &self.created_fns {
                notice.disarm();
            }
        }
    }
}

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
            disarmed: AtomicBool::new(false),
        });
        let hold = Arc::clone(&p);
        drop(p);
        assert!(log.0.lock().unwrap().is_empty(), "held back by the hold");
        drop(hold);
        assert_eq!(*log.0.lock().unwrap(), vec![(3, 7, true)]);
    }

    #[test]
    fn sync_decode_tx_rollback_disarms_created_payloads() {
        let log = Arc::new(Log::default());
        let hv = Arc::new(HostValueToken {
            token: 42,
            call: 0,
            sink: Some(log.clone()),
            disarmed: AtomicBool::new(false),
        });
        let hf = Arc::new(HostFnNotice {
            host_fn: 99,
            call: 0,
            sink: Some(log.clone()),
            disarmed: AtomicBool::new(false),
        });
        {
            let mut tx = SyncDecodeTx::new();
            tx.track_value(Arc::clone(&hv));
            tx.track_fn(Arc::clone(&hf));
            tx.defer_unkept_value(0, 42);
            // Dropped without commit -> disarms both and suppresses deferred unkept.
        }
        drop(hv);
        drop(hf);
        assert!(
            log.0.lock().unwrap().is_empty(),
            "rollback must suppress all drop notifications"
        );
    }

    #[test]
    fn sync_decode_tx_commit_leaves_payloads_armed() {
        let log = Arc::new(Log::default());
        let hv = Arc::new(HostValueToken {
            token: 42,
            call: 0,
            sink: Some(log.clone()),
            disarmed: AtomicBool::new(false),
        });
        let mut tx = SyncDecodeTx::new();
        tx.track_value(Arc::clone(&hv));
        tx.commit();
        assert!(log.0.lock().unwrap().is_empty());
        drop(hv);
        assert_eq!(*log.0.lock().unwrap(), vec![(0, 42, true)]);
    }
}
