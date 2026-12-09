//! Minimal runtime-internal BEP-092 shims (`reflect.Type._to_string_impl`).

use bex2_abi::OSWorker;
use bex2_heap_types::Value;

/// `reflect.Type._to_string_impl(self) -> string throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_4_Type_18__uto_ustring_uimpl")]
pub unsafe extern "C" fn reflect_type_to_string_impl(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let val = if argv.is_null() {
        Value::NULL
    } else {
        unsafe { *argv }
    };
    let s = unsafe { crate::ops::format_value_to_string(w, val) }.unwrap_or_default();
    let res = w.alloc_string_val(&s);
    if !out.is_null() {
        unsafe { *out = res };
    }
}
