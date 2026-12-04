//! Host functions called from BAML.
//!
//! A host function passed as an argument becomes an ordinary BAML closure:
//! its trampoline is [`host_fn_entry`] (here, in the library) and its captures
//! are the host function id, the id of the call that created it, and an owned
//! object whose drop notice tells the host the closure was freed
//! (`HostFnDropped`). Compiled code calls it like any closure (indirect call,
//! `args[0]` = the closure), so neither the compiler nor the collector needs
//! to know about host functions. (`HOST_CLOSURE` objects stay unused.)
//!
//! When BAML calls it:
//! 1. [`host_fn_entry`] records the compiled caller's frame in the current
//!    anchor segment (as compiled trampolines do), so a collection while the
//!    task waits still walks the caller's frames, and pushes a sentinel
//!    segment so it never walks the Rust frames below;
//! 2. [`host_fn_body`] encodes the arguments (self-describing, no heap
//!    allocation), registers a reply slot, posts a `HostCall` (to a thread
//!    blocked in `call_sync`, or the event queue), and parks the task with the
//!    I/O wait (`task_io_wait`) until `host_reply` sets the result and wakes
//!    it from any thread; a cancellation ends the wait with `Cancelled`;
//! 3. the result is built on the (possibly different) live worker and
//!    returned, or thrown; the entry sets `x21` to the live worker, which is
//!    the indirect-call convention when a task moves between workers.
//!
//! No host thread touches a BAML value: the host only ever sees bytes.

use std::{
    ffi::c_void,
    sync::{Arc, Weak},
};

use bex2_heap::OSWorker;
use bex2_heap_types::{
    exports::FnSig,
    object::ClosureObject,
    value::{Value, atomic_load_value_relaxed},
};
use bex2_scheduler::{BexTask, task_io_wait};

use crate::{
    decode::decode_result_value,
    encode::Encoder,
    format::Writer,
    library::{
        EVENT_HOST_FN_DROPPED, Event, EventSink, HostCallMsg, Library, Status, active_library,
    },
};

/// Status of a host reply: the function returned (bytes = one self-describing value).
pub const REPLY_RETURNED: u32 = 0;
/// Status of a host reply: the function threw (bytes = one self-describing value, thrown in BAML).
pub const REPLY_THREW: u32 = 1;

