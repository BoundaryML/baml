//! Cross-platform C-ABI allocation, Stop-The-World GC, and safepoint/overflow
//! entrypoints exported to Cranelift-compiled BAML code.

use std::ptr::NonNull;

#[cfg(not(stackless))]
use bex2_abi::RtPanic;
use bex2_abi::{
    OSWorker, OSWorkerHeader, small_string_as_str, value_as_raw_ptr, value_from_parts, value_layout,
};
use bex2_heap_types::{
    CalleeLayout, ClassObject, EntryPoint, ObjectLayout, RawFunctionObject, SmallStringObject,
    StringObject, StringSliceObject, ThinPtr, TypeObject, Value,
};

#[inline]
fn entry_point_from_raw(ptr: *const u8) -> EntryPoint {
    let nn = NonNull::new(ptr.cast_mut()).unwrap_or_else(NonNull::dangling);
    unsafe { EntryPoint::from_ptr(nn) }
}

#[inline]
const fn callee_layout_from_u64(raw: u64) -> CalleeLayout {
    let b = raw.to_le_bytes();
    CalleeLayout::new([b[0], b[1], b[2], b[3], b[4], b[5]])
}

/// Slow-path raw bump allocation called from Cranelift-compiled code when the
/// worker's private TLAB is exhausted.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc(worker: *mut OSWorker, size: usize) -> *mut u8 {
    unsafe { (*worker).alloc_raw(size) }
}

