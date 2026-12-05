//! Host functions called from BAML.
//!
//! A host function passed as an argument becomes an ordinary BAML closure:
//! its trampoline is [`host_fn_entry`] (here, in the library) and its captures
//! are the host function id, an owned object whose drop notice tells the host
//! the closure was freed (`HostFnDropped`, with the id of the call that
//! created it), and the declared signature. Compiled code calls it like any closure (indirect call,
//! `args[0]` = the closure), so neither the compiler nor the collector needs
//! to know about host functions. (`HOST_CLOSURE` objects stay unused.)
//!
//! When BAML calls it:
//! 1. [`host_fn_entry`] records the compiled caller's frame in the current
//!    anchor segment (as compiled trampolines do), so a collection while the
//!    task waits still walks the caller's frames, and pushes a sentinel
//!    segment so it never walks the Rust frames below;
//! 2. [`host_fn_body`] encodes the arguments (self-describing, no heap
//!    allocation), registers a reply slot, posts a `HostCall` for the call
//!    the task is running (to its thread in `call_sync`, or the event queue),
//!    and parks the task with the I/O wait (`task_io_wait`) until the reply
//!    sets the result and wakes it from any thread; a cancellation ends the
//!    wait with `Cancelled`;
//! 3. the result is built on the (possibly different) live worker against
//!    the declared result type, or thrown after a check against the declared
//!    throws type; the entry sets `x21` to the live worker, which is the
//!    indirect-call convention when a task moves between workers.
//!
//! A host error (reply status 2) becomes a `baml.errors.HostCallable` the
//! library builds from the host's fields, thrown where the declared throws
//! type accepts that class.
//!
//! A reply the library cannot accept (a result or thrown value of the wrong
//! type, a throw or host error the throws type does not take, bytes that do
//! not parse) is never thrown into compiled code: a catch-all arm would read
//! it as the declared throws type. The running call ends instead, on the path
//! a cancel takes, with status Panicked and a
//! `baml.panics.HostContractViolation` naming the host function (a contract
//! violation). Failures of the library's own (an argument it cannot copy)
//! end it the same way with status Refused.
//!
//! No host thread touches a BAML value: the host only ever sees bytes.

use std::{
    ffi::c_void,
    sync::{Arc, atomic::Ordering},
};

use bex2_heap::OSWorker;
use bex2_heap_types::{
    exports::FnSig,
    object::{ClosureObject, TypeKind},
    value::{Value, atomic_load_value_relaxed},
};
use bex2_scheduler::{BexTask, task_io_wait};

use crate::{
    deadline::Refusal,
    decode::{HostCtx, decode_host_error, decode_panic_reply, decode_result_value},
    encode::Encoder,
    format::Writer,
    library::{EventSink, Library, active_library},
};

/// Status of a host reply: the function returned (bytes = one self-describing value).
pub const REPLY_RETURNED: u32 = 0;
/// Status of a host reply: the function threw (bytes = one self-describing value, thrown in BAML).
pub const REPLY_THREW: u32 = 1;
/// Status of a host reply: the host raised an exception of its own (bytes = a
/// `baml.errors.HostCallable` in the typed form, thrown in BAML).
pub const REPLY_HOST_ERROR: u32 = 2;
/// Status of a host reply: the host function panicked (bytes = one
/// self-describing value: a string or a `baml.panics` instance, raised in
/// BAML as a panic whatever the throws type).
pub const REPLY_PANIC: u32 = 3;

/// Creates the closure for host function `host_fn`, made by call `call`.
pub fn new_host_closure(
    worker: &mut OSWorker,
    sink: &Arc<EventSink>,
    host_fn: u64,
    call: u64,
    sig: *const FnSig,
) -> Value {
    // Its drop notice is a pin: a host call to this function holds another
    // until the host has it, so `HOST_FN_DROPPED` comes after every host call
    // that names the id (see `hostvalue`).
    let notice = crate::hostvalue::host_fn_pin(sink, host_fn, call);
    let owned = worker.alloc_owned(notice, Some(crate::hostvalue::drop_pin));
    // `alloc_closure` roots its captures across its own allocation.
    worker.alloc_closure(
        (host_fn_entry as *const ()).cast::<u8>(),
        std::ptr::null(),
        0,
        &[
            Value::int(host_fn.cast_signed()),
            owned,
            // The exact signature, checked when the closure was made: static
            // `.rodata`, so its address never moves (stored as an int).
            Value::int((sig as usize as u64).cast_signed()),
        ],
    )
}

