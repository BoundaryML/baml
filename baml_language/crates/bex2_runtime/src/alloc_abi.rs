//! Cross-platform C-ABI allocation, Stop-The-World GC, and safepoint/overflow
//! entrypoints exported to Cranelift-compiled BAML code.

use std::ptr::NonNull;

use baml_heap2_types::{
    CalleeLayout, ClassObject, EntryPoint, OSWorkerHeader, RawFunctionObject, SmolStringObject,
    StringObject, StringSliceObject, ThinPtr, TypeObject, Value, tag,
};
use bex2_heap::OSWorker;

#[inline]
fn entry_point_from_raw(ptr: *const u8) -> EntryPoint {
    let nn = NonNull::new(ptr.cast_mut()).unwrap_or_else(NonNull::dangling);
    EntryPoint::from_ptr(nn)
}

#[inline]
const fn callee_layout_from_u64(raw: u64) -> CalleeLayout {
    let b = raw.to_le_bytes();
    CalleeLayout::new([b[0], b[1], b[2], b[3], b[4], b[5]])
}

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
    class: Option<ThinPtr<ClassObject>>,
    out: *mut Value,
) {
    let val = match class {
        Some(cls) => unsafe { (*worker).alloc_instance(cls) },
        None => Value::NULL,
    };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Allocates a string (`SmolStringObject` if `<= 29` bytes, `StringObject` backed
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
    let val = unsafe { (*worker).alloc_string(s) };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Allocates a substring slice referencing `parent` by UTF-8 byte `[byte_offset .. byte_offset + byte_len)`.
///
/// Produces a `SmolStringObject` when the slice fits in `<= 29` bytes, or a
/// `StringSliceObject` sharing the underlying `SharedStr` otherwise.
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
    let val = if byte_len == 0 {
        w.alloc_string("")
    } else {
        match parent.type_id() {
            tag::SMOL_STRING => {
                let p = parent.as_ptr_unchecked().cast::<SmolStringObject>();
                if p.is_null() {
                    w.alloc_string("")
                } else {
                    let s = unsafe { (*p).as_str() };
                    let start = byte_offset.min(s.len());
                    let end = start.saturating_add(byte_len).min(s.len());
                    let mut buf = [0u8; SmolStringObject::MAX_LEN];
                    let slice_bytes = &s.as_bytes()[start..end];
                    buf[..slice_bytes.len()].copy_from_slice(slice_bytes);
                    let sub = std::str::from_utf8(&buf[..slice_bytes.len()]).unwrap_or("");
                    w.alloc_string(sub)
                }
            }
            tag::STRING => {
                let p = parent.as_ptr_unchecked().cast::<StringObject>();
                if p.is_null() {
                    w.alloc_string("")
                } else if let Some(shared) = unsafe { (*p).text.clone() } {
                    let total = shared.byte_len();
                    let start = byte_offset.min(total);
                    let end = start.saturating_add(byte_len).min(total);
                    let actual_len = end - start;
                    if actual_len <= SmolStringObject::MAX_LEN {
                        w.alloc_string(&shared[start..end])
                    } else if let (Ok(off_u32), Ok(len_u32)) =
                        (u32::try_from(start), u32::try_from(actual_len))
                    {
                        let char_len = u32::try_from(shared[start..end].chars().count())
                            .expect("string slice char_len fits in u32");
                        w.alloc_string_slice(shared, off_u32, len_u32, char_len)
                    } else {
                        w.alloc_string(&shared[start..end])
                    }
                } else {
                    w.alloc_string("")
                }
            }
            tag::STRING_SLICE => {
                let p = parent.as_ptr_unchecked().cast::<StringSliceObject>();
                if p.is_null() {
                    w.alloc_string("")
                } else if let Some(shared) = unsafe { (*p).text.clone() } {
                    let base_off = unsafe { (*p).offset as usize };
                    let total = unsafe { (*p).byte_len as usize };
                    let rel_start = byte_offset.min(total);
                    let rel_end = rel_start.saturating_add(byte_len).min(total);
                    let abs_start = base_off.saturating_add(rel_start).min(shared.byte_len());
                    let abs_end = base_off.saturating_add(rel_end).min(shared.byte_len());
                    let actual_len = abs_end - abs_start;
                    if actual_len <= SmolStringObject::MAX_LEN {
                        w.alloc_string(&shared[abs_start..abs_end])
                    } else if let (Ok(off_u32), Ok(len_u32)) =
                        (u32::try_from(abs_start), u32::try_from(actual_len))
                    {
                        let char_len = u32::try_from(shared[abs_start..abs_end].chars().count())
                            .expect("string slice char_len fits in u32");
                        w.alloc_string_slice(shared, off_u32, len_u32, char_len)
                    } else {
                        w.alloc_string(&shared[abs_start..abs_end])
                    }
                } else {
                    w.alloc_string("")
                }
            }
            _ => w.alloc_string(""),
        }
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
    elem_ty: Option<ThinPtr<TypeObject>>,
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
    key_ty: Option<ThinPtr<TypeObject>>,
    val_ty: Option<ThinPtr<TypeObject>>,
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

/// Allocates a `ClosureObject` from `cap_count` captured values.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc_closure(
    worker: *mut OSWorker,
    entry_ptr: *const u8,
    function_ptr: Option<ThinPtr<RawFunctionObject>>,
    layout_raw: u64,
    caps_ptr: *const Value,
    cap_count: usize,
    out: *mut Value,
) {
    let slice = if cap_count == 0 || caps_ptr.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(caps_ptr, cap_count) }
    };
    let val = unsafe {
        (*worker).alloc_closure(
            entry_point_from_raw(entry_ptr),
            function_ptr,
            callee_layout_from_u64(layout_raw),
            slice,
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
    entry_ptr: *const u8,
    function_ptr: Option<ThinPtr<RawFunctionObject>>,
    layout_raw: u64,
    recv_hdr: usize,
    recv_pay: usize,
    out: *mut Value,
) {
    let val = match function_ptr {
        Some(func) => unsafe {
            (*worker).alloc_bound_method(
                entry_point_from_raw(entry_ptr),
                func,
                callee_layout_from_u64(layout_raw),
                Value::from_parts(recv_hdr, recv_pay),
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
