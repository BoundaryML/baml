//! Host functions called from BAML.
//!
//! **Seam (frozen for phase 1; filled in phase 2).** A host function passed
//! as an argument becomes a BAML closure made by
//! `bex2_scheduler::alloc_rust_task_closure`: its body is [`host_fn_entry`]
//! (Rust, behind the runtime's migration-safe closure trampoline, which
//! pushes a sentinel anchor and reloads the pinned worker register), its
//! captures are the host function id, the declared signature's index and
//! the creating call's id. Compiled code calls it like any closure.
//!
//! When BAML calls it, [`host_fn_entry`] encodes the arguments, posts the
//! host call through [`HostSink`] (to a waiting `call_sync` thread or the
//! event queue), parks the task with `engine::wait_for_reply`
//! (`task_io_wait`) until [`ReplySlot::answer`] wakes it, then decodes the
//! reply on the live worker and returns it or throws it.
//!
//! Phase 0 has: the closure, the post, the wait, a returned or thrown reply.
//! Phase 2 adds: host errors, panics, contract violations, `HOST_FN_DROPPED`
//! (a Rust-backed capture whose drop posts it), cancellation reporting.

use std::sync::{Arc, Mutex, RwLock};

use bex2_abi::OSWorker;
use bex2_heap_types::Value;
use bex2_scheduler::alloc_rust_task_closure;

use crate::{
    decode::{Inputs, Reply, decode_reply},
    encode::Encoder,
    engine::{Cx, ReplyWaker, reply_waker, wait_for_reply},
    handles::HandleTable,
    program::{FnTy, Program},
};

/// Status of a host reply: the function returned (bytes = one self-describing value).
pub const REPLY_RETURNED: u32 = 0;
/// Status of a host reply: the function threw (bytes = one self-describing value).
pub const REPLY_THREW: u32 = 1;
/// Status of a host reply: a host error (`baml.errors.HostCallable` record).
pub const REPLY_HOST_ERROR: u32 = 2;
/// Status of a host reply: the host function panicked.
pub const REPLY_PANIC: u32 = 3;

/// Where host calls go: implemented by the library.
pub trait HostSink: Send + Sync {
    /// Posts a host call of `call`'s code to host function `host_fn` with the
    /// encoded arguments; the answer arrives in `slot`. Returns the reply id.
    fn post_host_call(&self, call: u64, host_fn: u64, args: Vec<u8>, slot: Arc<ReplySlot>) -> u64;
}

/// One waiting host call.
#[derive(Default)]
pub struct ReplySlot {
    answer: Mutex<Option<(u32, Vec<u8>)>>,
    waker: Mutex<Option<ReplyWaker>>,
}

impl ReplySlot {
    /// Delivers the host's answer and wakes the waiting task. Returns false
    /// when it was already answered.
    pub fn answer(&self, status: u32, bytes: Vec<u8>) -> bool {
        {
            let mut a = self.answer.lock().unwrap();
            if a.is_some() {
                return false;
            }
            *a = Some((status, bytes));
        }
        if let Some(w) = self.waker.lock().unwrap().as_ref() {
            w.wake();
        }
        true
    }

    fn take(&self) -> Option<(u32, Vec<u8>)> {
        self.answer.lock().unwrap().take()
    }
}

/// What the closure body needs, installed by the library at init.
pub struct HostRegistry {
    pub program: Arc<Program>,
    pub handles: Arc<HandleTable>,
    pub sink: Arc<dyn HostSink>,
    sigs: Mutex<Vec<FnTy>>,
}

static REGISTRY: RwLock<Option<Arc<HostRegistry>>> = RwLock::new(None);

impl HostRegistry {
    pub fn install(program: Arc<Program>, handles: Arc<HandleTable>, sink: Arc<dyn HostSink>) {
        *REGISTRY.write().unwrap() = Some(Arc::new(Self {
            program,
            handles,
            sink,
            sigs: Mutex::new(Vec::new()),
        }));
    }

    pub fn uninstall() {
        *REGISTRY.write().unwrap() = None;
    }

