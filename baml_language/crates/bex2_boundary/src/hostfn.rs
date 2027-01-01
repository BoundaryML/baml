//! Host functions called from BAML, built on `bex2_embed::hostfn`'s two-phase
//! zero-Rust-frame async closure contract:
//!
//! 1. **Start phase (`host_fn_start`, sync on task stack):** encodes arguments,
//!    keeps drop-notice holds, allocates a [`bex2_embed::hostfn::Op`] backed by
//!    `HostOpState`, posts the host call via [`HostSink::post_host_call`],
//!    and returns `AsyncStart::Pending(op)`.
//! 2. **Await (zero Rust frames, `rust_depth == 0`):** the naked closure
//!    trampoline restores `rust_depth == 0` and invokes `baml_rt_async_await(op)`.
//! 3. **Poll phase (`HostOpState::poll`, on worker's 8 MiB scheduler stack):**
//!    decodes the host's reply into `*out` (or raises a thrown exception /
//!    `HostContractViolation` panic).
//! 4. **Cancel (`Drop for HostOpState`, in `SAFEPOINT_IN_NATIVE`):** abandons
//!    the [`ReplySlot`] without touching the BAML heap so any pending or late
//!    reply reports its unkept tokens/`host_fns` immediately.

use std::sync::{Arc, Mutex, RwLock};

use baml_type::TyTemplate;
use bex2_embed::{
    heap::{OSWorker, RtPanic, TypeHead, Value, Worker},
    hostfn::{
        AsyncStart, OpPoll, OpState, OpWaker, alloc_async_closure_with_signature, closure_capture,
    },
};
use bex2_scheduler::{BexTask, RustAsyncStartOutcome, Scheduler};

use crate::{
    decode::{Inputs, Reply, decode_reply},
    encode::Encoder,
    engine::Cx,
    handles::{CapturedHandles, HandleTable},
    hostvalue::{self, CallHostValues, HostValueHold, SyncDecodeTx},
    program::{FnTy, Program, Ty},
    realized_types::RealizedTypeInterner,
    scan,
};

pub const REPLY_RETURNED: u32 = 0;
pub const REPLY_THREW: u32 = 1;
pub const REPLY_HOST_ERROR: u32 = 2;
pub const REPLY_PANIC: u32 = 3;

#[derive(Clone, Debug, Default)]
pub struct Violation {
    pub message: String,
    pub violation: bool,
    pub class_name: Option<String>,
    pub language: Option<String>,
}

pub trait HostSink: Send + Sync {
    fn post_host_call(
        &self,
        call: u64,
        host_fn: u64,
        args: Vec<u8>,
        issued_handles: Vec<u64>,
        slot: Arc<ReplySlot>,
    ) -> u64;

    fn refuse_call(&self, _call: u64, _why: &Violation) -> bool {
        false
    }
}

pub struct ReplySlot {
    state: Mutex<SlotState>,
    handles: Arc<HandleTable>,
    call: u64,
    _holds: Vec<HostValueHold>,
}

#[derive(Default)]
struct SlotState {
    answer: Option<Answer>,
    abandoned: bool,
    waker: Option<OpWaker>,
}

struct Answer {
    status: u32,
    bytes: Vec<u8>,
    captured: CapturedHandles,
    found: scan::Found,
}

impl ReplySlot {
    #[cfg(test)]
    pub(crate) fn new_for_test(handles: Arc<HandleTable>, call: u64) -> Self {
        Self {
            state: Mutex::new(SlotState::default()),
            handles,
            call,
            _holds: Vec::new(),
        }
    }

    pub fn answer(&self, status: u32, bytes: Vec<u8>) -> bool {
        let found = scan::reply(status, &bytes);
        let captured = self.handles.capture(&found.handles);
        let mut st = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if st.answer.is_some() {
            return false;
        }
        if st.abandoned {
            drop(st);
            self.report(&found);
            return true;
        }
        st.answer = Some(Answer {
            status,
            bytes,
            captured,
            found,
        });
        if let Some(w) = st.waker.as_ref() {
            w.wake();
        }
        true
    }

    fn report(&self, found: &scan::Found) {
        for &t in &found.host_values {
            hostvalue::report_unkept_value(self.call, t);
        }
        for &f in &found.host_fns {
            hostvalue::report_unkept_fn(self.call, f);
        }
    }