/// Allocates a class instance initialized to `null` slots.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc_instance(
    worker: *mut OSWorker,
    class: *const u8,
    out: *mut Value,
) {
    // SAFETY: compiled code passes a live `ClassObject` or null.
    let class = unsafe { ThinPtr::<ClassObject>::from_raw_addr(class) };
    let val = match class {
        Some(cls) => unsafe { (*worker).alloc_instance_val(cls) },
        None => Value::NULL,
    };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Allocates a string (`SmallStringObject` if `<= 29` bytes, `StringObject` backed
/// by `SharedStr` otherwise) from a UTF-8 `(ptr, len)` byte slice.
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
    let val = unsafe { (*worker).alloc_string_val(s) };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Allocates a substring slice referencing `parent` by UTF-8 byte `[byte_offset .. byte_offset + byte_len)`.
///
/// Produces a `SmallStringObject` when the slice fits in `<= 29` bytes, or a
/// `StringSliceObject` sharing the underlying `SharedStr` otherwise.
pub unsafe fn alloc_string_slice(
    w: &mut OSWorker,
    parent: Value,
    byte_offset: usize,
    byte_len: usize,
) -> Value {
    if byte_len == 0 {
        w.alloc_string_val("")
    } else {
        match unsafe { value_layout(parent) } {
            Some(ObjectLayout::SmallString) => {
                let p = value_as_raw_ptr(parent).cast::<SmallStringObject>();
                let s = unsafe { small_string_as_str(&*p) };
                let start = byte_offset.min(s.len());
                let end = start.saturating_add(byte_len).min(s.len());
                let mut buf = [0u8; SmallStringObject::MAX_LEN];
                let slice_bytes = &s.as_bytes()[start..end];
                buf[..slice_bytes.len()].copy_from_slice(slice_bytes);
                let sub = std::str::from_utf8(&buf[..slice_bytes.len()]).unwrap_or("");
                w.alloc_string_val(sub)
            }
            Some(ObjectLayout::String) => {
                let p = value_as_raw_ptr(parent).cast::<StringObject>();
                if let Some(shared) = unsafe { (*p).text.clone() } {
                    let total = shared.byte_len();
                    let start = byte_offset.min(total);
                    let end = start.saturating_add(byte_len).min(total);
                    let actual_len = end - start;
                    if actual_len <= SmallStringObject::MAX_LEN {
                        w.alloc_string_val(&shared[start..end])
                    } else if let (Ok(off_u32), Ok(len_u32)) =
                        (u32::try_from(start), u32::try_from(actual_len))
                    {
                        let char_len = u32::try_from(shared[start..end].chars().count())
                            .expect("string slice char_len fits in u32");
                        w.alloc_string_slice_val(shared, off_u32, len_u32, char_len)
                    } else {
                        w.alloc_string_val(&shared[start..end])
                    }
                } else {
                    w.alloc_string_val("")
                }
            }
            Some(ObjectLayout::StringSlice) => {
                let p = value_as_raw_ptr(parent).cast::<StringSliceObject>();
                if let Some(shared) = unsafe { (*p).text.clone() } {
                    let base_off = unsafe { (*p).offset as usize };
                    let total = unsafe { (*p).byte_len as usize };
                    let rel_start = byte_offset.min(total);
                    let rel_end = rel_start.saturating_add(byte_len).min(total);
                    let abs_start = base_off.saturating_add(rel_start).min(shared.byte_len());
                    let abs_end = base_off.saturating_add(rel_end).min(shared.byte_len());
                    let actual_len = abs_end - abs_start;
                    if actual_len <= SmallStringObject::MAX_LEN {
                        w.alloc_string_val(&shared[abs_start..abs_end])
                    } else if let (Ok(off_u32), Ok(len_u32)) =
                        (u32::try_from(abs_start), u32::try_from(actual_len))
                    {
                        let char_len = u32::try_from(shared[abs_start..abs_end].chars().count())
                            .expect("string slice char_len fits in u32");
                        w.alloc_string_slice_val(shared, off_u32, len_u32, char_len)
                    } else {
                        w.alloc_string_val(&shared[abs_start..abs_end])
                    }
                } else {
                    w.alloc_string_val("")
                }
            }
            _ => w.alloc_string_val(""),
        }
    }
}

/// Allocates an empty `ArrayObject` with initial capacity `cap`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc_array(
    worker: *mut OSWorker,
    cap: usize,
    elem_ty: *const u8,
    out: *mut Value,
) {
    // SAFETY: compiled code passes a live `TypeObject` or null.
    let elem_ty = unsafe { ThinPtr::<TypeObject>::from_raw_addr(elem_ty) };
    let w = unsafe { &mut *worker };
    let ty = elem_ty.unwrap_or_else(|| w.sentinels().unknown_type);
    let val = w.alloc_array_val(cap, ty);
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Allocates an empty `MapObject` with initial capacity `cap`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc_map(
    worker: *mut OSWorker,
    cap: usize,
    key_ty: *const u8,
    val_ty: *const u8,
    out: *mut Value,
) {
    // SAFETY: compiled code passes a live `TypeObject` or null.
    let key_ty = unsafe { ThinPtr::<TypeObject>::from_raw_addr(key_ty) };
    // SAFETY: compiled code passes a live `TypeObject` or null.
    let val_ty = unsafe { ThinPtr::<TypeObject>::from_raw_addr(val_ty) };
    let w = unsafe { &mut *worker };
    let kty = key_ty.unwrap_or_else(|| w.sentinels().unknown_type);
    let vty = val_ty.unwrap_or_else(|| w.sentinels().unknown_type);
    let val = w.alloc_map_val(cap, kty, vty);
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Allocates a `TupleObject` from `len` element values and optional `len`
/// element `TypeObject` values (`elem_tys`, or null to default each slot to `unknown`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc_tuple(
    worker: *mut OSWorker,
    elems: *const Value,
    elem_tys: *const Value,
    len: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let val = if len == 0 || elems.is_null() {
        w.alloc_tuple_val(&[])
    } else {
        let val_slice = unsafe { std::slice::from_raw_parts(elems, len) };
        let unknown_ty = w.sentinels().unknown_type;
        let mut pairs = Vec::with_capacity(len);
        if elem_tys.is_null() {
            for &v in val_slice {
                pairs.push((unknown_ty, v));
            }
        } else {
            let ty_slice = unsafe { std::slice::from_raw_parts(elem_tys, len) };
            for (&v, &tv) in val_slice.iter().zip(ty_slice.iter()) {
                let ty_ptr = if unsafe { value_layout(tv) } == Some(ObjectLayout::Type) {
                    let raw = value_as_raw_ptr(tv);
                    unsafe { ThinPtr::<TypeObject>::from_addr(NonNull::new_unchecked(raw.cast())) }
                } else {
                    unknown_ty
                };
                pairs.push((ty_ptr, v));
            }
        }
        w.alloc_tuple_val(&pairs)
    };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Allocates a `ClosureObject` from `type_arg_count` type arguments and `cap_count` captured values.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn baml_rt_alloc_closure(
    worker: *mut OSWorker,
    entry_ptr: *const u8,
    function_ptr: *const u8,
    layout_raw: u64,
    type_args_ptr: *const Value,
    type_arg_count: usize,
    caps_ptr: *const Value,
    cap_count: usize,
    out: *mut Value,
) {
    // SAFETY: compiled code passes a live `RawFunctionObject` or null.
    let function_ptr = unsafe { ThinPtr::<RawFunctionObject>::from_raw_addr(function_ptr) };
    let type_args = if type_arg_count == 0 || type_args_ptr.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(type_args_ptr, type_arg_count) }
    };
    let caps = if cap_count == 0 || caps_ptr.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(caps_ptr, cap_count) }
    };
    let val = unsafe {
        (*worker).alloc_closure_from_values(
            entry_point_from_raw(entry_ptr),
            function_ptr,
            callee_layout_from_u64(layout_raw),
            type_args,
            caps,
        )
    };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Allocates a `CellObject` holding `initial`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc_cell(
    worker: *mut OSWorker,
    initial_hdr: u64,
    initial_pay: u64,
    out: *mut Value,
) {
    let val = unsafe { (*worker).alloc_cell_val(value_from_parts(initial_hdr, initial_pay)) };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Allocates a `BoundMethodObject` binding `receiver`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc_bound_method(
    worker: *mut OSWorker,
    entry_ptr: *const u8,
    function_ptr: *const u8,
    layout_raw: u64,
    recv_hdr: u64,
    recv_pay: u64,
    out: *mut Value,
) {
    // SAFETY: compiled code passes a live `RawFunctionObject` or null.
    let function_ptr = unsafe { ThinPtr::<RawFunctionObject>::from_raw_addr(function_ptr) };
    let val = match function_ptr {
        Some(func) => unsafe {
            (*worker).alloc_bound_method_val(
                entry_point_from_raw(entry_ptr),
                func,
                callee_layout_from_u64(layout_raw),
                value_from_parts(recv_hdr, recv_pay),
                &[],
            )
        },
        None => Value::NULL,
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
/// 3. Restores `stack_limit` via Dekker `SeqCst` ordering (`set_task_stack_limit`) so an
///    in-flight STW poison is never clobbered.
/// 4. Returns `1` iff cooperative preemption was requested on this `OSWorker` (so the
///    compiled cold prologue invokes naked `baml_rt_yield()` with zero Rust frames on
///    `BexTaskStack`), else `0`.
#[cfg(not(stackless))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_safepoint_or_overflow(worker_header: *mut OSWorkerHeader) -> u8 {
    // SAFETY: Caller passes the live pinned `*mut OSWorker`.
    let worker = unsafe { &mut *worker_header };

    if worker.runtime().safepoint.is_stw_requested() {
        worker.poll_safepoint();
        if let Some(sched) = bex2_scheduler::BexScheduler::from_worker(worker)
            && sched.take_preempt_request_from_anchor(worker)
        {
            return 1;
        }
        return 0;
    }

    let saved = worker.saved_stack_limit();
    let task_limit = saved as usize;
    if task_limit != 0 {
        let stack_probe: usize = 0;
        let current_sp = (&raw const stack_probe) as usize;
        if current_sp < task_limit {
            // NB-70 + NB-18: Zero-allocation typed StackOverflow panic using the
            // pre-allocated `(StackOverflow, Context)` pair rooted in `Runtime`,
            // performing ZERO heap allocations, ZERO GC, and ZERO locks on an
            // already-overflowed stack.
            if let Some((exc, ctx)) = worker.runtime().stack_overflow_pair() {
                worker.set_exception_with_context(exc, ctx);
            } else {
                // Fallback only for bare Rust unit tests that never ran `baml_program_init`.
                worker.throw_panic(RtPanic::StackOverflow("stack overflow"));
            }
            return 0;
        }
    }

    worker.set_task_stack_limit(saved);
    if let Some(sched) = bex2_scheduler::BexScheduler::from_worker(worker)
        && sched.take_preempt_request_from_anchor(worker)
    {
        return 1;
    }
    0
}

/// Cold slow-path handler invoked from compiled loop backedge safepoint polls
/// (`(worker.stack_limit as isize) < 0`).
///
/// Unlike [`baml_rt_safepoint_or_overflow`], this helper NEVER checks stack depth
/// or throws `StackOverflow`: it enters an active Stop-The-World safepoint if
/// requested, restores `stack_limit` via Dekker `SeqCst` ordering, and returns `1`
/// iff cooperative preemption was requested (so the compiled cold block invokes
/// naked `baml_rt_yield()` with zero Rust frames on `BexTaskStack`).
#[cfg(not(stackless))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_safepoint_poll(worker_header: *mut OSWorkerHeader) -> u8 {
    // SAFETY: Caller passes the live pinned `*mut OSWorker`.
    let worker = unsafe { &mut *worker_header };

    if worker.runtime().safepoint.is_stw_requested() {
        worker.poll_safepoint();
    }

    let saved = worker.saved_stack_limit();
    worker.set_task_stack_limit(saved);
    if let Some(sched) = bex2_scheduler::BexScheduler::from_worker(worker)
        && sched.take_preempt_request_from_anchor(worker)
    {
        return 1;
    }
    0
}

/// Stackless model: prologue slow path, called only when a new frame would
/// start below `worker.stack_limit`. Raises `baml.panics.StackOverflow`.
#[cfg(stackless)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_safepoint_or_overflow(worker_header: *mut OSWorkerHeader) -> u8 {
    // SAFETY: Caller passes the live worker.
    bex2_scheduler::stackless::safepoint_or_overflow(unsafe {
        &mut *worker_header.cast::<OSWorker>()
    })
}

/// Stackless model: back-edge slow path, called when `worker.fuel` runs out.
/// Refills the fuel and returns `1` when the task should yield.
#[cfg(stackless)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_safepoint_poll(worker_header: *mut OSWorkerHeader) -> u8 {
    // SAFETY: Caller passes the live worker.
    bex2_scheduler::stackless::safepoint_poll(unsafe { &mut *worker_header.cast::<OSWorker>() })
}
