//! The runtime's own functions that compiled code calls: one list of what
//! they are called, what they take and return, and whether a call can
//! collect garbage or suspend the task.
//!
//! The block below is the only place a runtime function is declared for
//! compiled code. It is written as the C declarations of those functions,
//! but declares nothing itself: [`runtime_functions`] turns it into
//! [`RuntimeFunctions`], which the backend fills with the declarations it
//! imports, and [`RuntimeFunctionPointers`], which the runtime fills with
//! its functions. A function whose Rust signature is not the one written
//! here does not fit its field, so the two sides cannot disagree on what a
//! function takes and returns. What a call can do, and what a function that
//! suspends resumes with, are only stated here: nothing checks them. Adding
//! a runtime function is its definition in the runtime and one declaration
//! here.
//!
//! A function `baml_rt_name` is the field `name` of both. The order of the
//! declarations means nothing: the functions are taken in the order of their
//! names, and a function's place in that order is its
//! [`RuntimeFunctionId`].

use core::ffi::c_void;

use bex2_abi_macros::runtime_functions;
use bex2_heap_types::{
    ClassObject, EnumObject, InterfaceObject, RawFunctionObject, ThinPtr, TypeObject, Value,
    ValueHeader, ValuePayload,
};

use crate::{HookStepOut, OSWorker, OSWorkerHeader, StaticRuntimeTables};

