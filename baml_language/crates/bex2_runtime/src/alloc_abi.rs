//! Cross-platform C-ABI allocation, Stop-The-World GC, and safepoint/overflow
//! entrypoints exported to Cranelift-compiled BAML code.

use bex2_heap::OSWorker;
use bex2_heap_types::{
    object::{
        ClassObject, ExternalStringObject, OSWorkerHeader, StringObject, StringSliceObject,
        TypeObject,
    },
    value::{Value, tag},
};

/// Slow-path raw bump allocation called from Cranelift-compiled code when the
/// worker's private `AllocationBuffer` is exhausted.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc(worker: *mut OSWorker, size: usize) -> *mut u8 {
    unsafe { (*worker).alloc_raw(size) }
}

/// Allocates a class instance initialized to `null` slots.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc_instance(
    worker: *mut OSWorker,
    class: *const ClassObject,
    out: *mut Value,
) {
    let val = unsafe { (*worker).alloc_instance(class) };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Allocates a string (`StringObject` if `< 4 KiB`, `ExternalStringObject` if `>= 4 KiB`)
/// from a UTF-8 `(ptr, len)` byte slice.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc_string(
    worker: *mut OSWorker,
    ptr: *const u8,
    len: usize,
    out: *mut Value,
) {
    let bytes = if len == 0 || ptr.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(ptr, len) }
    };
    let s = std::str::from_utf8(bytes).unwrap_or("");
    let val = unsafe { (*worker).alloc_string(s) };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Allocates a substring slice referencing `parent` (flattening external strings cleanly).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc_string_slice(
    worker: *mut OSWorker,
    parent_hdr: usize,
    parent_pay: usize,
    byte_offset: usize,
    byte_len: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let parent = Value::from_parts(parent_hdr, parent_pay);
    let val = match parent.type_id() {
        tag::STRING => {
            let p = parent.as_ptr_unchecked().cast::<StringObject>();
            unsafe { w.alloc_string_slice(p, byte_offset, byte_len) }
        }
        tag::STRING_SLICE => {
            let s = parent.as_ptr_unchecked().cast::<StringSliceObject>();
            let root_parent = unsafe { (*s).parent };
            let root_off = unsafe { (*s).byte_offset.saturating_add(byte_offset) };
            unsafe { w.alloc_string_slice(root_parent, root_off, byte_len) }
        }
        tag::EXTERNAL_STRING => {
            let mark = w.root_mark();
            let r_parent = w.push_root(parent);
            let ext = parent.as_ptr_unchecked().cast::<ExternalStringObject>();
            let total_len = unsafe { (*ext).byte_len };
            let data_ptr = unsafe { (*ext).data_ptr };
            let start = byte_offset.min(total_len);
            let end = start.saturating_add(byte_len).min(total_len);
            let res = if start >= end || data_ptr.is_null() {
                w.alloc_string("")
            } else {
                // `parent` is rooted in `r_parent`, keeping its non-moving off-heap
                // `Arc<[u8]>` backing alive if `w.alloc_string` triggers GC.
                let bytes = unsafe { std::slice::from_raw_parts(data_ptr.add(start), end - start) };
                let s = std::str::from_utf8(bytes).unwrap_or("");
                w.alloc_string(s)
            };
            let _ = r_parent;
            w.pop_roots_to(mark);
            res
        }
        _ => w.alloc_string(""),
    };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Allocates an empty `ArrayObject` with initial capacity `cap`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc_array(
    worker: *mut OSWorker,
    cap: usize,
    elem_ty: *const TypeObject,
    out: *mut Value,
) {
    let val = unsafe { (*worker).alloc_array(cap, elem_ty) };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Allocates an empty `MapObject` with initial capacity `cap`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc_map(
    worker: *mut OSWorker,
    cap: usize,
    key_ty: *const TypeObject,
    val_ty: *const TypeObject,
    out: *mut Value,
) {
    let val = unsafe { (*worker).alloc_map(cap, key_ty, val_ty) };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Allocates a `TupleObject` from an array of `len` values.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc_tuple(
    worker: *mut OSWorker,
    elems: *const Value,
    len: usize,
    out: *mut Value,
) {
    let slice = if len == 0 || elems.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(elems, len) }
    };
    let val = unsafe { (*worker).alloc_tuple(slice) };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Allocates a `ClosureObject` from `capture_count` captured values.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc_closure(
    worker: *mut OSWorker,
    fn_ptr: *const u8,
    frame_ptr: *const u8,
    layout_id: u32,
    captures: *const Value,
    capture_count: usize,
    out: *mut Value,
) {
    let slice = if capture_count == 0 || captures.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(captures, capture_count) }
    };
    let val = unsafe { (*worker).alloc_closure(fn_ptr, frame_ptr, layout_id, slice) };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Allocates a `CellObject` holding `initial`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc_cell(
    worker: *mut OSWorker,
    initial_hdr: usize,
    initial_pay: usize,
    out: *mut Value,
) {
    let val = unsafe { (*worker).alloc_cell(Value::from_parts(initial_hdr, initial_pay)) };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Allocates a `BoundMethodObject` binding `receiver`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc_bound_method(
    worker: *mut OSWorker,
    fn_ptr: *const u8,
    layout_id: u32,
    receiver_hdr: usize,
    receiver_pay: usize,
    out: *mut Value,
) {
    let val = unsafe {
        (*worker).alloc_bound_method(
            fn_ptr,
            layout_id,
            Value::from_parts(receiver_hdr, receiver_pay),
        )
    };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Explicitly triggers a Stop-The-World Cheney garbage-collection cycle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_collect(worker: *mut OSWorker) {
    unsafe { (*worker).collect(0) };
}

/// Cold slow-path handler invoked from compiled function prologues (`fp < worker.stack_limit`).
///
/// 1. If a Stop-The-World GC has been requested (`stw_requested`), enters the
///    STW safepoint and blocks until GC finishes and restores `stack_limit`.
/// 2. Otherwise, if a real task stack limit is configured (`saved_stack_limit != 0`)
///    and the current stack pointer has crossed below it, throws a `StackOverflow` panic.
/// 3. Otherwise (spurious trap raced with STW completion), restores `stack_limit`
///    via Dekker `SeqCst` ordering (`set_task_stack_limit`) so an in-flight STW
///    poison is never clobbered.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_safepoint_or_overflow(worker_header: *mut OSWorkerHeader) {
    // `OSWorkerHeader` is guaranteed at offset 0 of `OSWorker`.
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };

    if worker.runtime.safepoint.is_stw_requested() {
        worker.poll_safepoint();
        return;
    }

    let task_limit = worker.saved_stack_limit as usize;
    if task_limit != 0 {
        let stack_probe: usize = 0;
        let current_sp = (&raw const stack_probe) as usize;
        if current_sp < task_limit {
            let msg = b"StackOverflow: call stack limit exceeded";
            unsafe {
                crate::ops::baml_rt_panic(worker, msg.as_ptr(), msg.len());
            }
            return;
        }
    }

    worker.set_task_stack_limit(worker.saved_stack_limit);
}

/// Cold slow-path handler invoked from compiled loop backedge safepoint polls
/// (`(worker.stack_limit as isize) < 0`).
///
/// Unlike [`baml_rt_safepoint_or_overflow`], this helper NEVER checks stack depth
/// or throws `StackOverflow`: it enters an active Stop-The-World safepoint if
/// requested and restores `stack_limit` via Dekker `SeqCst` ordering so an
/// in-flight STW poison is never lost.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_safepoint_poll(worker_header: *mut OSWorkerHeader) {
    // `OSWorkerHeader` is guaranteed at offset 0 of `OSWorker`.
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };

    if worker.runtime.safepoint.is_stw_requested() {
        worker.poll_safepoint();
    }

    worker.set_task_stack_limit(worker.saved_stack_limit);
}