    fn current() -> Option<Arc<Self>> {
        REGISTRY.read().unwrap().clone()
    }
}

/// Makes the closure for host function `host_fn` declared as `fn_ty`,
/// passed in the bytes of call `call` (the decoder calls this).
pub fn new_host_closure(
    cx: &mut Cx,
    call: u64,
    host_fn: u64,
    fn_ty: &FnTy,
) -> Result<Value, String> {
    let reg = HostRegistry::current().ok_or("library not initialized")?;
    let sig = {
        let mut sigs = reg.sigs.lock().unwrap();
        let i = sigs.iter().position(|s| s == fn_ty).unwrap_or_else(|| {
            sigs.push(fn_ty.clone());
            sigs.len() - 1
        });
        i as i64
    };
    Ok(alloc_rust_task_closure(
        cx.worker(),
        host_fn_entry,
        &[
            Value::int(host_fn as i64),
            Value::int(sig),
            Value::int(call as i64),
        ],
    ))
}

/// Reads capture `i` (after the trampoline address) of a Rust task closure.
fn capture(closure: Value, i: usize) -> Option<i64> {
    crate::engine::closure_capture_int(closure, i)
}

/// The closure body (a `RustTaskTrampolineFn`): `args[0]` is the closure,
/// `args[1..argc]` the arguments.
unsafe extern "C" fn host_fn_entry(
    worker: *mut OSWorker,
    args: *const Value,
    argc: usize,
    out: *mut Value,
) -> *mut OSWorker {
    let mut cx = Cx { worker };
    let fail = |cx: &mut Cx, msg: &str| {
        let w = cx.worker();
        w.throw_message(msg);
        cx.worker
    };
    let Some(reg) = HostRegistry::current() else {
        return fail(&mut cx, "host function called after shutdown");
    };
    // SAFETY: the closure call convention passes `argc` values.
    let all = unsafe { std::slice::from_raw_parts(args, argc) };
    let (Some(host_fn), Some(sig), Some(call)) =
        (capture(all[0], 0), capture(all[0], 1), capture(all[0], 2))
    else {
        return fail(&mut cx, "malformed host closure");
    };
    let Some(fn_ty) = reg.sigs.lock().unwrap().get(sig as usize).cloned() else {
        return fail(&mut cx, "unknown host function signature");
    };
    let enc = Encoder {
        program: &reg.program,
        handles: &reg.handles,
    };
    let mut bytes = Vec::new();
    if let Err(e) = enc.host_args(&fn_ty.params, &all[1..], &mut bytes) {
        return fail(&mut cx, &format!("cannot copy a host call argument: {e}"));
    }
    let slot = Arc::new(ReplySlot::default());
    *slot.waker.lock().unwrap() = reply_waker(&mut cx);
    if slot.waker.lock().unwrap().is_none() {
        return fail(&mut cx, "a host function needs task switching (aarch64)");
    }
    let _reply = reg
        .sink
        .post_host_call(call as u64, host_fn as u64, bytes, Arc::clone(&slot));
    let ready = || slot.answer.lock().unwrap().is_some();
    if wait_for_reply(&mut cx, &ready).is_err() {
        // Cancelled: the cancellation exception is pending on the live worker.
        return cx.worker;
    }
    let Some((status, reply)) = slot.take() else {
        return fail(&mut cx, "host reply vanished");
    };
    let inputs = Inputs {
        program: &reg.program,
        handles: &reg.handles,
        call: call as u64,
        // seam change 1 (compile-only on track C's branch; phase 2 fills it)
        at: crate::handles::Accepted::NOW,
    };
    match decode_reply(&inputs, &mut cx, &fn_ty, status, &reply) {
        // SAFETY: `out` is the closure call's result slot.
        Ok(Reply::Returned(v)) => unsafe { *out = v },
        Ok(Reply::Threw(v)) => cx.worker().set_exception(v),
        Err(e) => {
            return fail(
                &mut cx,
                &format!("host function {host_fn}: contract violation: {e}"),
            );
        }
    }
    cx.worker
}