    fn take(&self) -> Option<Answer> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .answer
            .take()
    }

    fn set_waker(&self, waker: OpWaker) {
        let mut st = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if st.answer.is_some() {
            waker.wake();
        }
        st.waker = Some(waker);
    }

    fn abandon(&self) {
        let mut st = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        st.abandoned = true;
        st.waker = None;
        if let Some(a) = st.answer.take() {
            drop(st);
            self.report(&a.found);
        }
    }
}

pub struct HostRegistry {
    pub program: Arc<Program>,
    pub handles: Arc<HandleTable>,
    pub realized_types: Arc<RealizedTypeInterner>,
    pub call_host_values: Arc<CallHostValues>,
    pub sink: Arc<dyn HostSink>,
    sigs: Mutex<Vec<FnTy>>,
}

static REGISTRY: RwLock<Option<Arc<HostRegistry>>> = RwLock::new(None);

impl HostRegistry {
    pub fn install(
        program: Arc<Program>,
        handles: Arc<HandleTable>,
        realized_types: Arc<RealizedTypeInterner>,
        call_host_values: Arc<CallHostValues>,
        sink: Arc<dyn HostSink>,
    ) {
        *REGISTRY
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::new(Self {
            program,
            handles,
            realized_types,
            call_host_values,
            sink,
            sigs: Mutex::new(Vec::new()),
        }));
    }

    pub fn uninstall() {
        *REGISTRY
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }

    fn current() -> Option<Arc<Self>> {
        REGISTRY
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

pub fn new_host_closure(
    cx: &mut Cx,
    call: u64,
    host_fn: u64,
    fn_ty: &FnTy,
    sync_tx: Option<&mut SyncDecodeTx>,
) -> Result<Value, String> {
    let reg = HostRegistry::current().ok_or("library not initialized")?;
    let sig = {
        let mut sigs = reg
            .sigs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let i = sigs.iter().position(|s| s == fn_ty).unwrap_or_else(|| {
            sigs.push(fn_ty.clone());
            sigs.len() - 1
        });
        i as i64
    };
    let (notice, tracked_notice) = hostvalue::new_host_fn_notice(cx, call, host_fn);
    if let Some(tx) = sync_tx {
        tx.track_fn(tracked_notice);
    }
    let caps = [
        Value::int(host_fn as i64),
        Value::int(sig),
        Value::int(call as i64),
        notice,
    ];
    let to_template = |ty: &Ty| -> TyTemplate<TypeHead> {
        reg.program
            .realized(ty)
            .map(TyTemplate::from)
            .unwrap_or(TyTemplate::Unknown)
    };
    let params: Vec<(String, bool, TyTemplate<TypeHead>)> = fn_ty
        .params
        .iter()
        .enumerate()
        .map(|(i, pty)| {
            let (name, is_kwarg) = match fn_ty.param_layout.get(i).and_then(Option::as_deref) {
                Some(kw) => (kw.to_string(), true),
                None => (String::new(), false),
            };
            (name, is_kwarg, to_template(pty))
        })
        .collect();
    let ret_ty = to_template(&fn_ty.ret);
    let throws_ty = to_template(&fn_ty.throws);
    let mut w = cx.embed_worker();
    Ok(alloc_async_closure_with_signature(
        &mut w,
        host_fn_start,
        &caps,
        &params,
        ret_ty,
        throws_ty,
    ))
}

pub fn tag_running_call(cx: &mut Cx, call: u64) {
    let mut w = cx.embed_worker();
    let _ = w.set_embedder_word(call);
}

fn running_call(w: &Worker<'_>) -> Option<u64> {
    let word = w.embedder_word();
    (word != 0).then_some(word)
}

fn raise_cancelled(w: &mut Worker<'_>) {
    let os = w.raw_mut();
    let sched: Option<*const Scheduler> = Scheduler::from_worker(os).map(std::ptr::from_ref);
    let exc = match sched {
        Some(s) => unsafe { &*s }.alloc_cancelled_exception(os),
        None => {
            os.throw_panic(RtPanic::UserPanic("Cancelled"));
            return;
        }
    };
    os.raise_exception(exc);
}

#[allow(clippy::needless_pass_by_value)]
fn raise_violation(reg: &HostRegistry, w: &mut Worker<'_>, call: u64, why: Violation) {
    let _ = reg.sink.refuse_call(call, &why);
    w.throw_panic(RtPanic::HostContractViolation {
        message: &why.message,
        class_name: why.class_name.as_deref(),
        language: why.language.as_deref(),
    });
}

struct HostOpState {
    reg: Arc<HostRegistry>,
    slot: Arc<ReplySlot>,
    fn_ty: FnTy,
    call: u64,
    host_fn: u64,
    completed: bool,
}

impl Drop for HostOpState {
    fn drop(&mut self) {
        if !self.completed {
            // Runs in `SAFEPOINT_IN_NATIVE` (must NOT touch BAML heap).
            self.slot.abandon();
        }
    }
}

impl OpState for HostOpState {
    fn poll(&mut self, w: &mut Worker<'_>, out: &mut Value) -> OpPoll {
        let Some(answer) = self.slot.take() else {
            return OpPoll::Wait;
        };
        self.completed = true;

        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            decode_host_answer(
                &self.reg,
                &self.slot,
                &self.fn_ty,
                self.call,
                self.host_fn,
                answer,
                w,
                out,
            )
        }));
        match res {
            Ok(poll) => poll,
            Err(_) => {
                raise_violation(
                    &self.reg,
                    w,
                    self.call,
                    Violation {
                        message: "the library failed while decoding a host function reply"
                            .to_string(),
                        ..Violation::default()
                    },
                );
                OpPoll::Threw
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn decode_host_answer(
    reg: &HostRegistry,
    slot: &ReplySlot,
    fn_ty: &FnTy,
    call: u64,
    host_fn: u64,
    answer: Answer,
    w: &mut Worker<'_>,
    out: &mut Value,
) -> OpPoll {
    let inputs = Inputs {
        program: &reg.program,
        handles: &reg.handles,
        call_host_values: &reg.call_host_values,
        call,
        captured: Some(&answer.captured),
    };
    if answer.status == REPLY_THREW && fn_ty.throws == crate::program::Ty::Never {
        slot.report(&answer.found);
        raise_violation(
            reg,
            w,
            call,
            Violation {
                message: format!(
                    "host function {host_fn}: the host threw, and the function type declares \
                     no throws"
                ),
                violation: true,
                ..Violation::default()
            },
        );
        return OpPoll::Threw;
    }

    let mut cx = Cx {
        worker: std::ptr::from_mut::<OSWorker>(w.raw_mut()),
    };
    let r =
        decode_reply(&inputs, &mut cx, fn_ty, answer.status, &answer.bytes).map_err(
            |e| match answer.status {
                REPLY_RETURNED => format!("the host's result does not fit the declared type: {e}"),
                REPLY_THREW => {
                    format!("the host's thrown value does not fit the declared type: {e}")
                }
                REPLY_PANIC => format!("the host's panic: {e}"),
                REPLY_HOST_ERROR => e,
                other => format!("the host replied with unknown status {other}"),
            },
        );

    match r {
        Ok(Reply::Returned(v)) => {
            *out = v;
            drop(answer);
            OpPoll::Done
        }
        Ok(Reply::Threw(v)) => {
            w.raise(v);
            drop(answer);
            OpPoll::Threw
        }
        Err(e) => {
            let (class_name, language) = host_error_fields(&e);
            drop(answer);
            raise_violation(
                reg,
                w,
                call,
                Violation {
                    message: format!("host function {host_fn}: {e}"),
                    violation: true,
                    class_name,
                    language,
                },
            );
            OpPoll::Threw
        }
    }
}

unsafe extern "C" fn host_fn_start(
    worker: *mut OSWorker,
    args: *const Value,
    argc: usize,
    _out: *mut Value,
) -> RustAsyncStartOutcome {
    let all: Vec<Value> = unsafe { std::slice::from_raw_parts(args, argc) }.to_vec();
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut w = Worker::new(unsafe { &mut *worker });
        start_host_call(&mut w, &all)
    }));
    match r {
        Ok(start) => start.into_outcome(),
        Err(_) => {
            let mut w = Worker::new(unsafe { &mut *worker });
            match HostRegistry::current() {
                Some(reg) => {
                    let call = all
                        .first()
                        .and_then(|c| closure_capture(*c, 2))
                        .and_then(Value::as_int)
                        .unwrap_or(0) as u64;
                    raise_violation(
                        &reg,
                        &mut w,
                        call,
                        Violation {
                            message: "the library failed while calling a host function".to_string(),
                            ..Violation::default()
                        },
                    );
                }
                None => raise_cancelled(&mut w),
            }
            AsyncStart::Threw.into_outcome()
        }
    }
}