/// The trampoline address of host closures (to recognise them).
pub fn is_host_closure_entry(fn_ptr: *const u8) -> bool {
    std::ptr::eq(fn_ptr, (host_fn_entry as *const ()).cast::<u8>())
}

/// `x0` worker, `x1` args, `x2` argc, `x3` out (the trampoline convention).
#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
unsafe extern "C" fn host_fn_entry(
    _worker: *mut c_void,
    _args: *const Value,
    _argc: usize,
    _out: *mut Value,
) {
    use bex2_heap_types::layout::{
        ANCHOR_SEGMENT_FP_OFFSET, ANCHOR_SEGMENT_PC_OFFSET, ANCHOR_SEGMENT_SP_OFFSET,
        OS_WORKER_ANCHOR_HEAD_OFFSET,
    };
    core::arch::naked_asm!(
        "sub sp, sp, #80",
        "stp x29, x30, [sp, #0]",
        "mov x29, sp",
        "str x19, [sp, #64]",
        "mov x19, xzr",
        // If the current segment has no caller frame yet, record ours: the
        // compiled caller's sp (our entry sp), return address and frame pointer.
        "ldr x9, [x0, #{HEAD}]",
        "cbz x9, 2f",
        "ldr x10, [x9, #{AFP}]",
        "cbnz x10, 2f",
        "add x10, x29, #80",
        "str x10, [x9, #{ASP}]",
        "ldr x10, [x29, #8]",
        "str x10, [x9, #{APC}]",
        "ldr x10, [x29, #0]",
        "str x10, [x9, #{AFP}]",
        "mov x19, x9",
        "2:",
        // Push a sentinel segment (stop_fp = our frame) so walks stop before Rust frames.
        "ldr x9, [x0, #{HEAD}]",
        "str x9, [sp, #16]",
        "str x29, [sp, #24]",
        "stp xzr, xzr, [sp, #32]",
        "str xzr, [sp, #48]",
        "add x9, sp, #16",
        "str x9, [x0, #{HEAD}]",
        "bl {body}",
        // The body returns the live worker: the task may have moved.
        "mov x21, x0",
        "ldr x9, [sp, #16]",
        "str x9, [x21, #{HEAD}]",
        "cbz x19, 3f",
        "str xzr, [x19, #{ASP}]",
        "str xzr, [x19, #{APC}]",
        "str xzr, [x19, #{AFP}]",
        "3:",
        "ldr x19, [sp, #64]",
        "ldp x29, x30, [sp, #0]",
        "add sp, sp, #80",
        "ret",
        HEAD = const OS_WORKER_ANCHOR_HEAD_OFFSET,
        ASP = const ANCHOR_SEGMENT_SP_OFFSET,
        APC = const ANCHOR_SEGMENT_PC_OFFSET,
        AFP = const ANCHOR_SEGMENT_FP_OFFSET,
        body = sym host_fn_body,
    );
}

/// Without task switching a host function cannot wait for its reply.
#[cfg(not(target_arch = "aarch64"))]
unsafe extern "C" fn host_fn_entry(
    worker: *mut c_void,
    _args: *const Value,
    _argc: usize,
    _out: *mut Value,
) {
    // Unreachable: the decoder refuses host functions on such targets. Never
    // a plain message, which a catch-all arm would misread.
    // SAFETY: `worker` is the calling task's worker.
    unsafe { raise_cancelled(None, worker.cast::<OSWorker>()) };
}