// A value is passed as its two words, each in a register of its own:
// `ValueHeader, ValuePayload`. A function that suspends returns nothing as a
// Rust function; what the task is resumed with is in its `suspends`.
#[runtime_functions]
unsafe extern "C" {
    // The one function of its class that allocates. It is called from C
    // inside `baml_program_init`, before any BAML frame exists
    // (`anchor_head` is null), so there is no caller's frame to record, and
    // what `install_well_known` allocates it roots itself on
    // `OSWorker::root_stack`.
    #[never_safepoint]
    fn baml_rt_init_static_metadata(
        worker: *mut OSWorker,
        meta_ptr: *const u8,
        meta_len: usize,
        fn_ptrs: *const *const u8,
        fn_ptr_count: usize,
        tables: *const StaticRuntimeTables,
    );

    #[anchored]
    fn baml_rt_alloc(worker: *mut OSWorker, size: usize) -> *mut u8;

    #[anchored]
    fn baml_rt_alloc_instance(
        worker: *mut OSWorker,
        class: Option<ThinPtr<ClassObject>>,
        out: *mut Value,
    );

    #[anchored]
    fn baml_rt_alloc_string(worker: *mut OSWorker, ptr: *const u8, len: usize, out: *mut Value);

    #[anchored]
    fn baml_rt_alloc_array(
        worker: *mut OSWorker,
        cap: usize,
        elem_ty: Option<ThinPtr<TypeObject>>,
        out: *mut Value,
    );

    #[anchored]
    fn baml_rt_alloc_map(
        worker: *mut OSWorker,
        cap: usize,
        key_ty: Option<ThinPtr<TypeObject>>,
        val_ty: Option<ThinPtr<TypeObject>>,
        out: *mut Value,
    );

    #[anchored]
    fn baml_rt_alloc_tuple(
        worker: *mut OSWorker,
        elems: *const Value,
        elem_tys: *const Value,
        len: usize,
        out: *mut Value,
    );

    #[anchored]
    fn baml_rt_alloc_closure(
        worker: *mut OSWorker,
        entry_ptr: *const u8,
        function_ptr: Option<ThinPtr<RawFunctionObject>>,
        layout_raw: u64,
        type_args_ptr: *const Value,
        type_arg_count: usize,
        caps_ptr: *const Value,
        cap_count: usize,
        out: *mut Value,
    );

    #[anchored]
    fn baml_rt_alloc_cell(
        worker: *mut OSWorker,
        initial_hdr: ValueHeader,
        initial_pay: ValuePayload,
        out: *mut Value,
    );

    #[anchored]
    fn baml_rt_alloc_bound_method(
        worker: *mut OSWorker,
        entry_ptr: *const u8,
        function_ptr: Option<ThinPtr<RawFunctionObject>>,
        layout_raw: u64,
        recv_hdr: ValueHeader,
        recv_pay: ValuePayload,
        out: *mut Value,
    );

    #[anchored]
    fn baml_rt_safepoint_or_overflow(worker_header: *mut OSWorkerHeader) -> u8;

    #[anchored]
    fn baml_rt_safepoint_poll(worker_header: *mut OSWorkerHeader) -> u8;

    #[anchored]
    fn baml_rt_driver_resume(
        worker: *mut OSWorker,
        state_hdr: ValueHeader,
        state_pay: ValuePayload,
        roots_hdr: ValueHeader,
        roots_pay: ValuePayload,
        ret_hdr: ValueHeader,
        ret_pay: ValuePayload,
        step: *mut HookStepOut,
    ) -> u8;

    // Strings
    #[anchored]
    fn baml_rt_string_concat(
        worker: *mut OSWorker,
        a_hdr: ValueHeader,
        a_pay: ValuePayload,
        b_hdr: ValueHeader,
        b_pay: ValuePayload,
        out: *mut Value,
    );

    #[never_safepoint]
    fn baml_rt_string_len(val_hdr: ValueHeader, val_pay: ValuePayload) -> i64;

    #[never_safepoint]
    fn baml_rt_string_byte_len(val_hdr: ValueHeader, val_pay: ValuePayload) -> i64;

    #[anchored]
    fn baml_rt_string_slice(
        worker: *mut OSWorker,
        val_hdr: ValueHeader,
        val_pay: ValuePayload,
        start: i64,
        end: i64,
        out: *mut Value,
    );

    #[anchored]
    fn baml_rt_string_chars(
        worker: *mut OSWorker,
        val_hdr: ValueHeader,
        val_pay: ValuePayload,
        out: *mut Value,
    );

    #[never_safepoint]
    fn baml_rt_string_eq(
        a_hdr: ValueHeader,
        a_pay: ValuePayload,
        b_hdr: ValueHeader,
        b_pay: ValuePayload,
    ) -> bool;

    #[never_safepoint]
    fn baml_rt_string_cmp(
        a_hdr: ValueHeader,
        a_pay: ValuePayload,
        b_hdr: ValueHeader,
        b_pay: ValuePayload,
    ) -> i64;

    #[anchored]
    fn baml_rt_string_to_utf8(
        worker: *mut OSWorker,
        hdr: ValueHeader,
        pay: ValuePayload,
        out: *mut Value,
    );

    #[anchored]
    fn baml_rt_string_from_utf8(
        worker: *mut OSWorker,
        hdr: ValueHeader,
        pay: ValuePayload,
        out: *mut Value,
    );

    #[anchored]
    fn baml_rt_value_to_string_start(
        worker: *mut OSWorker,
        val_hdr: ValueHeader,
        val_pay: ValuePayload,
        step: *mut HookStepOut,
    ) -> u8;

    #[anchored]
    fn baml_rt_value_to_string_default_start(
        worker: *mut OSWorker,
        val_hdr: ValueHeader,
        val_pay: ValuePayload,
        step: *mut HookStepOut,
    ) -> u8;

    #[anchored]
    fn baml_rt_stack_trace_to_string(
        worker: *mut OSWorker,
        hdr: ValueHeader,
        pay: ValuePayload,
        out: *mut Value,
    );

    #[anchored]
    fn baml_rt_error_context_to_string_start(
        worker: *mut OSWorker,
        hdr: ValueHeader,
        pay: ValuePayload,
        step: *mut HookStepOut,
    ) -> u8;

    // Bytes
    #[anchored]
    fn baml_rt_bytes_from_raw(worker: *mut OSWorker, ptr: *const u8, len: usize, out: *mut Value);

    #[anchored]
    fn baml_rt_bytes_zeroes(worker: *mut OSWorker, size: i64, out: *mut Value);

    #[anchored]
    fn baml_rt_bytes_concat(
        worker: *mut OSWorker,
        a_hdr: ValueHeader,
        a_pay: ValuePayload,
        b_hdr: ValueHeader,
        b_pay: ValuePayload,
        out: *mut Value,
    );

    #[anchored]
    fn baml_rt_bytes_slice(
        worker: *mut OSWorker,
        hdr: ValueHeader,
        pay: ValuePayload,
        start: i64,
        end: i64,
        out: *mut Value,
    );

    #[anchored]
    fn baml_rt_bytes_to_string_lossy(
        worker: *mut OSWorker,
        hdr: ValueHeader,
        pay: ValuePayload,
        out: *mut Value,
    );

    #[anchored]
    fn baml_rt_bytes_sort(worker: *mut OSWorker, bytes_hdr: ValueHeader, bytes_pay: ValuePayload);

    // Arrays
    #[anchored]
    fn baml_rt_array_get(
        worker: *mut OSWorker,
        arr_hdr: ValueHeader,
        arr_pay: ValuePayload,
        index: i64,
        out: *mut Value,
    );

    #[anchored]
    fn baml_rt_array_set(
        worker: *mut OSWorker,
        arr_hdr: ValueHeader,
        arr_pay: ValuePayload,
        index: i64,
        val_hdr: ValueHeader,
        val_pay: ValuePayload,
    );

    #[anchored]
    fn baml_rt_array_push(
        worker: *mut OSWorker,
        arr_hdr: ValueHeader,
        arr_pay: ValuePayload,
        val_hdr: ValueHeader,
        val_pay: ValuePayload,
    ) -> i64;

    #[anchored]
    fn baml_rt_task_report(worker: *mut OSWorker);

    #[anchored]
    fn baml_rt_task_stack(worker: *mut OSWorker);

    #[anchored]
    fn baml_rt_array_pop(
        worker: *mut OSWorker,
        arr_hdr: ValueHeader,
        arr_pay: ValuePayload,
        out: *mut Value,
    );

    #[anchored]
    fn baml_rt_array_clear(worker: *mut OSWorker, arr_hdr: ValueHeader, arr_pay: ValuePayload);

    #[anchored]
    fn baml_rt_array_slice(
        worker: *mut OSWorker,
        arr_hdr: ValueHeader,
        arr_pay: ValuePayload,
        start: i64,
        end: i64,
        out: *mut Value,
    );

    #[anchored]
    fn baml_rt_array_join_start(
        worker: *mut OSWorker,
        arr_hdr: ValueHeader,
        arr_pay: ValuePayload,
        sep_hdr: ValueHeader,
        sep_pay: ValuePayload,
        step: *mut HookStepOut,
    ) -> u8;

    #[anchored]
    fn baml_rt_array_reverse(
        worker: *mut OSWorker,
        arr_hdr: ValueHeader,
        arr_pay: ValuePayload,
        out: *mut Value,
    );

    #[anchored]
    fn baml_rt_array_concat(
        worker: *mut OSWorker,
        a_hdr: ValueHeader,
        a_pay: ValuePayload,
        b_hdr: ValueHeader,
        b_pay: ValuePayload,
        out: *mut Value,
    );

    #[anchored]
    fn baml_rt_array_filled(
        worker: *mut OSWorker,
        len: i64,
        val_hdr: ValueHeader,
        val_pay: ValuePayload,
        elem_ty: Option<ThinPtr<TypeObject>>,
        out: *mut Value,
    );

    #[never_safepoint]
    fn baml_rt_array_is_primitive(arr_hdr: ValueHeader, arr_pay: ValuePayload) -> u64;

    #[never_safepoint]
    fn baml_rt_cleanup_begin(obj_hdr: ValueHeader, obj_pay: ValuePayload) -> u64;

    #[anchored]
    fn baml_rt_array_primitive_sort(
        worker: *mut OSWorker,
        arr_hdr: ValueHeader,
        arr_pay: ValuePayload,
        out: *mut Value,
    );

    #[anchored]
    fn baml_rt_array_remove_at(
        worker: *mut OSWorker,
        arr_hdr: ValueHeader,
        arr_pay: ValuePayload,
        index: i64,
        out: *mut Value,
    );

    #[anchored]
    fn baml_rt_array_insert(
        worker: *mut OSWorker,
        arr_hdr: ValueHeader,
        arr_pay: ValuePayload,
        item_hdr: ValueHeader,
        item_pay: ValuePayload,
        index: i64,
    ) -> i64;

    #[anchored]
    fn baml_rt_array_splice(
        worker: *mut OSWorker,
        arr_hdr: ValueHeader,
        arr_pay: ValuePayload,
        start: i64,
        count: i64,
        replace_hdr: ValueHeader,
        replace_pay: ValuePayload,
    );

    // Maps
    #[anchored]
    fn baml_rt_map_has_start(
        worker: *mut OSWorker,
        map_hdr: ValueHeader,
        map_pay: ValuePayload,
        key_hdr: ValueHeader,
        key_pay: ValuePayload,
        step: *mut HookStepOut,
    ) -> u8;

    #[anchored]
    fn baml_rt_map_get_or_null_start(
        worker: *mut OSWorker,
        map_hdr: ValueHeader,
        map_pay: ValuePayload,
        key_hdr: ValueHeader,
        key_pay: ValuePayload,
        step: *mut HookStepOut,
    ) -> u8;

    #[anchored]
    fn baml_rt_map_get_start(
        worker: *mut OSWorker,
        map_hdr: ValueHeader,
        map_pay: ValuePayload,
        key_hdr: ValueHeader,
        key_pay: ValuePayload,
        step: *mut HookStepOut,
    ) -> u8;

    #[anchored]
    fn baml_rt_map_set_start(
        worker: *mut OSWorker,
        map_hdr: ValueHeader,
        map_pay: ValuePayload,
        key_hdr: ValueHeader,
        key_pay: ValuePayload,
        val_hdr: ValueHeader,
        val_pay: ValuePayload,
        step: *mut HookStepOut,
    ) -> u8;

    #[anchored]
    fn baml_rt_map_remove_start(
        worker: *mut OSWorker,
        map_hdr: ValueHeader,
        map_pay: ValuePayload,
        key_hdr: ValueHeader,
        key_pay: ValuePayload,
        step: *mut HookStepOut,
    ) -> u8;

    #[anchored]
    fn baml_rt_map_clear(worker: *mut OSWorker, map_hdr: ValueHeader, map_pay: ValuePayload);

    #[anchored]
    fn baml_rt_map_entries(
        worker: *mut OSWorker,
        map_hdr: ValueHeader,
        map_pay: ValuePayload,
        out: *mut Value,
    );

    #[anchored]
    fn baml_rt_map_entry_at(
        worker: *mut OSWorker,
        map_hdr: ValueHeader,
        map_pay: ValuePayload,
        index: i64,
        out: *mut Value,
    );

    #[anchored]
    fn baml_rt_map_get_or_insert_start(
        worker: *mut OSWorker,
        map_hdr: ValueHeader,
        map_pay: ValuePayload,
        key_hdr: ValueHeader,
        key_pay: ValuePayload,
        def_hdr: ValueHeader,
        def_pay: ValuePayload,
        step: *mut HookStepOut,
    ) -> u8;

    // Values, types and calls
    #[anchored]
    fn baml_rt_value_eq_start(
        worker: *mut OSWorker,
        lhs_hdr: ValueHeader,
        lhs_pay: ValuePayload,
        rhs_hdr: ValueHeader,
        rhs_pay: ValuePayload,
        step: *mut HookStepOut,
    ) -> u8;

    #[anchored]
    fn baml_rt_compare_structural_default_start(
        worker: *mut OSWorker,
        ordering_enum: Option<ThinPtr<EnumObject>>,
        compare_iface: Option<ThinPtr<InterfaceObject>>,
        lhs_hdr: ValueHeader,
        lhs_pay: ValuePayload,
        rhs_hdr: ValueHeader,
        rhs_pay: ValuePayload,
        step: *mut HookStepOut,
    ) -> u8;

    #[anchored]
    fn baml_rt_hash_structural_default_start(
        worker: *mut OSWorker,
        hasher_iface: Option<ThinPtr<InterfaceObject>>,
        equals_iface: Option<ThinPtr<InterfaceObject>>,
        val_hdr: ValueHeader,
        val_pay: ValuePayload,
        state_hdr: ValueHeader,
        state_pay: ValuePayload,
        step: *mut HookStepOut,
    ) -> u8;

    #[anchored]
    fn baml_rt_dispatch_binary_op_start(
        worker: *mut OSWorker,
        op_ifaces: *const Option<ThinPtr<InterfaceObject>>,
        op_tag: i64,
        lhs_hdr: ValueHeader,
        lhs_pay: ValuePayload,
        rhs_hdr: ValueHeader,
        rhs_pay: ValuePayload,
        step: *mut HookStepOut,
    ) -> u8;

    #[anchored]
    fn baml_rt_deep_copy(
        worker: *mut OSWorker,
        val_hdr: ValueHeader,
        val_pay: ValuePayload,
        out: *mut Value,
    );

    #[never_safepoint]
    fn baml_rt_is_truthy(val_hdr: ValueHeader, val_pay: ValuePayload) -> u8;

    #[never_safepoint]
    fn baml_rt_is_type(
        worker: *mut OSWorker,
        val_hdr: ValueHeader,
        val_pay: ValuePayload,
        ty: *const TypeObject,
    ) -> bool;

    #[anchored]
    fn baml_rt_eval_type_template(
        worker: *mut OSWorker,
        ty_idx: usize,
        type_args_ptr: *const Value,
        ntypeargs: usize,
        out: *mut Value,
    );

    #[anchored]
    fn baml_rt_current_package(worker: *mut OSWorker, pkg_idx: usize, out: *mut Value);

    #[anchored]
    fn baml_rt_call_any_prepare(
        worker: *mut OSWorker,
        f_hdr: ValueHeader,
        f_pay: ValuePayload,
        args_hdr: ValueHeader,
        args_pay: ValuePayload,
        out_args_arr: *mut Value,
        out_ta_arr: *mut Value,
    ) -> *const u8;

    #[never_safepoint]
    fn baml_rt_array_raw_slice(
        arr_hdr: ValueHeader,
        arr_pay: ValuePayload,
        out_len: *mut usize,
    ) -> *const Value;

    #[anchored]
    fn baml_rt_call_any_check_ret(
        worker: *mut OSWorker,
        ret_hdr: ValueHeader,
        ret_pay: ValuePayload,
        expected_hdr: ValueHeader,
        expected_pay: ValuePayload,
    );

    #[anchored]
    fn baml_rt_alloc_realized_func(
        worker: *mut OSWorker,
        raw_fn_ptr: *const RawFunctionObject,
        ta_ptr: *const Value,
        nta: usize,
        out: *mut Value,
    );

    #[never_safepoint]
    fn baml_rt_callable_type_args(
        callee_pay: *const c_void,
        out_buf: *mut Value,
        cap: usize,
    ) -> usize;

    #[anchored]
    fn baml_rt_make_virtual_func(
        worker: *mut OSWorker,
        self_ty_hdr: ValueHeader,
        self_ty_pay: ValuePayload,
        iface_ptr_raw: *const c_void,
        iface_args_ptr: *const Value,
        n_iface_args: usize,
        method_idx: u32,
        method_ta_ptr: *const Value,
        n_method_ta: usize,
        out: *mut Value,
    );

    #[anchored]
    fn baml_rt_make_virtual_bound_method(
        worker: *mut OSWorker,
        recv_hdr: ValueHeader,
        recv_pay: ValuePayload,
        iface_ptr_raw: *const c_void,
        iface_args_ptr: *const Value,
        n_iface_args: usize,
        method_idx: u32,
        method_ta_ptr: *const Value,
        n_method_ta: usize,
        out: *mut Value,
    );

    #[anchored]
    fn baml_rt_alloc_bound_method_typed(
        worker: *mut OSWorker,
        raw_fn_ptr: *const RawFunctionObject,
        recv_hdr: ValueHeader,
        recv_pay: ValuePayload,
        ta_ptr: *const Value,
        nta: usize,
        use_receiver_tas: u8,
        out: *mut Value,
    );

    #[anchored]
    fn baml_rt_specialize_callable(
        worker: *mut OSWorker,
        val_hdr: ValueHeader,
        val_pay: ValuePayload,
        ta_ptr: *const Value,
        nta: usize,
        out: *mut Value,
    );

    #[never_safepoint]
    fn baml_rt_satisfies_bound(
        worker: *mut OSWorker,
        ty_hdr: ValueHeader,
        ty_pay: ValuePayload,
        bound_hdr: ValueHeader,
        bound_pay: ValuePayload,
    ) -> u8;

    #[anchored]
    fn baml_rt_virtual_resolve(
        worker: *mut OSWorker,
        recv_hdr: ValueHeader,
        recv_pay: ValuePayload,
        iface: Option<ThinPtr<InterfaceObject>>,
        iface_type_args: *const Value,
        n_iface_args: usize,
        method_idx: u32,
        out_type_args: *mut Value,
        type_arg_cap: usize,
        out_n_frame: *mut usize,
    ) -> *const c_void;

    #[anchored]
    fn baml_rt_virtual_field_get(
        worker: *mut OSWorker,
        recv_hdr: ValueHeader,
        recv_pay: ValuePayload,
        iface: Option<ThinPtr<InterfaceObject>>,
        field_idx: u32,
        out: *mut Value,
    );

    #[anchored]
    fn baml_rt_virtual_field_set(
        worker: *mut OSWorker,
        recv_hdr: ValueHeader,
        recv_pay: ValuePayload,
        iface: Option<ThinPtr<InterfaceObject>>,
        field_idx: u32,
        val_hdr: ValueHeader,
        val_pay: ValuePayload,
    );

    // Errors
    #[anchored]
    fn baml_rt_throw(worker: *mut OSWorker, val_hdr: ValueHeader, val_pay: ValuePayload);

    #[anchored]
    fn baml_rt_rethrow(
        worker: *mut OSWorker,
        val_hdr: ValueHeader,
        val_pay: ValuePayload,
        ctx_hdr: ValueHeader,
        ctx_pay: ValuePayload,
    );

    #[never_safepoint]
    fn baml_rt_preserve_error_context(
        worker: *mut OSWorker,
        src_hdr: ValueHeader,
        src_pay: ValuePayload,
        dst_hdr: ValueHeader,
        dst_pay: ValuePayload,
    );

    #[anchored]
    fn baml_rt_trap(worker: *mut OSWorker, trap_code: u8, arg0: i64, arg1: i64);

    #[anchored]
    fn baml_rt_unimplemented_native_stdlib(
        worker: *mut OSWorkerHeader,
        name_ptr: *const u8,
        name_len: usize,
        out: *mut Value,
    );

    #[anchored]
    fn baml_rt_eprintln_start(
        worker: *mut OSWorker,
        val_hdr: ValueHeader,
        val_pay: ValuePayload,
        step: *mut HookStepOut,
    ) -> u8;

    #[never_safepoint]
    fn baml_rt_fmod(a: f64, b: f64) -> f64;

    // JSON
    #[anchored]
    fn baml_rt_json_parse_start(
        worker: *mut OSWorker,
        json_hdr: ValueHeader,
        json_pay: ValuePayload,
        aliased: i64,
        ty: *const TypeObject,
        step: *mut HookStepOut,
    ) -> u8;

    #[anchored]
    fn baml_rt_json_to_start(
        worker: *mut OSWorker,
        val_hdr: ValueHeader,
        val_pay: ValuePayload,
        aliased: i64,
        ty: *const TypeObject,
        skip_top_custom_hook: i64,
        step: *mut HookStepOut,
    ) -> u8;

    #[anchored]
    fn baml_rt_json_stringify_start(
        worker: *mut OSWorker,
        val_hdr: ValueHeader,
        val_pay: ValuePayload,
        aliased: i64,
        indent_hdr: ValueHeader,
        indent_pay: ValuePayload,
        omit_nulls: i64,
        step: *mut HookStepOut,
    ) -> u8;

    #[anchored]
    fn baml_rt_json_from_start(
        worker: *mut OSWorker,
        val_hdr: ValueHeader,
        val_pay: ValuePayload,
        aliased: i64,
        omit_nulls: i64,
        skip_top_custom_hook: i64,
        step: *mut HookStepOut,
    ) -> u8;

    // Bigints
    #[anchored]
    fn baml_rt_bigint_from_i64(worker: *mut OSWorker, n: i64, out: *mut Value);

    #[anchored]
    fn baml_rt_bigint_from_le_bytes(
        worker: *mut OSWorker,
        bytes_ptr: *const u8,
        bytes_len: usize,
        out: *mut Value,
    );

    #[anchored]
    fn baml_rt_bigint_binop(
        worker: *mut OSWorker,
        op: u32,
        lhs_hdr: ValueHeader,
        lhs_pay: ValuePayload,
        rhs_hdr: ValueHeader,
        rhs_pay: ValuePayload,
        out: *mut Value,
    );

    #[never_safepoint]
    fn baml_rt_bigint_cmp(
        lhs_hdr: ValueHeader,
        lhs_pay: ValuePayload,
        rhs_hdr: ValueHeader,
        rhs_pay: ValuePayload,
    ) -> i64;

    #[anchored]
    fn baml_rt_bigint_neg(
        worker: *mut OSWorker,
        hdr: ValueHeader,
        pay: ValuePayload,
        out: *mut Value,
    );

    // Tasks and scheduling
    #[never_safepoint]
    fn baml_rt_shield_enter(worker: *mut OSWorker);

    #[never_safepoint]
    fn baml_rt_shield_exit(worker: *mut OSWorker);

    #[anchored]
    fn baml_rt_spawn_closure_typed(
        worker: *mut OSWorker,
        entry_hdr: ValueHeader,
        entry_pay: ValuePayload,
        ty_hdr: ValueHeader,
        ty_pay: ValuePayload,
        out: *mut Value,
    );

    #[anchored]
    fn baml_rt_spawn_plan_direct(
        worker: *mut OSWorker,
        plan_hdr: ValueHeader,
        plan_pay: ValuePayload,
        packed_slots: usize,
        out: *mut Value,
    );

    #[suspends]
    fn baml_rt_yield();

    #[suspends(resumes_with(ValueHeader, ValuePayload))]
    fn baml_rt_await_slow(future_hdr: ValueHeader, future_pay: ValuePayload, shielded_flag: usize);

    #[suspends(resumes_with(ValueHeader, ValuePayload))]
    fn baml_rt_await_any(futures_hdr: ValueHeader, futures_pay: ValuePayload, shielded_flag: usize);

    #[suspends(resumes_with(ValueHeader, ValuePayload))]
    fn baml_rt_sleep(delay_hdr: ValueHeader, delay_pay: ValuePayload, shielded_flag: usize);

    #[suspends]
    fn baml_rt_collect_garbage(shielded_flag: usize);

    #[suspends(resumes_with(ValueHeader, ValuePayload))]
    fn baml_rt_sync_atomic_wait(
        ticket_hdr: ValueHeader,
        ticket_pay: ValuePayload,
        shielded_flag: usize,
    );

    #[suspends(resumes_with(ValueHeader, ValuePayload))]
    fn baml_rt_semaphore_wait_permit(
        held_hdr: ValueHeader,
        held_pay: ValuePayload,
        shielded_flag: usize,
    );

    // Futures
    #[never_safepoint]
    fn baml_rt_future_cancel(
        worker: *mut OSWorker,
        fut_hdr: ValueHeader,
        fut_pay: ValuePayload,
    ) -> u8;

    #[never_safepoint]
    fn baml_rt_future_state(
        worker: *mut OSWorker,
        state_enum: *const u8,
        fut_hdr: ValueHeader,
        fut_pay: ValuePayload,
        out: *mut Value,
    );

    #[never_safepoint]
    fn baml_rt_future_id(fut_hdr: ValueHeader, fut_pay: ValuePayload) -> i64;

    // Cancel tokens
    #[anchored]
    fn baml_rt_cancel_token_new(worker: *mut OSWorker, token_cls: *const u8, out: *mut Value);

    #[anchored]
    fn baml_rt_cancel_token_any(
        worker: *mut OSWorker,
        token_cls: *const u8,
        tokens_hdr: ValueHeader,
        tokens_pay: ValuePayload,
        out: *mut Value,
    );

    #[never_safepoint]
    fn baml_rt_cancel_token_cancel(
        worker: *mut OSWorker,
        token_hdr: ValueHeader,
        token_pay: ValuePayload,
    ) -> i64;

    #[never_safepoint]
    fn baml_rt_cancel_token_is_cancelled(token_hdr: ValueHeader, token_pay: ValuePayload) -> u8;

    // Semaphores
    #[anchored]
    fn baml_rt_semaphore_new(
        worker: *mut OSWorker,
        sem_cls: *const u8,
        capacity: i64,
        out: *mut Value,
    );

    #[never_safepoint]
    fn baml_rt_semaphore_capacity(sem_hdr: ValueHeader, sem_pay: ValuePayload) -> i64;

    #[never_safepoint]
    fn baml_rt_semaphore_active_count(sem_hdr: ValueHeader, sem_pay: ValuePayload) -> i64;

    #[never_safepoint]
    fn baml_rt_semaphore_queued_count(sem_hdr: ValueHeader, sem_pay: ValuePayload) -> i64;

    #[anchored]
    fn baml_rt_semaphore_admit_permit(
        worker: *mut OSWorker,
        permit_cls: *const u8,
        sem_hdr: ValueHeader,
        sem_pay: ValuePayload,
        out: *mut Value,
    );

    #[never_safepoint]
    fn baml_rt_semaphore_admitted(held_hdr: ValueHeader, held_pay: ValuePayload) -> u8;

    #[never_safepoint]
    fn baml_rt_permit_release(
        worker: *mut OSWorker,
        permit_hdr: ValueHeader,
        permit_pay: ValuePayload,
    );

    // Atomic blocks
    #[anchored]
    fn baml_rt_sync_held(
        worker: *mut OSWorker,
        key_hdr: ValueHeader,
        key_pay: ValuePayload,
        out: *mut Value,
    );

    #[anchored]
    fn baml_rt_sync_enter(
        worker: *mut OSWorker,
        key_hdr: ValueHeader,
        key_pay: ValuePayload,
        out: *mut Value,
    );

    #[never_safepoint]
    fn baml_rt_sync_exit(worker: *mut OSWorker, key_hdr: ValueHeader, key_pay: ValuePayload);

    // Awaiting a native operation
    #[suspends(resumes_with(ValueHeader, ValuePayload))]
    #[declared_if(needs_native_async)]
    fn baml_rt_async_await(op_ptr: usize, shielded_flag: usize);
}