fn start_host_call(w: &mut Worker<'_>, all: &[Value]) -> AsyncStart {
    let Some(reg) = HostRegistry::current() else {
        raise_cancelled(w);
        return AsyncStart::Threw;
    };
    let Some(&closure) = all.first() else {
        raise_cancelled(w);
        return AsyncStart::Threw;
    };
    let int = |i: usize| closure_capture(closure, i).and_then(Value::as_int);
    let (Some(host_fn), Some(sig), Some(call)) = (int(0), int(1), int(2)) else {
        raise_cancelled(w);
        return AsyncStart::Threw;
    };
    let host_fn = host_fn as u64;
    let call = running_call(w).unwrap_or(call as u64);
    let Some(fn_ty) = reg
        .sigs
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(sig as usize)
        .cloned()
    else {
        raise_cancelled(w);
        return AsyncStart::Threw;
    };

    let task = w.raw().ext.current_task.cast::<BexTask>();
    if task.is_null() {
        raise_violation(
            &reg,
            w,
            call,
            Violation {
                message: format!(
                    "host function {host_fn}: a host function needs a task (task switching)"
                ),
                ..Violation::default()
            },
        );
        return AsyncStart::Threw;
    }
    if unsafe { (*task).is_cancelled() } {
        raise_cancelled(w);
        return AsyncStart::Threw;
    }

    let mut bytes = Vec::new();
    let enc_res = {
        let mut enc = Encoder {
            worker: w.raw_mut(),
            program: &reg.program,
            handles: &reg.handles,
            realized_types: &reg.realized_types,
        };
        enc.host_args_held(&all[1..], &mut bytes)
    };
    let (mut holds, issued_handles) = match enc_res {
        Ok(encoded) => encoded,
        Err(e) => {
            raise_violation(
                &reg,
                w,
                call,
                Violation {
                    message: format!("host function {host_fn}: cannot pass its arguments: {e}"),
                    ..Violation::default()
                },
            );
            return AsyncStart::Threw;
        }
    };
    if let Some(h) = closure_capture(closure, 3).and_then(hostvalue::payload_hold) {
        holds.push(h);
    }

    let slot = Arc::new(ReplySlot {
        state: Mutex::new(SlotState::default()),
        handles: Arc::clone(&reg.handles),
        call,
        _holds: holds,
    });

    let op_state = HostOpState {
        reg: Arc::clone(&reg),
        slot: Arc::clone(&slot),
        fn_ty,
        call,
        host_fn,
        completed: false,
    };
    let (op, waker) = w.start_op(Box::new(op_state));
    slot.set_waker(waker);

    if reg
        .sink
        .post_host_call(call, host_fn, bytes, issued_handles, Arc::clone(&slot))
        == 0
    {
        unsafe { bex2_runtime::native_abi::baml_native_rt_async_drop(op.into_raw()) };
        raise_cancelled(w);
        return AsyncStart::Threw;
    }

    AsyncStart::Pending(op)
}

fn host_error_fields(msg: &str) -> (Option<String>, Option<String>) {
    let Some(rest) = msg.split("the host raised an error (").nth(1) else {
        return (None, None);
    };
    let Some(inner) = rest.split(')').next() else {
        return (None, None);
    };
    let mut parts = inner.splitn(2, ", ");
    let class = parts.next().filter(|s| !s.is_empty()).map(str::to_string);
    let lang = parts.next().filter(|s| !s.is_empty()).map(str::to_string);
    (class, lang)
}

#[cfg(test)]
mod tests {
    use super::host_error_fields;

    #[test]
    fn host_error_fields_come_from_the_message() {
        let (c, l) = host_error_fields(
            "the host raised an error (ValueError, python), and the function type's throws",
        );
        assert_eq!(c.as_deref(), Some("ValueError"));
        assert_eq!(l.as_deref(), Some("python"));
        assert_eq!(host_error_fields("other"), (None, None));
    }
}
