//! Clean failure stubs for `baml.sap` in native Cranelift builds.

use std::ffi::c_void;

use baml_heap2_types::Value;
use bex2_heap::OSWorker;

use super::{start_ready_async, throw_baml_error, write_out};

const SAP_UNSUPPORTED_MSG: &str = "baml.sap is not yet supported in native Cranelift builds";

#[unsafe(export_name = "__baml_rust_F_4_baml_1_3_sap_15__ureads_ushapes")]
pub unsafe extern "C" fn sap_reads_shapes(
    _worker: *mut OSWorker,
    _argv: *const Value,
    out: *mut Value,
) {
    unsafe { write_out(out, Value::bool(false)) };
}

#[unsafe(export_name = "__baml_rust_F_4_baml_1_3_sap_19__unew_uparse_ucache")]
pub unsafe extern "C" fn sap_new_parse_cache(
    worker: *mut OSWorker,
    _argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    throw_baml_error(w, "errors.ParseError", SAP_UNSUPPORTED_MSG);
    unsafe { write_out(out, Value::NULL) };
}

#[unsafe(export_name = "__baml_rust_F_4_baml_1_3_sap_6_coerce")]
pub unsafe extern "C" fn sap_coerce(worker: *mut OSWorker, _argv: *const Value) -> *mut c_void {
    unsafe {
        start_ready_async(worker, |w| {
            throw_baml_error(w, "errors.ParseError", SAP_UNSUPPORTED_MSG);
            Err(())
        })
    }
}

#[unsafe(export_name = "__baml_rust_M_4_baml_1_3_sap_12__uParseCache_14__uparse_ufinal")]
pub unsafe extern "C" fn sap_parse_cache_parse_final(
    worker: *mut OSWorker,
    _argv: *const Value,
) -> *mut c_void {
    unsafe {
        start_ready_async(worker, |w| {
            throw_baml_error(w, "errors.LlmClient", SAP_UNSUPPORTED_MSG);
            Err(())
        })
    }
}

#[unsafe(export_name = "__baml_rust_M_4_baml_1_3_sap_12__uParseCache_16__uparse_upartial")]
pub unsafe extern "C" fn sap_parse_cache_parse_partial(
    worker: *mut OSWorker,
    _argv: *const Value,
) -> *mut c_void {
    unsafe {
        start_ready_async(worker, |w| {
            throw_baml_error(w, "errors.LlmClient", SAP_UNSUPPORTED_MSG);
            Err(())
        })
    }
}