/// One declared function, as the backend declares it.
#[derive(Debug, Clone, Copy)]
pub struct RuntimeFunction {
    /// The symbol compiled code imports.
    pub name: &'static str,
    /// How the declaration spells what it takes and what compiled code
    /// receives, which is part of the [`RuntimeAbi`](crate::RuntimeAbi).
    pub signature: &'static str,
    pub parameters: &'static [AbiValue],
    /// What compiled code receives: what the function returns, or what the
    /// task is resumed with.
    pub returns: &'static [AbiValue],
    pub class: RuntimeFunctionClass,
}

/// How one argument or return value crosses the C calling convention.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AbiValue {
    pub class: AbiClass,
    pub size: usize,
    pub align: usize,
}

impl AbiValue {
    pub const fn of<T: AbiType>() -> Self {
        // A type of another size is not passed as its class says, whatever
        // its `AbiType` claims.
        assert!(
            size_of::<T>()
                == match T::CLASS {
                    AbiClass::I64 | AbiClass::F64 => 8,
                    AbiClass::I32 => 4,
                    AbiClass::I8 => 1,
                }
        );
        Self {
            class: T::CLASS,
            size: size_of::<T>(),
            align: align_of::<T>(),
        }
    }
}

/// What calling a runtime function can do to the task that calls it, which
/// decides how compiled code has to call it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeFunctionClass {
    /// May allocate, collect garbage or call back into BAML. Compiled code
    /// calls it through a stub that first records where the caller's frame
    /// is, so the collector can walk the stack.
    Anchored,
    /// Never collects garbage while a BAML frame is on the stack, and never
    /// suspends. Called directly, and not a safepoint.
    NeverSafepoint,
    /// A naked stub that switches to the scheduler. Called directly so that
    /// its frame sits right below the caller's, and is a safepoint. What
    /// compiled code receives is produced by the switch back, not by the
    /// Rust function, so its Rust signature returns nothing.
    Suspends,
}