/// Ends the host-function call with a `Cancelled` panic on `worker` (what a
/// cancelled wait raises) and returns the worker. A catch-all arm skips
/// panics, so compiled code never reads it as its declared throws type.
///
/// # Safety
/// `worker` is the live, running worker.
unsafe fn raise_cancelled(lib: Option<&Library>, worker: *mut OSWorker) -> *mut OSWorker {
    // SAFETY: caller contract.
    let w = unsafe { &mut *worker };
    let exc = match lib {
        Some(lib) => lib.alloc_cancelled(w),
        None => {
            // The scheduler's fallback form: a panic-marked "Cancelled" string.
            let v = w.alloc_string("Cancelled");
            if let Some(p) = v.as_ptr() {
                let hdr = p.cast::<bex2_heap_types::value::ObjectHeader>();
                // SAFETY: a freshly allocated string object starting with its header.
                unsafe { *hdr = (*hdr).with_panic() };
            }
            v
        }
    };
    w.set_exception(exc);
    worker
}

/// The library cannot make this host call: ends the running call as Refused
/// with `why` (see the module doc) and raises `Cancelled` in this task.
/// Returns the worker.
///
/// # Safety
/// `worker` is the live worker running `task`.
#[cfg(target_arch = "aarch64")]
unsafe fn refuse(
    lib: &Library,
    worker: *mut OSWorker,
    task: *mut BexTask,
    host_fn: u64,
    why: &str,
) -> *mut OSWorker {
    let why = Refusal {
        message: format!("host function {host_fn}: {why}"),
        ..Refusal::default()
    };
    lib.refuse_running_call(task, why);
    // SAFETY: forwarded contract.
    unsafe { raise_cancelled(Some(lib), worker) }
}

/// The host's reply breaks the function type (a contract violation): ends
/// the running call as Panicked with `baml.panics.HostContractViolation`
/// (see the module doc) and raises `Cancelled` in this task. Returns the worker.
///
/// # Safety
/// `worker` is the live worker running `task`.
#[cfg(target_arch = "aarch64")]
unsafe fn violation(
    lib: &Library,
    worker: *mut OSWorker,
    task: *mut BexTask,
    host_fn: u64,
    why: &str,
    class_name: Option<String>,
    language: Option<String>,
) -> *mut OSWorker {
    let why = Refusal {
        message: format!("host function {host_fn}: {why}"),
        violation: true,
        class_name,
        language,
    };
    lib.refuse_running_call(task, why);
    // SAFETY: forwarded contract.
    unsafe { raise_cancelled(Some(lib), worker) }
}

/// The body of a host-function call. Returns the live worker.
#[cfg(target_arch = "aarch64")]
unsafe extern "C" fn host_fn_body(
    worker: *mut OSWorker,
    args: *const Value,
    argc: usize,
    out: *mut Value,
) -> *mut OSWorker {
    let Some(lib) = active_library() else {
        // Shutting down: nobody hears about this call any more.
        // SAFETY: the calling worker.
        return unsafe { raise_cancelled(None, worker) };
    };
    // SAFETY: compiled code calls this from a running task.
    let task = unsafe { (*worker).header.current_task.cast::<BexTask>() };
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: called by compiled code with its live worker and argument array.
        unsafe { call_host(lib, worker, args, argc, out) }
    }));
    match outcome {
        Ok(w) => w,
        // A panic after the task parked: it may have moved to another worker,
        // the one the scheduler records as running it.
        // SAFETY: the task is running (this code runs inside it), so its
        // current worker is the live one.
        Err(_) => unsafe {
            let live = (*task).current_worker.cast::<OSWorker>();
            let live = if live.is_null() { worker } else { live };
            refuse(
                lib,
                live,
                task,
                0,
                "the library failed while calling a host function",
            )
        },
    }
}