/// Creates the closure for host function `host_fn`, owned by call `call`.
pub fn new_host_closure(
    worker: &mut OSWorker,
    sink: &Arc<EventSink>,
    host_fn: u64,
    call: u64,
    sig: *const FnSig,
) -> Value {
    let notice = Box::into_raw(Box::new(DropNotice {
        sink: Arc::downgrade(sink),
        host_fn,
    }));
    let owned = worker.alloc_owned(notice.cast::<c_void>(), Some(drop_notice));
    // `alloc_closure` roots its captures across its own allocation.
    worker.alloc_closure(
        (host_fn_entry as *const ()).cast::<u8>(),
        std::ptr::null(),
        0,
        &[
            Value::int(host_fn.cast_signed()),
            Value::int(call.cast_signed()),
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

struct DropNotice {
    sink: Weak<EventSink>,
    host_fn: u64,
}

/// Runs after the collection that found the closure's owned capture
/// unreachable (or at shutdown), outside the stop-the-world pause.
unsafe extern "C" fn drop_notice(data: *mut c_void) {
    if data.is_null() {
        return;
    }
    // SAFETY: `data` is the `Box<DropNotice>` made in `new_host_closure`, dropped once.
    let notice = unsafe { Box::from_raw(data.cast::<DropNotice>()) };
    if let Some(sink) = notice.sink.upgrade() {
        sink.push(Event {
            call: 0,
            kind: EVENT_HOST_FN_DROPPED,
            status: Status::Returned,
            bytes: Vec::new(),
            reply: 0,
            host_fn: notice.host_fn,
        });
    }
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
    // SAFETY: `worker` is the calling task's worker.
    let w = unsafe { &mut *worker.cast::<OSWorker>() };
    w.throw_message("host functions need task switching, which this platform lacks");
}

/// Throws `msg` as a BAML exception on `worker` and returns it.
///
/// # Safety
/// `worker` is the live, running worker.
unsafe fn throw(worker: *mut OSWorker, msg: &str) -> *mut OSWorker {
    // SAFETY: caller contract.
    unsafe { (*worker).throw_message(msg) };
    worker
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
        // SAFETY: the calling worker.
        return unsafe { throw(worker, "the library is shut down") };
    };
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: called by compiled code with its live worker and argument array.
        unsafe { call_host(lib, worker, args, argc, out) }
    }));
    match outcome {
        Ok(w) => w,
        // SAFETY: the worker the call started on is still registered; after a
        // panic before any park it is still the live one.
        Err(_) => unsafe { throw(worker, "the library failed while calling a host function") },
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
    if argc == 0 || args.is_null() {
        // SAFETY: the calling worker.
        return unsafe { throw(worker, "host function called without its closure") };
    }
    // SAFETY: `args[0]` is the closure (indirect-call convention); its captures
    // are the ones `new_host_closure` wrote.
    let (host_fn, call, sig) = unsafe {
        let clo = (*args).as_ptr_unchecked().cast::<ClosureObject>();
        let caps = ClosureObject::captures_ptr(clo);
        let id = atomic_load_value_relaxed(caps).as_int().unwrap_or(0);
        let call = atomic_load_value_relaxed(caps.add(1)).as_int().unwrap_or(0);
        let sig = atomic_load_value_relaxed(caps.add(3)).as_int().unwrap_or(0);
        (
            id.cast_unsigned(),
            call.cast_unsigned(),
            sig.cast_unsigned() as usize as *const FnSig,
        )
    };
    // SAFETY: `new_host_closure` only stores a checked, static signature.
    let sig = unsafe { &*sig };
    if argc - 1 != sig.param_count {
        // SAFETY: the calling worker.
        return unsafe {
            throw(
                worker,
                "host function called with the wrong number of arguments",
            )
        };
    }
    // 1. The arguments, self-describing (`u32` count, then values). Encoding
    //    reads the heap and never allocates on it.
    let bytes = {
        // SAFETY: the running task's worker.
        let w = unsafe { &mut *worker };
        let mut enc = Encoder::new(&lib.program, lib.handles(), w);
        let _ = enc.out.put_count(argc - 1);
        let mut failed = None;
        for i in 1..argc {
            // SAFETY: `args[0..argc]` are live values in the caller's frame.
            if let Err(e) = unsafe { enc.encode_dynamic(*args.add(i), 0) } {
                failed = Some(format!("argument {}: {e}", i - 1));
                break;
            }
        }
        if let Some(why) = failed {
            enc.roll_back();
            // SAFETY: the calling worker.
            return unsafe { throw(worker, &format!("cannot pass to the host function: {why}")) };
        }
        enc.out
    };
    // 2. Register, clear the I/O flag, post the call.
    // SAFETY: a task is running on this worker.
    let task = unsafe { (*worker).header.current_task.cast::<BexTask>() };
    // SAFETY: the running task's slot.
    let generation = unsafe { (*task).generation(std::sync::atomic::Ordering::Acquire) };
    let (reply, slot) = lib.register_reply(task, generation, call);
    // SAFETY: as above; only this task and `host_reply` touch the flag.
    unsafe {
        (*task)
            .io_notified
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }
    lib.deliver_host_call(
        call,
        HostCallMsg {
            reply,
            host_fn,
            args: bytes,
        },
    );
    // 3. Wait. `host_reply` stores the result, then sets the flag and wakes us.
    let mut w = worker;
    let (status, data) = loop {
        if let Some(r) = slot.take_result() {
            break r;
        }
        // SAFETY: inside a running task, with no BAML value held across the park.
        w = unsafe { task_io_wait(w, false) };
        // SAFETY: the live worker.
        if unsafe { (*w).header.has_exception } != 0 {
            // Cancelled while waiting: forget the reply; the exception propagates.
            lib.forget_reply(reply);
            return w;
        }
    };
    // 4. Build the answer on the live worker; store or throw it before anything else allocates.
    // SAFETY: the live worker of the running task.
    let lw = unsafe { &mut *w };
    // A returned value is checked against the declared return type; a thrown
    // one has no declared type the caller assumes (it is caught dynamically).
    let ty = match status {
        REPLY_RETURNED => sig.ret,
        REPLY_THREW => std::ptr::null(),
        _ => {
            lw.throw_message(&format!("the host replied with unknown status {status}"));
            return w;
        }
    };
    match decode_result_value(&lib.program, lib.handles(), lw, &data, ty) {
        Ok(v) if status == REPLY_RETURNED => {
            // SAFETY: `out` is the caller's result slot; nothing allocated since `v` was built.
            unsafe { *out = v };
        }
        Ok(v) => lw.set_exception(v),
        Err(e) => lw.throw_message(&format!("the host's reply cannot be read: {e}")),
    }
    w
}