/// What decides whether a conditional runtime function is declared.
#[derive(Debug, Clone, Copy)]
pub struct RuntimeConditions {
    /// The program awaits a native operation.
    pub needs_native_async: bool,
}

/// The register one argument or return value crosses the C calling
/// convention in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbiClass {
    /// A 64-bit integer register: a pointer, an index, or one word of a
    /// value.
    I64,
    /// A 32-bit integer.
    I32,
    /// An 8-bit integer: a `bool` or a small code. Zero-extended.
    I8,
    /// A 64-bit float.
    F64,
}

/// A type that crosses the C calling convention in one register.
///
/// Implementing this for a type is the statement that it is passed in a
/// register of that class. A type with no implementation, such as a
/// [`Value`] passed whole, cannot appear in the list.
pub trait AbiType {
    const CLASS: AbiClass;
}

impl<T> AbiType for *mut T {
    const CLASS: AbiClass = AbiClass::I64;
}
impl<T> AbiType for *const T {
    const CLASS: AbiClass = AbiClass::I64;
}
impl<T: ?Sized> AbiType for Option<ThinPtr<T>> {
    const CLASS: AbiClass = AbiClass::I64;
}
// A struct of one word with no padding, which every calling convention the
// backend targets passes as an integer of that size.
impl AbiType for ValueHeader {
    const CLASS: AbiClass = AbiClass::I64;
}
impl AbiType for ValuePayload {
    const CLASS: AbiClass = AbiClass::I64;
}
impl AbiType for usize {
    const CLASS: AbiClass = AbiClass::I64;
}
impl AbiType for u64 {
    const CLASS: AbiClass = AbiClass::I64;
}
impl AbiType for i64 {
    const CLASS: AbiClass = AbiClass::I64;
}
impl AbiType for u32 {
    const CLASS: AbiClass = AbiClass::I32;
}
impl AbiType for u8 {
    const CLASS: AbiClass = AbiClass::I8;
}
impl AbiType for bool {
    const CLASS: AbiClass = AbiClass::I8;
}
impl AbiType for f64 {
    const CLASS: AbiClass = AbiClass::F64;
}