#[cfg(target_arch = "aarch64")]
unsafe fn call_host(
    lib: &'static Library,
    worker: *mut OSWorker,
    args: *const Value,
    argc: usize,
    out: *mut Value,
) -> *mut OSWorker {
    // SAFETY: a task is running on this worker.
    let task = unsafe { (*worker).header.current_task.cast::<BexTask>() };
    if argc == 0 || args.is_null() {
        // SAFETY: the calling worker.
        return unsafe { refuse(lib, worker, task, 0, "called without its closure") };
    }
    // SAFETY: `args[0]` is the closure (indirect-call convention); its captures
    // are the ones `new_host_closure` wrote.
    let (host_fn, sig, fn_pin) = unsafe {
        let clo = (*args).as_ptr_unchecked().cast::<ClosureObject>();
        let caps = ClosureObject::captures_ptr(clo);
        let id = atomic_load_value_relaxed(caps).as_int().unwrap_or(0);
        let sig = atomic_load_value_relaxed(caps.add(2)).as_int().unwrap_or(0);
        // The closure's drop notice, pinned by the host call below.
        let pin = crate::hostvalue::owned_pin(atomic_load_value_relaxed(caps.add(1)));
        (
            id.cast_unsigned(),
            sig.cast_unsigned() as usize as *const FnSig,
            pin,
        )
    };
    // SAFETY: `new_host_closure` only stores a checked, static signature.
    let sig = unsafe { &*sig };
    if argc - 1 != sig.param_count {
        // SAFETY: the calling worker.
        return unsafe {
            refuse(
                lib,
                worker,
                task,
                host_fn,
                "called with the wrong number of arguments",
            )
        };
    }
    // 1. The arguments, self-describing (`u32` count, then values). Encoding
    //    reads the heap and never allocates on it.
    let (bytes, pins) = {
        // SAFETY: the running task's worker.
        let w = unsafe { &mut *worker };
        let mut enc = Encoder::new(&lib.program, lib.handles(), w);
        let _ = enc.out.put_count(argc - 1);
        let mut failed = None;
        for i in 1..argc {
            // SAFETY: `args[0..argc]` are live values in the caller's frame.
            // Against the declared parameter type: a union parameter names
            // its member (tag 16), as a host names one to the library.
            let ty = crate::program::sig_params(sig)
                .get(i - 1)
                .copied()
                .unwrap_or(std::ptr::null());
            if let Err(e) = unsafe { enc.encode_dynamic_as(*args.add(i), ty, 0) } {
                failed = Some(format!("argument {}: {e}", i - 1));
                break;
            }
        }
        if let Some(why) = failed {
            enc.roll_back();
            // SAFETY: the calling worker.
            return unsafe {
                refuse(
                    lib,
                    worker,
                    task,
                    host_fn,
                    &format!("cannot pass its arguments: {why}"),
                )
            };
        }
        let mut pins = std::mem::take(&mut enc.pins);
        // The host call names the host function: its `HOST_FN_DROPPED` waits
        // until the host has the call.
        pins.extend(fn_pin);
        (enc.out, pins)
    };
    // 2. Register and post the call for the call this task is running (its
    //    call tag), not the one that made the closure.
    // SAFETY: the running task's slot.
    let (generation, call) = unsafe { ((*task).generation(Ordering::Acquire), (*task).call_tag) };
    // A cancelled or refused task never reaches the host again (under
    // `catch_all_panics` in a loop it would otherwise post host calls without
    // end): it gets `Cancelled` here, as at its next wait. A shielded task
    // (cleanup code) still may, unless its call was refused.
    // SAFETY: the running task's slot.
    let (cancelled, shielded) = unsafe { ((*task).is_cancelled(), (*task).shielded_depth > 0) };
    if cancelled && (!shielded || lib.call_refused(call)) {
        // SAFETY: the calling worker.
        return unsafe { raise_cancelled(Some(lib), worker) };
    }
    let slot = lib.post_host_call(
        task,
        generation,
        call,
        host_fn,
        bytes,
        pins,
        (sig.ret, sig.throws),
    );
    crate::library::debug_delay(crate::library::DebugPoint::Post);
    // 3. Wait. The reply stores the result and wakes us under the slot's lock,
    //    so a wake never outlives the wait it is for. The flag is cleared
    //    before every check: a wake that is not for this wait (none should
    //    come) only makes the task check and park again.
    let mut w = worker;
    let (status, data, pins) = loop {
        // SAFETY: only this task and its waker touch the flag.
        unsafe { (*task).io_notified.store(false, Ordering::SeqCst) };
        if let Some(r) = slot.take_result() {
            break r;
        }
        // SAFETY: inside a running task, with no BAML value held across the park.
        w = unsafe { task_io_wait(w, false) };
        // SAFETY: the live worker.
        if unsafe { (*w).header.has_exception } != 0 {
            // Cancelled while waiting (or the deadline passed): the exception
            // propagates. The reply stays known to a sync call's thread, so
            // its `reply_sync` still collects the call's end.
            lib.abandon_reply(&slot);
            return w;
        }
    };
    // The handles the host named in the reply stay pinned until the value is
    // built and stored (the guard unpins as this function returns).
    let at = pins.at;
    let _pins = PinGuard(lib.handles(), pins);
    // 4. Check and build the answer on the live worker; store or throw it
    //    before anything else allocates. Host values in it report to the
    //    running call.
    let ctx = HostCtx {
        sink: lib.events_sink(),
        call,
        at,
    };
    let ty = match status {
        REPLY_RETURNED => sig.ret,
        // A thrown value is checked against the declared throws type: compiled
        // code reads a caught value as that type without a check.
        // SAFETY: a non-null throws type is a static type object.
        REPLY_THREW
            if !sig.throws.is_null() && unsafe { (*sig.throws).kind } != TypeKind::Never =>
        {
            sig.throws
        }
        REPLY_THREW => {
            // Accepted bytes never decoded: their tokens are reported.
            let found = crate::scan::reply_tokens(&lib.program, status, sig.throws, &data);
            for t in found.tokens {
                crate::hostvalue::report_unkept(&ctx.sink, t, call);
            }
            for id in found.fns {
                crate::hostvalue::report_unkept_fn(&ctx.sink, id, call);
            }
            // SAFETY: the live worker of the running task.
            return unsafe {
                violation(
                    lib,
                    w,
                    task,
                    host_fn,
                    "the host threw, and the function type declares no throws",
                    None,
                    None,
                )
            };
        }
        REPLY_PANIC => {
            // SAFETY: the live worker of the running task.
            let lw = unsafe { &mut *w };
            return match decode_panic_reply(&lib.program, lib.handles(), &ctx, lw, &data) {
                // Marked as a panic: catch-all arms skip it, as compiled code
                // expects of any panic; it never stands for the throws type.
                Ok(v) => {
                    lw.set_exception(v);
                    w
                }
                // SAFETY: as above.
                Err(e) => unsafe {
                    violation(
                        lib,
                        w,
                        task,
                        host_fn,
                        &format!("the host's panic: {e}"),
                        None,
                        None,
                    )
                },
            };
        }
        REPLY_HOST_ERROR => {
            // SAFETY: the live worker of the running task.
            let lw = unsafe { &mut *w };
            return match decode_host_error(&lib.program, lib.handles(), &ctx, lw, &data, sig.throws)
            {
                Ok(v) => {
                    lw.set_exception(v);
                    w
                }
                // SAFETY: as above.
                Err(r) => unsafe {
                    violation(lib, w, task, host_fn, &r.why, r.class_name, r.language)
                },
            };
        }
        _ => {
            // SAFETY: as above.
            return unsafe {
                violation(
                    lib,
                    w,
                    task,
                    host_fn,
                    &format!("the host replied with unknown status {status}"),
                    None,
                    None,
                )
            };
        }
    };
    // SAFETY: the live worker of the running task.
    let lw = unsafe { &mut *w };
    match decode_result_value(&lib.program, lib.handles(), &ctx, lw, &data, ty) {
        Ok(v) if status == REPLY_RETURNED => {
            // SAFETY: `out` is the caller's result slot; nothing allocated since `v` was built.
            unsafe { *out = v };
        }
        Ok(v) => lw.set_exception(v),
        Err(e) => {
            let what = if status == REPLY_RETURNED {
                "result"
            } else {
                "thrown value"
            };
            // SAFETY: as above.
            return unsafe {
                violation(
                    lib,
                    w,
                    task,
                    host_fn,
                    &format!("the host's {what} does not fit the declared type: {e}"),
                    None,
                    None,
                )
            };
        }
    }
    w
}

/// Gives back the pins of a host reply's handles when dropped.
#[cfg(target_arch = "aarch64")]
struct PinGuard<'a>(&'a crate::handles::HandleTable, crate::handles::Pinned);

#[cfg(target_arch = "aarch64")]
impl Drop for PinGuard<'_> {
    fn drop(&mut self) {
        self.0.unpin(&self.1);
    }
}
