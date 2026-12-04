//! Pre-declared Cranelift function/data symbols, runtime helper imports,
//! anchor stubs, and read-only declaration snapshots for parallel codegen.

use baml_bcu::{FuncId, TypeDefId};
use bex2_heap_types::exports::{
    EXPORT_TABLE_SYMBOL, GLOBAL_COUNT_SYMBOL, PACK_DISPATCH_SYMBOL, PROGRAM_INIT_SYMBOL,
    STACK_MAPS_SYMBOL, UNWIND_TABLE_SYMBOL,
};
use cranelift_codegen::{
    ir::{self, AbiParam, Signature, types},
    isa::CallConv,
};
use cranelift_module::{DataId, FuncId as ClFuncId, Linkage, Module};
use rustc_hash::FxHashMap;

use crate::{
    CompileError,
    reach::{CallValAbi, CompiledFuncId, CompiledFuncSpec, ReachableSet},
};

type EmitResult<T> = Result<T, CompileError>;

/// One `baml_rt_*` runtime function paired with its C-ABI signature and an
/// optional generated Cranelift anchor stub (for runtime calls that take
/// `mutator` and may allocate, GC, or call back into BAML).
#[derive(Debug, Clone)]
pub(crate) struct RuntimeCallSpec {
    pub rt_func_id: ClFuncId,
    /// When `Some`, compiled BAML code calls this anchor stub instead of calling
    /// `rt_func_id` directly so `mutator.header.anchor_{sp,pc,fp}` is populated.
    pub anchor_func_id: Option<ClFuncId>,
    pub sig: Signature,
}

impl RuntimeCallSpec {
    /// Returns the function ID compiled BAML code should call.
    #[inline]
    pub(crate) const fn call_target(&self) -> ClFuncId {
        match self.anchor_func_id {
            Some(stub) => stub,
            None => self.rt_func_id,
        }
    }
}

/// All `baml_rt_*` C-ABI runtime helpers imported by compiled code.
#[derive(Debug, Clone)]
pub(crate) struct RuntimeFuncs {
    pub alloc: RuntimeCallSpec,
    pub alloc_instance: RuntimeCallSpec,
    pub alloc_string: RuntimeCallSpec,
    pub alloc_string_slice: RuntimeCallSpec,
    pub alloc_array: RuntimeCallSpec,
    pub alloc_map: RuntimeCallSpec,
    pub alloc_tuple: RuntimeCallSpec,
    pub alloc_closure: RuntimeCallSpec,
    pub alloc_cell: RuntimeCallSpec,
    pub alloc_bound_method: RuntimeCallSpec,
    pub collect: RuntimeCallSpec,
    pub safepoint_or_overflow: RuntimeCallSpec,
    pub safepoint_poll: RuntimeCallSpec,

    pub string_concat: RuntimeCallSpec,
    pub string_len: RuntimeCallSpec,
    pub string_byte_len: RuntimeCallSpec,
    pub string_slice: RuntimeCallSpec,
    pub string_eq: RuntimeCallSpec,
    pub string_to_utf8: RuntimeCallSpec,
    pub string_from_utf8: RuntimeCallSpec,
    pub value_to_string: RuntimeCallSpec,
    pub value_to_string_default: RuntimeCallSpec,

    pub bytes_from_raw: RuntimeCallSpec,
    pub bytes_zeroes: RuntimeCallSpec,
    pub bytes_concat: RuntimeCallSpec,
    pub bytes_slice: RuntimeCallSpec,
    pub bytes_to_string_lossy: RuntimeCallSpec,

    pub array_len: RuntimeCallSpec,
    pub array_get: RuntimeCallSpec,
    pub array_set: RuntimeCallSpec,
    pub array_push: RuntimeCallSpec,
    pub array_pop: RuntimeCallSpec,
    pub array_slice: RuntimeCallSpec,
    pub array_join: RuntimeCallSpec,
    pub array_reverse: RuntimeCallSpec,
    pub array_concat: RuntimeCallSpec,

    pub map_len: RuntimeCallSpec,
    pub map_has: RuntimeCallSpec,
    pub map_get_or_null: RuntimeCallSpec,
    pub map_get: RuntimeCallSpec,
    pub map_set: RuntimeCallSpec,
    pub map_remove: RuntimeCallSpec,
    pub map_keys: RuntimeCallSpec,
    pub map_values: RuntimeCallSpec,

    pub value_eq: RuntimeCallSpec,
    pub is_type: RuntimeCallSpec,
    pub virtual_call: RuntimeCallSpec,
    pub virtual_resolve: RuntimeCallSpec,
    pub virtual_field_get: RuntimeCallSpec,
    pub virtual_field_set: RuntimeCallSpec,

    pub throw: RuntimeCallSpec,
    pub rethrow: RuntimeCallSpec,
    pub panic: RuntimeCallSpec,

    pub println: RuntimeCallSpec,
    pub eprintln: RuntimeCallSpec,
    pub argv: RuntimeCallSpec,
    pub env_get: RuntimeCallSpec,
    pub exit: RuntimeCallSpec,

    pub fmod: RuntimeCallSpec,

    pub json_parse: RuntimeCallSpec,
    pub json_parse_structural: RuntimeCallSpec,
    pub json_stringify: RuntimeCallSpec,
    pub json_stringify_structural: RuntimeCallSpec,
    pub register_json_error_classes: RuntimeCallSpec,

    // ── Bigint operations ────────────────────────────────────────────────
    pub bigint_from_i64: RuntimeCallSpec,
    pub bigint_from_i128_parts: RuntimeCallSpec,
    pub bigint_binop: RuntimeCallSpec,
    pub bigint_cmp: RuntimeCallSpec,
    pub bigint_neg: RuntimeCallSpec,
    pub bigint_abs: RuntimeCallSpec,
    pub bigint_to_int: RuntimeCallSpec,

    // ── Concurrency & scheduler primitives ───────────────────────────────
    pub register_cancelled_class: RuntimeCallSpec,
    pub shield_enter: RuntimeCallSpec,
    pub shield_exit: RuntimeCallSpec,

    pub spawn_plan: RuntimeCallSpec,
    #[allow(dead_code)]
    pub spawn_simple: RuntimeCallSpec,
    pub await_slow: RuntimeCallSpec,
    pub await_any: RuntimeCallSpec,
    pub sleep: RuntimeCallSpec,
    pub sync_atomic_wait: RuntimeCallSpec,
    pub semaphore_wait_permit: RuntimeCallSpec,

    pub future_cancel: RuntimeCallSpec,
    pub future_is_settled: RuntimeCallSpec,
    pub future_is_cancelled: RuntimeCallSpec,
    pub future_is_result: RuntimeCallSpec,
    pub future_is_error: RuntimeCallSpec,
    pub future_state: RuntimeCallSpec,
    pub future_id: RuntimeCallSpec,

    pub cancel_token_new: RuntimeCallSpec,
    pub cancel_token_any: RuntimeCallSpec,
    pub cancel_token_cancel: RuntimeCallSpec,
    pub cancel_token_is_cancelled: RuntimeCallSpec,

    pub semaphore_new: RuntimeCallSpec,
    pub semaphore_capacity: RuntimeCallSpec,
    pub semaphore_active_count: RuntimeCallSpec,
    pub semaphore_queued_count: RuntimeCallSpec,
    pub semaphore_admit: RuntimeCallSpec,
    pub semaphore_admitted: RuntimeCallSpec,
    pub semaphore_permit: RuntimeCallSpec,
    pub semaphore_release_permit: RuntimeCallSpec,
    pub permit_release: RuntimeCallSpec,

    pub sync_held: RuntimeCallSpec,
    pub sync_enter: RuntimeCallSpec,
    pub sync_exit: RuntimeCallSpec,

    /// Optional `bex2_io` direct-poll async I/O symbols — ONLY declared when
    /// `reach.needs_io_runtime == true` so pure-compute / `spawn` / `sleep`
    /// objects never emit any `baml_io_*` or `baml_rt_async_*` references.
    pub io: Option<IoRuntimeFuncs>,
}

/// Optional `bex2_io` (`libbex2_io.a`) direct-poll C-ABI helper symbols.
#[derive(Debug, Clone)]
pub(crate) struct IoRuntimeFuncs {
    pub io_wait: RuntimeCallSpec,
    pub async_poll: RuntimeCallSpec,
    pub async_drop: RuntimeCallSpec,

    // baml.fs
    pub fs_open_start: RuntimeCallSpec,
    pub fs_read_start: RuntimeCallSpec,
    pub fs_write_start: RuntimeCallSpec,
    pub fs_write_bytes_start: RuntimeCallSpec,
    pub fs_exists_start: RuntimeCallSpec,
    pub fs_remove_start: RuntimeCallSpec,
    pub fs_size_start: RuntimeCallSpec,
    pub fs_mkdir_start: RuntimeCallSpec,
    pub fs_remove_dir_start: RuntimeCallSpec,
    pub fs_remove_dir_all_start: RuntimeCallSpec,
    pub fs_rename_start: RuntimeCallSpec,
    pub fs_canonicalize_start: RuntimeCallSpec,
    pub fs_file_read_start: RuntimeCallSpec,
    pub fs_file_bytes_start: RuntimeCallSpec,
    pub fs_file_write_some_start: RuntimeCallSpec,
    pub fs_file_flush_start: RuntimeCallSpec,
    pub fs_file_close_start: RuntimeCallSpec,
    pub fs_file_seek_from_start: RuntimeCallSpec,

    // baml.http
    pub http_fetch_start: RuntimeCallSpec,
    pub http_send_start: RuntimeCallSpec,
    pub http_response_text_start: RuntimeCallSpec,
    pub http_response_bytes_start: RuntimeCallSpec,
    pub http_response_new_start: RuntimeCallSpec,

    // baml.net
    pub net_tcp_connect_start: RuntimeCallSpec,
    pub net_tcp_read_start: RuntimeCallSpec,
    pub net_tcp_write_some_start: RuntimeCallSpec,
    pub net_tcp_close_start: RuntimeCallSpec,
    pub net_tcp_listener_bind_start: RuntimeCallSpec,
    pub net_tcp_listener_accept_start: RuntimeCallSpec,
    pub net_tcp_listener_close_start: RuntimeCallSpec,

    // baml.sys
    pub sys_shell_start: RuntimeCallSpec,
    pub sys_run_start: RuntimeCallSpec,
    pub sys_pid_start: RuntimeCallSpec,
    pub sys_current_dir_start: RuntimeCallSpec,
    pub sys_platform_start: RuntimeCallSpec,
}

impl RuntimeFuncs {
    /// Declares all `baml_rt_*` imports (and conditionally `baml_io_*` imports
    /// when `needs_io_runtime == true`) and their anchor stubs in `module`.
    pub(crate) fn declare<M: Module>(
        module: &mut M,
        c_conv: CallConv,
        needs_io_runtime: bool,
    ) -> EmitResult<Self> {
        fn decl_raw<M: Module>(
            module: &mut M,
            c_conv: CallConv,
            name: &'static str,
            params: &[ir::Type],
            rets: &[ir::Type],
            needs_anchor: bool,
        ) -> EmitResult<RuntimeCallSpec> {
            let mut sig = Signature::new(c_conv);
            for &p in params {
                sig.params.push(AbiParam::new(p));
            }
            for &r in rets {
                sig.returns.push(AbiParam::new(r));
            }
            let rt_func_id = module.declare_function(name, Linkage::Import, &sig)?;
            let anchor_func_id = if needs_anchor {
                let stub_name = format!("__baml_anchor_{name}");
                Some(module.declare_function(&stub_name, Linkage::Local, &sig)?)
            } else {
                None
            };
            Ok(RuntimeCallSpec {
                rt_func_id,
                anchor_func_id,
                sig,
            })
        }

        let p = types::I64;
        let i32_t = types::I32;
        let i8_t = types::I8;
        let f64_t = types::F64;

        // Naked `return_to_scheduler` stubs: NEVER wrapped in anchor stubs so
        // SwitchFrame sits directly below the compiled BAML caller frame!
        let spawn_plan = decl_raw(
            module,
            c_conv,
            "baml_rt_spawn_plan",
            &[p, p, p],
            &[p, p],
            false,
        )?;
        let spawn_simple = decl_raw(
            module,
            c_conv,
            "baml_rt_spawn_simple",
            &[p, p],
            &[p, p],
            false,
        )?;
        let await_slow = decl_raw(
            module,
            c_conv,
            "baml_rt_await_slow",
            &[p, p, p],
            &[p, p],
            false,
        )?;
        let await_any = decl_raw(
            module,
            c_conv,
            "baml_rt_await_any",
            &[p, p, p],
            &[p, p],
            false,
        )?;
        let sleep = decl_raw(module, c_conv, "baml_rt_sleep", &[p, p, p], &[p, p], false)?;
        let sync_atomic_wait = decl_raw(
            module,
            c_conv,
            "baml_rt_sync_atomic_wait",
            &[p, p, p],
            &[p, p],
            false,
        )?;
        let semaphore_wait_permit = decl_raw(
            module,
            c_conv,
            "baml_rt_semaphore_wait_permit",
            &[p, p, p],
            &[p, p],
            false,
        )?;

        let mut decl = |name: &'static str,
                        params: &[ir::Type],
                        ret: Option<ir::Type>,
                        needs_anchor: bool|
         -> EmitResult<RuntimeCallSpec> {
            let rets: &[ir::Type] = match &ret {
                Some(r) => std::slice::from_ref(r),
                None => &[],
            };
            decl_raw(module, c_conv, name, params, rets, needs_anchor)
        };

        Ok(Self {
            alloc: decl("baml_rt_alloc", &[p, p], Some(p), true)?,
            alloc_instance: decl("baml_rt_alloc_instance", &[p, p, p], None, true)?,
            alloc_string: decl("baml_rt_alloc_string", &[p, p, p, p], None, true)?,
            alloc_string_slice: decl(
                "baml_rt_alloc_string_slice",
                &[p, p, p, p, p, p],
                None,
                true,
            )?,
            alloc_array: decl("baml_rt_alloc_array", &[p, p, p, p], None, true)?,
            alloc_map: decl("baml_rt_alloc_map", &[p, p, p, p, p], None, true)?,
            alloc_tuple: decl("baml_rt_alloc_tuple", &[p, p, p, p], None, true)?,
            alloc_closure: decl(
                "baml_rt_alloc_closure",
                &[p, p, p, i32_t, p, p, p],
                None,
                true,
            )?,
            alloc_cell: decl("baml_rt_alloc_cell", &[p, p, p, p], None, true)?,
            alloc_bound_method: decl(
                "baml_rt_alloc_bound_method",
                &[p, p, i32_t, p, p, p],
                None,
                true,
            )?,
            collect: decl("baml_rt_collect", &[p], None, true)?,
            safepoint_or_overflow: decl("baml_rt_safepoint_or_overflow", &[p], None, true)?,
            safepoint_poll: decl("baml_rt_safepoint_poll", &[p], None, true)?,

            string_concat: decl("baml_rt_string_concat", &[p, p, p, p, p, p], None, true)?,
            string_len: decl("baml_rt_string_len", &[p, p], Some(p), false)?,
            string_byte_len: decl("baml_rt_string_byte_len", &[p, p], Some(p), false)?,
            string_slice: decl("baml_rt_string_slice", &[p, p, p, p, p, p], None, true)?,
            string_eq: decl("baml_rt_string_eq", &[p, p, p, p], Some(i8_t), false)?,
            string_to_utf8: decl("baml_rt_string_to_utf8", &[p, p, p, p], None, true)?,
            string_from_utf8: decl("baml_rt_string_from_utf8", &[p, p, p, p], None, true)?,
            value_to_string: decl("baml_rt_value_to_string", &[p, p, p, p], None, true)?,
            value_to_string_default: decl(
                "baml_rt_value_to_string_default",
                &[p, p, p, p],
                None,
                true,
            )?,

            bytes_from_raw: decl("baml_rt_bytes_from_raw", &[p, p, p, p], None, true)?,
            bytes_zeroes: decl("baml_rt_bytes_zeroes", &[p, p, p], None, true)?,
            bytes_concat: decl("baml_rt_bytes_concat", &[p, p, p, p, p, p], None, true)?,
            bytes_slice: decl("baml_rt_bytes_slice", &[p, p, p, p, p, p], None, true)?,
            bytes_to_string_lossy: decl(
                "baml_rt_bytes_to_string_lossy",
                &[p, p, p, p],
                None,
                true,
            )?,

            array_len: decl("baml_rt_array_len", &[p, p], Some(p), false)?,
            array_get: decl("baml_rt_array_get", &[p, p, p, p, p], None, true)?,
            array_set: decl("baml_rt_array_set", &[p, p, p, p, p, p], None, true)?,
            array_push: decl("baml_rt_array_push", &[p, p, p, p, p], None, true)?,
            array_pop: decl("baml_rt_array_pop", &[p, p, p, p], None, true)?,
            array_slice: decl("baml_rt_array_slice", &[p, p, p, p, p, p], None, true)?,
            array_join: decl("baml_rt_array_join", &[p, p, p, p, p, p], None, true)?,
            array_reverse: decl("baml_rt_array_reverse", &[p, p, p, p], None, true)?,
            array_concat: decl("baml_rt_array_concat", &[p, p, p, p, p, p], None, true)?,

            map_len: decl("baml_rt_map_len", &[p, p], Some(p), false)?,
            map_has: decl("baml_rt_map_has", &[p, p, p, p, p], Some(i8_t), true)?,
            map_get_or_null: decl("baml_rt_map_get_or_null", &[p, p, p, p, p, p], None, true)?,
            map_get: decl("baml_rt_map_get", &[p, p, p, p, p, p], None, true)?,
            map_set: decl("baml_rt_map_set", &[p, p, p, p, p, p, p], None, true)?,
            map_remove: decl("baml_rt_map_remove", &[p, p, p, p, p, p], None, true)?,
            map_keys: decl("baml_rt_map_keys", &[p, p, p, p], None, true)?,
            map_values: decl("baml_rt_map_values", &[p, p, p, p], None, true)?,

            value_eq: decl("baml_rt_value_eq", &[p, p, p, p, p], Some(i8_t), true)?,
            is_type: decl("baml_rt_is_type", &[p, p, p, p], Some(i8_t), true)?,
            virtual_call: decl(
                "baml_rt_virtual_call",
                &[p, p, p, p, i32_t, p, p, p],
                None,
                true,
            )?,
            virtual_resolve: decl(
                "baml_rt_virtual_resolve",
                &[p, p, p, p, i32_t],
                Some(p),
                true,
            )?,
            virtual_field_get: decl(
                "baml_rt_virtual_field_get",
                &[p, p, p, p, i32_t, p],
                None,
                true,
            )?,
            virtual_field_set: decl(
                "baml_rt_virtual_field_set",
                &[p, p, p, p, i32_t, p, p],
                None,
                true,
            )?,

            throw: decl("baml_rt_throw", &[p, p, p], None, true)?,
            rethrow: decl("baml_rt_rethrow", &[p, p, p, p, p], None, true)?,
            panic: decl("baml_rt_panic", &[p, p, p], None, true)?,

            println: decl("baml_rt_println", &[p, p, p], None, true)?,
            eprintln: decl("baml_rt_eprintln", &[p, p, p], None, true)?,
            argv: decl("baml_rt_argv", &[p, p], None, true)?,
            env_get: decl("baml_rt_env_get", &[p, p, p, p], None, true)?,
            exit: decl("baml_rt_exit", &[i32_t], None, false)?,

            fmod: decl("baml_rt_fmod", &[f64_t, f64_t], Some(f64_t), false)?,

            json_parse: decl("baml_rt_json_parse", &[p, p, p, p, p], None, true)?,
            json_parse_structural: decl(
                "baml_rt_json_parse_structural",
                &[p, p, p, p, p],
                None,
                true,
            )?,
            json_stringify: decl("baml_rt_json_stringify", &[p, p, p, p, p], None, true)?,
            json_stringify_structural: decl(
                "baml_rt_json_stringify_structural",
                &[p, p, p, p, p],
                None,
                true,
            )?,
            register_json_error_classes: decl(
                "baml_rt_register_json_error_classes",
                &[p, p, p, p],
                None,
                false,
            )?,

            bigint_from_i64: decl("baml_rt_bigint_from_i64", &[p, p, p], None, true)?,
            bigint_from_i128_parts: decl(
                "baml_rt_bigint_from_i128_parts",
                &[p, p, p, p],
                None,
                true,
            )?,
            bigint_binop: decl(
                "baml_rt_bigint_binop",
                &[p, i32_t, p, p, p, p, p],
                None,
                true,
            )?,
            bigint_cmp: decl("baml_rt_bigint_cmp", &[p, p, p, p], Some(p), false)?,
            bigint_neg: decl("baml_rt_bigint_neg", &[p, p, p, p], None, true)?,
            bigint_abs: decl("baml_rt_bigint_abs", &[p, p, p, p], None, true)?,
            bigint_to_int: decl("baml_rt_bigint_to_int", &[p, p, p], Some(p), true)?,

            register_cancelled_class: decl(
                "baml_rt_register_cancelled_class",
                &[p, p],
                None,
                false,
            )?,
            shield_enter: decl("baml_rt_shield_enter", &[p], None, false)?,
            shield_exit: decl("baml_rt_shield_exit", &[p], None, false)?,

            spawn_plan,
            spawn_simple,
            await_slow,
            await_any,
            sleep,
            sync_atomic_wait,
            semaphore_wait_permit,

            future_cancel: decl("baml_rt_future_cancel", &[p, p, p], Some(i8_t), false)?,
            future_is_settled: decl("baml_rt_future_is_settled", &[p, p], Some(i8_t), false)?,
            future_is_cancelled: decl("baml_rt_future_is_cancelled", &[p, p], Some(i8_t), false)?,
            future_is_result: decl("baml_rt_future_is_result", &[p, p], Some(i8_t), false)?,
            future_is_error: decl("baml_rt_future_is_error", &[p, p], Some(i8_t), false)?,
            future_state: decl("baml_rt_future_state", &[p, p, p, p, p], None, false)?,
            future_id: decl("baml_rt_future_id", &[p, p], Some(p), false)?,

            cancel_token_new: decl("baml_rt_cancel_token_new", &[p, p, p], None, true)?,
            cancel_token_any: decl("baml_rt_cancel_token_any", &[p, p, p, p, p], None, true)?,
            cancel_token_cancel: decl("baml_rt_cancel_token_cancel", &[p, p, p], Some(p), false)?,
            cancel_token_is_cancelled: decl(
                "baml_rt_cancel_token_is_cancelled",
                &[p, p],
                Some(i8_t),
                false,
            )?,

            semaphore_new: decl("baml_rt_semaphore_new", &[p, p, p, p, p], None, true)?,
            semaphore_capacity: decl("baml_rt_semaphore_capacity", &[p, p], Some(p), false)?,
            semaphore_active_count: decl(
                "baml_rt_semaphore_active_count",
                &[p, p],
                Some(p),
                false,
            )?,
            semaphore_queued_count: decl(
                "baml_rt_semaphore_queued_count",
                &[p, p],
                Some(p),
                false,
            )?,
            semaphore_admit: decl(
                "baml_rt_semaphore_admit_permit",
                &[p, p, p, p, p],
                None,
                true,
            )?,
            semaphore_admitted: decl("baml_rt_semaphore_admitted", &[p, p], Some(i8_t), false)?,
            semaphore_permit: decl("baml_rt_semaphore_permit", &[p, p, p, p, p], None, true)?,
            semaphore_release_permit: decl(
                "baml_rt_semaphore_release_permit",
                &[p, p, p],
                None,
                false,
            )?,
            permit_release: decl("baml_rt_permit_release", &[p, p, p], None, false)?,

            sync_held: decl("baml_rt_sync_held", &[p, p, p, p], None, true)?,
            sync_enter: decl("baml_rt_sync_enter", &[p, p, p, p], None, true)?,
            sync_exit: decl("baml_rt_sync_exit", &[p, p, p], None, false)?,

            io: if needs_io_runtime {
                let io_wait = decl_raw(module, c_conv, "baml_rt_io_wait", &[p, p], &[p, p], false)?;
                let mut decl_io = |name: &'static str,
                                   params: &[ir::Type],
                                   ret: Option<ir::Type>,
                                   needs_anchor: bool|
                 -> EmitResult<RuntimeCallSpec> {
                    let rets: &[ir::Type] = match &ret {
                        Some(r) => std::slice::from_ref(r),
                        None => &[],
                    };
                    decl_raw(module, c_conv, name, params, rets, needs_anchor)
                };
                Some(IoRuntimeFuncs {
                    io_wait,
                    async_poll: decl_io("baml_rt_async_poll", &[p, p, p], Some(p), true)?,
                    async_drop: decl_io("baml_rt_async_drop", &[p], None, false)?,

                    fs_open_start: decl_io("baml_io_fs_open_start", &[p; 8], Some(p), true)?,
                    fs_read_start: decl_io("baml_io_fs_read_start", &[p; 5], Some(p), true)?,
                    fs_write_start: decl_io("baml_io_fs_write_start", &[p; 6], Some(p), true)?,
                    fs_write_bytes_start: decl_io(
                        "baml_io_fs_write_bytes_start",
                        &[p; 6],
                        Some(p),
                        true,
                    )?,
                    fs_exists_start: decl_io("baml_io_fs_exists_start", &[p; 4], Some(p), true)?,
                    fs_remove_start: decl_io("baml_io_fs_remove_start", &[p; 4], Some(p), true)?,
                    fs_size_start: decl_io("baml_io_fs_size_start", &[p; 4], Some(p), true)?,
                    fs_mkdir_start: decl_io("baml_io_fs_mkdir_start", &[p; 6], Some(p), true)?,
                    fs_remove_dir_start: decl_io(
                        "baml_io_fs_remove_dir_start",
                        &[p; 4],
                        Some(p),
                        true,
                    )?,
                    fs_remove_dir_all_start: decl_io(
                        "baml_io_fs_remove_dir_all_start",
                        &[p; 4],
                        Some(p),
                        true,
                    )?,
                    fs_rename_start: decl_io("baml_io_fs_rename_start", &[p; 6], Some(p), true)?,
                    fs_canonicalize_start: decl_io(
                        "baml_io_fs_canonicalize_start",
                        &[p; 4],
                        Some(p),
                        true,
                    )?,
                    fs_file_read_start: decl_io(
                        "baml_io_fs_file_read_start",
                        &[p; 5],
                        Some(p),
                        true,
                    )?,
                    fs_file_bytes_start: decl_io(
                        "baml_io_fs_file_bytes_start",
                        &[p; 4],
                        Some(p),
                        true,
                    )?,
                    fs_file_write_some_start: decl_io(
                        "baml_io_fs_file_write_some_start",
                        &[p; 6],
                        Some(p),
                        true,
                    )?,
                    fs_file_flush_start: decl_io(
                        "baml_io_fs_file_flush_start",
                        &[p; 4],
                        Some(p),
                        true,
                    )?,
                    fs_file_close_start: decl_io(
                        "baml_io_fs_file_close_start",
                        &[p; 4],
                        Some(p),
                        true,
                    )?,
                    fs_file_seek_from_start: decl_io(
                        "baml_io_fs_file_seek_from_start",
                        &[p; 8],
                        Some(p),
                        true,
                    )?,

                    http_fetch_start: decl_io("baml_io_http_fetch_start", &[p; 10], Some(p), true)?,
                    http_send_start: decl_io("baml_io_http_send_start", &[p; 11], Some(p), true)?,
                    http_response_text_start: decl_io(
                        "baml_io_http_response_text_start",
                        &[p; 5],
                        Some(p),
                        true,
                    )?,
                    http_response_bytes_start: decl_io(
                        "baml_io_http_response_bytes_start",
                        &[p; 5],
                        Some(p),
                        true,
                    )?,
                    http_response_new_start: decl_io(
                        "baml_io_http_response_new_start",
                        &[p; 7],
                        Some(p),
                        true,
                    )?,

                    net_tcp_connect_start: decl_io(
                        "baml_io_net_tcp_connect_start",
                        &[p; 8],
                        Some(p),
                        true,
                    )?,
                    net_tcp_read_start: decl_io(
                        "baml_io_net_tcp_read_start",
                        &[p; 5],
                        Some(p),
                        true,
                    )?,
                    net_tcp_write_some_start: decl_io(
                        "baml_io_net_tcp_write_some_start",
                        &[p; 6],
                        Some(p),
                        true,
                    )?,
                    net_tcp_close_start: decl_io(
                        "baml_io_net_tcp_close_start",
                        &[p; 4],
                        Some(p),
                        true,
                    )?,
                    net_tcp_listener_bind_start: decl_io(
                        "baml_io_net_tcp_listener_bind_start",
                        &[p; 5],
                        Some(p),
                        true,
                    )?,
                    net_tcp_listener_accept_start: decl_io(
                        "baml_io_net_tcp_listener_accept_start",
                        &[p; 5],
                        Some(p),
                        true,
                    )?,
                    net_tcp_listener_close_start: decl_io(
                        "baml_io_net_tcp_listener_close_start",
                        &[p; 4],
                        Some(p),
                        true,
                    )?,

                    sys_shell_start: decl_io("baml_io_sys_shell_start", &[p; 9], Some(p), true)?,
                    sys_run_start: decl_io("baml_io_sys_run_start", &[p; 11], Some(p), true)?,
                    sys_pid_start: decl_io("baml_io_sys_pid_start", &[p], Some(p), true)?,
                    sys_current_dir_start: decl_io(
                        "baml_io_sys_current_dir_start",
                        &[p; 2],
                        Some(p),
                        true,
                    )?,
                    sys_platform_start: decl_io("baml_io_sys_platform_start", &[p], Some(p), true)?,
                })
            } else {
                None
            },
        })
    }

    /// Returns all [`RuntimeCallSpec`]s that require an anchor stub, in deterministic order.
    pub(crate) fn anchor_specs(&self) -> Vec<&RuntimeCallSpec> {
        let all = [
            &self.alloc,
            &self.alloc_instance,
            &self.alloc_string,
            &self.alloc_string_slice,
            &self.alloc_array,
            &self.alloc_map,
            &self.alloc_tuple,
            &self.alloc_closure,
            &self.alloc_cell,
            &self.alloc_bound_method,
            &self.collect,
            &self.safepoint_or_overflow,
            &self.safepoint_poll,
            &self.string_concat,
            &self.string_len,
            &self.string_byte_len,
            &self.string_slice,
            &self.string_eq,
            &self.string_to_utf8,
            &self.string_from_utf8,
            &self.value_to_string,
            &self.value_to_string_default,
            &self.bytes_from_raw,
            &self.bytes_zeroes,
            &self.bytes_concat,
            &self.bytes_slice,
            &self.bytes_to_string_lossy,
            &self.array_len,
            &self.array_get,
            &self.array_set,
            &self.array_push,
            &self.array_pop,
            &self.array_slice,
            &self.array_join,
            &self.array_reverse,
            &self.array_concat,
            &self.map_len,
            &self.map_has,
            &self.map_get_or_null,
            &self.map_get,
            &self.map_set,
            &self.map_remove,
            &self.map_keys,
            &self.map_values,
            &self.value_eq,
            &self.is_type,
            &self.virtual_call,
            &self.virtual_resolve,
            &self.virtual_field_get,
            &self.virtual_field_set,
            &self.throw,
            &self.rethrow,
            &self.panic,
            &self.println,
            &self.eprintln,
            &self.argv,
            &self.env_get,
            &self.exit,
            &self.fmod,
            &self.json_parse,
            &self.json_parse_structural,
            &self.json_stringify,
            &self.json_stringify_structural,
            &self.bigint_from_i64,
            &self.bigint_from_i128_parts,
            &self.bigint_binop,
            &self.bigint_cmp,
            &self.bigint_neg,
            &self.bigint_abs,
            &self.bigint_to_int,
            &self.cancel_token_new,
            &self.cancel_token_any,
            &self.semaphore_new,
            &self.semaphore_admit,
            &self.semaphore_permit,
            &self.sync_held,
            &self.sync_enter,
        ];
        let mut specs: Vec<&RuntimeCallSpec> = all
            .into_iter()
            .filter(|s| s.anchor_func_id.is_some())
            .collect();
        if let Some(io) = &self.io {
            let io_all = [
                &io.async_poll,
                &io.fs_open_start,
                &io.fs_read_start,
                &io.fs_write_start,
                &io.fs_write_bytes_start,
                &io.fs_exists_start,
                &io.fs_remove_start,
                &io.fs_size_start,
                &io.fs_mkdir_start,
                &io.fs_remove_dir_start,
                &io.fs_remove_dir_all_start,
                &io.fs_rename_start,
                &io.fs_canonicalize_start,
                &io.fs_file_read_start,
                &io.fs_file_bytes_start,
                &io.fs_file_write_some_start,
                &io.fs_file_flush_start,
                &io.fs_file_close_start,
                &io.fs_file_seek_from_start,
                &io.http_fetch_start,
                &io.http_send_start,
                &io.http_response_text_start,
                &io.http_response_bytes_start,
                &io.http_response_new_start,
                &io.net_tcp_connect_start,
                &io.net_tcp_read_start,
                &io.net_tcp_write_some_start,
                &io.net_tcp_close_start,
                &io.net_tcp_listener_bind_start,
                &io.net_tcp_listener_accept_start,
                &io.net_tcp_listener_close_start,
                &io.sys_shell_start,
                &io.sys_run_start,
                &io.sys_pid_start,
                &io.sys_current_dir_start,
                &io.sys_platform_start,
            ];
            specs.extend(io_all.into_iter().filter(|s| s.anchor_func_id.is_some()));
        }
        specs
    }
}

/// Pre-declared C-ABI hook adapter function IDs for a reachable class.
#[derive(Debug, Clone, Default)]
pub(crate) struct ClassHookFuncs {
    pub from_json: Option<(FuncId, ClFuncId)>,
    pub to_json: Option<(FuncId, ClFuncId)>,
    pub eq: Option<(FuncId, ClFuncId)>,
    pub to_string: Option<(FuncId, ClFuncId)>,
    pub cleanup: Option<(FuncId, ClFuncId)>,
}

/// Read-only snapshot of every declared Cranelift function and data symbol so
/// parallel rayon workers can lower MIR to CLIF without locking `ObjectModule`.
#[derive(Debug, Clone)]
pub(crate) struct SymbolDecls {
    pub funcs: FxHashMap<ClFuncId, (Signature, bool)>,
    pub data_colocated: FxHashMap<DataId, bool>,
}

impl SymbolDecls {
    /// Imports `cl_func_id` into `func` matching `ObjectModule::declare_func_in_func`.
    pub(crate) fn import_func_in_func(
        &self,
        cl_func_id: ClFuncId,
        func: &mut ir::Function,
    ) -> ir::FuncRef {
        let (sig, colocated) = &self.funcs[&cl_func_id];
        let sig_ref = func.import_signature(sig.clone());
        let user_ref = func.declare_imported_user_function(ir::UserExternalName {
            namespace: 0,
            index: cl_func_id.as_u32(),
        });
        func.import_function(ir::ExtFuncData {
            name: ir::ExternalName::user(user_ref),
            signature: sig_ref,
            colocated: *colocated,
            patchable: false,
        })
    }

    /// Imports `data_id` into `func` matching `ObjectModule::declare_data_in_func`.
    pub(crate) fn import_data_in_func(
        &self,
        data_id: DataId,
        func: &mut ir::Function,
    ) -> ir::GlobalValue {
        let colocated = self.data_colocated[&data_id];
        let user_ref = func.declare_imported_user_function(ir::UserExternalName {
            namespace: 1,
            index: data_id.as_u32(),
        });
        func.create_global_value(ir::GlobalValueData::Symbol {
            name: ir::ExternalName::user(user_ref),
            offset: ir::immediates::Imm64::new(0),
            colocated,
            tls: false,
        })
    }
}

/// Complete table of pre-declared Cranelift symbols for one compilation unit.
#[derive(Debug, Clone)]
pub(crate) struct CompiledSymbols {
    pub c_conv: CallConv,
    pub runtime: RuntimeFuncs,

    /// Internal BAML compiled function IDs, parallel to `reach.funcs`.
    pub internal_funcs: Vec<ClFuncId>,
    /// Uniform C-ABI `TrampolineFn` per `CompiledFuncId` that needs one.
    pub trampolines: FxHashMap<CompiledFuncId, ClFuncId>,
    /// Static `RawFunctionObject` `.rodata` per first-class `FuncId`.
    pub raw_func_data: FxHashMap<FuncId, DataId>,

    /// Static `StringObject` `.rodata` parallel to `reach.strings`.
    pub string_data: Vec<DataId>,
    /// Static `ClassObject` `.rodata` for every reachable class or enum.
    pub class_data: FxHashMap<TypeDefId, DataId>,
    /// Static `EnumVariantObject` `.rodata` per `(enum_type_def_id, variant_idx)`.
    pub enum_variant_data: FxHashMap<(TypeDefId, u32), DataId>,
    /// Static `InterfaceObject` `.rodata` for every reachable interface.
    pub interface_data: FxHashMap<TypeDefId, DataId>,
    /// Static `TypeObject` `.rodata` parallel to `reach.static_types`.
    pub type_data: Vec<DataId>,

    /// Class hook C-ABI adapter functions per class.
    pub class_hook_funcs: FxHashMap<TypeDefId, ClassHookFuncs>,

    /// Exported `baml_program_init` function.
    pub program_init_fn: ClFuncId,
    /// Exported `.rodata` root symbols.
    pub export_table_data: DataId,
    pub pack_dispatch_data: DataId,
    pub stack_maps_data: DataId,
    pub unwind_table_data: DataId,
    pub global_count_data: DataId,

    /// Read-only declaration snapshot for parallel workers.
    pub decls: SymbolDecls,
}

/// Builds the internal BAML calling convention signature (`CallConv::Tail`):
/// `([closure_ptr: I64 if is_closure], targ0_hdr, targ0_pay, ..., param0.., ...) -> ret`.
///
/// `mutator` is carried in the target pinned register (`x21` on `AArch64`, `r15` on `x86_64`).
pub(crate) fn internal_baml_sig(spec: &CompiledFuncSpec) -> Signature {
    let mut sig = Signature::new(CallConv::Tail);
    if spec.is_closure {
        sig.params.push(AbiParam::new(types::I64)); // closure_ptr
    }
    for _ in 0..spec.type_arity {
        sig.params.push(AbiParam::new(types::I64)); // type_arg_hdr
        sig.params.push(AbiParam::new(types::I64)); // type_arg_pay
    }
    debug_assert_eq!(spec.param_abis.len(), spec.arity);
    for &abi in &spec.param_abis {
        match abi {
            CallValAbi::Boxed => {
                sig.params.push(AbiParam::new(types::I64)); // arg_hdr
                sig.params.push(AbiParam::new(types::I64)); // arg_pay
            }
            CallValAbi::Int => {
                sig.params.push(AbiParam::new(types::I64));
            }
            CallValAbi::Float => {
                sig.params.push(AbiParam::new(types::F64));
            }
            CallValAbi::Bool => {
                sig.params.push(AbiParam::new(types::I8));
            }
        }
    }
    match spec.ret_abi {
        CallValAbi::Boxed => {
            sig.returns.push(AbiParam::new(types::I64)); // ret_hdr
            sig.returns.push(AbiParam::new(types::I64)); // ret_pay
        }
        CallValAbi::Int => {
            sig.returns.push(AbiParam::new(types::I64));
        }
        CallValAbi::Float => {
            sig.returns.push(AbiParam::new(types::F64));
        }
        CallValAbi::Bool => {
            sig.returns.push(AbiParam::new(types::I8));
        }
    }
    sig
}

/// Uniform C-ABI `TrampolineFn` signature:
/// `(mutator: *mut c_void, args: *const Value, argc: usize, out: *mut Value)`.
pub(crate) fn trampoline_sig(c_conv: CallConv) -> Signature {
    let mut sig = Signature::new(c_conv);
    sig.params.push(AbiParam::new(types::I64));
    sig.params.push(AbiParam::new(types::I64));
    sig.params.push(AbiParam::new(types::I64));
    sig.params.push(AbiParam::new(types::I64));
    sig
}

/// C-ABI signature for `FromJsonFn`, `ToJsonFn`, and `ToStringFn`:
/// `(mutator: *mut c_void, val_hdr: usize, val_pay: usize, out: *mut Value)`.
pub(crate) fn unary_hook_sig(c_conv: CallConv) -> Signature {
    let mut sig = Signature::new(c_conv);
    sig.params.push(AbiParam::new(types::I64));
    sig.params.push(AbiParam::new(types::I64));
    sig.params.push(AbiParam::new(types::I64));
    sig.params.push(AbiParam::new(types::I64));
    sig
}

/// C-ABI signature for `EqFn`:
/// `(mutator: *mut c_void, lhs_hdr: usize, lhs_pay: usize, rhs_hdr: usize, rhs_pay: usize, out: *mut Value)`.
pub(crate) fn eq_hook_sig(c_conv: CallConv) -> Signature {
    let mut sig = Signature::new(c_conv);
    for _ in 0..6 {
        sig.params.push(AbiParam::new(types::I64));
    }
    sig
}

/// C-ABI signature for `CleanupFn`: `(mutator: *mut c_void, obj: *mut u8)`.
pub(crate) fn cleanup_hook_sig(c_conv: CallConv) -> Signature {
    let mut sig = Signature::new(c_conv);
    sig.params.push(AbiParam::new(types::I64));
    sig.params.push(AbiParam::new(types::I64));
    sig
}

/// C-ABI signature for `baml_program_init`: `(mutator: *mut c_void)`.
pub(crate) fn program_init_sig(c_conv: CallConv) -> Signature {
    let mut sig = Signature::new(c_conv);
    sig.params.push(AbiParam::new(types::I64));
    sig
}

impl CompiledSymbols {
    /// Pre-declares all functions and static data symbols in deterministic order.
    pub(crate) fn declare<M: Module>(
        module: &mut M,
        program: &baml_mir_linker::LinkedMirProgram,
        reach: &ReachableSet,
        c_conv: CallConv,
        colocated: bool,
    ) -> EmitResult<Self> {
        let runtime = RuntimeFuncs::declare(module, c_conv, reach.needs_io_runtime)?;

        // 1. Internal compiled BAML functions.
        let mut internal_funcs = Vec::with_capacity(reach.funcs.len());
        for spec in &reach.funcs {
            let sig = internal_baml_sig(spec);
            let cl_id = module.declare_function(&spec.symbol_name, Linkage::Local, &sig)?;
            internal_funcs.push(cl_id);
        }

        // 2. Uniform C-ABI trampolines.
        let t_sig = trampoline_sig(c_conv);
        let mut trampolines = FxHashMap::default();
        for &cfid in &reach.trampoline_funcs {
            let spec = &reach.funcs[cfid.as_usize()];
            let sym = format!("__baml_trampoline_{}", spec.id.0);
            let cl_id = module.declare_function(&sym, Linkage::Local, &t_sig)?;
            trampolines.insert(cfid, cl_id);
        }

        // 3. Static RawFunctionObjects.
        let mut raw_func_data = FxHashMap::default();
        for &fid in &reach.raw_func_values {
            let sym = format!("__baml_rawfn_{}", fid.raw());
            let did = module.declare_data(&sym, Linkage::Local, false, false)?;
            raw_func_data.insert(fid, did);
        }

        // 4. Class hook adapters (FromJson, ToJson, Eq, ToString, Cleanup).
        let u_sig = unary_hook_sig(c_conv);
        let e_sig = eq_hook_sig(c_conv);
        let c_sig = cleanup_hook_sig(c_conv);
        let mut class_hook_funcs = FxHashMap::default();
        for &tid in &reach.types {
            let Some(hooks) = reach.class_hooks.get(&tid) else {
                continue;
            };
            let mut cf = ClassHookFuncs::default();
            if let Some(fid) = hooks.from_json
                && reach.compiled_func_id(fid).is_some()
            {
                let sym = format!("__baml_hook_from_json_{}", tid.raw());
                cf.from_json = Some((fid, module.declare_function(&sym, Linkage::Local, &u_sig)?));
            }
            if let Some(fid) = hooks.to_json
                && reach.compiled_func_id(fid).is_some()
            {
                let sym = format!("__baml_hook_to_json_{}", tid.raw());
                cf.to_json = Some((fid, module.declare_function(&sym, Linkage::Local, &u_sig)?));
            }
            if let Some(fid) = hooks.eq
                && reach.compiled_func_id(fid).is_some()
            {
                let sym = format!("__baml_hook_eq_{}", tid.raw());
                cf.eq = Some((fid, module.declare_function(&sym, Linkage::Local, &e_sig)?));
            }
            if let Some(fid) = hooks.to_string
                && reach.compiled_func_id(fid).is_some()
            {
                let sym = format!("__baml_hook_to_string_{}", tid.raw());
                cf.to_string = Some((fid, module.declare_function(&sym, Linkage::Local, &u_sig)?));
            }
            if let Some(fid) = hooks.cleanup
                && reach.compiled_func_id(fid).is_some()
            {
                let sym = format!("__baml_hook_cleanup_{}", tid.raw());
                cf.cleanup = Some((fid, module.declare_function(&sym, Linkage::Local, &c_sig)?));
            }
            class_hook_funcs.insert(tid, cf);
        }

        // 5. Static strings.
        let mut string_data = Vec::with_capacity(reach.strings.len());
        for i in 0..reach.strings.len() {
            let sym = format!("__baml_str_{i}");
            let did = module.declare_data(&sym, Linkage::Local, false, false)?;
            string_data.push(did);
        }

        // 6. Static ClassObjects, EnumVariantObjects, and InterfaceObjects.
        let mut class_data = FxHashMap::default();
        let mut enum_variant_data = FxHashMap::default();
        let mut interface_data = FxHashMap::default();
        for &tid in &reach.types {
            let (_, td) = program.type_def(tid);
            match &td.decl {
                baml_bcu::LocalTypeDecl::Class(_) => {
                    let sym = format!("__baml_class_{}", tid.raw());
                    let did = module.declare_data(&sym, Linkage::Local, false, false)?;
                    class_data.insert(tid, did);
                }
                baml_bcu::LocalTypeDecl::Enum(en) => {
                    let sym = format!("__baml_enum_{}", tid.raw());
                    let did = module.declare_data(&sym, Linkage::Local, false, false)?;
                    class_data.insert(tid, did);
                    for v_idx in 0..en.variants.len() {
                        let v_idx_u32 = u32::try_from(v_idx).expect("variant count fits u32");
                        let vsym = format!("__baml_enum_{}_v_{v_idx_u32}", tid.raw());
                        let vdid = module.declare_data(&vsym, Linkage::Local, false, false)?;
                        enum_variant_data.insert((tid, v_idx_u32), vdid);
                    }
                }
                baml_bcu::LocalTypeDecl::Interface(_) => {
                    let sym = format!("__baml_iface_{}", tid.raw());
                    let did = module.declare_data(&sym, Linkage::Local, false, false)?;
                    interface_data.insert(tid, did);
                }
                baml_bcu::LocalTypeDecl::RecursiveTypeAlias { .. } => {}
            }
        }

        // 7. Static deduplicated TypeObjects.
        let mut type_data = Vec::with_capacity(reach.static_types.len());
        for i in 0..reach.static_types.len() {
            let sym = format!("__baml_ty_{i}");
            let did = module.declare_data(&sym, Linkage::Local, false, false)?;
            type_data.push(did);
        }

        // 8. Exported entry symbols.
        let init_sig = program_init_sig(c_conv);
        let program_init_fn =
            module.declare_function(PROGRAM_INIT_SYMBOL, Linkage::Export, &init_sig)?;
        let export_table_data =
            module.declare_data(EXPORT_TABLE_SYMBOL, Linkage::Export, false, false)?;
        let pack_dispatch_data =
            module.declare_data(PACK_DISPATCH_SYMBOL, Linkage::Export, false, false)?;
        let stack_maps_data =
            module.declare_data(STACK_MAPS_SYMBOL, Linkage::Export, false, false)?;
        let unwind_table_data =
            module.declare_data(UNWIND_TABLE_SYMBOL, Linkage::Export, false, false)?;
        let global_count_data =
            module.declare_data(GLOBAL_COUNT_SYMBOL, Linkage::Export, false, false)?;

        // Snapshot all declarations into a read-only table for parallel workers.
        let mut funcs_snap = FxHashMap::default();
        for (fid, decl) in module.declarations().get_functions() {
            funcs_snap.insert(
                fid,
                (decl.signature.clone(), colocated && decl.linkage.is_final()),
            );
        }
        let mut data_snap = FxHashMap::default();
        for (did, decl) in module.declarations().get_data_objects() {
            data_snap.insert(did, colocated && decl.linkage.is_final());
        }

        Ok(Self {
            c_conv,
            runtime,
            internal_funcs,
            trampolines,
            raw_func_data,
            string_data,
            class_data,
            enum_variant_data,
            interface_data,
            type_data,
            class_hook_funcs,
            program_init_fn,
            export_table_data,
            pack_dispatch_data,
            stack_maps_data,
            unwind_table_data,
            global_count_data,
            decls: SymbolDecls {
                funcs: funcs_snap,
                data_colocated: data_snap,
            },
        })
    }

    #[inline]
    pub(crate) fn internal_func_id(&self, cfid: CompiledFuncId) -> ClFuncId {
        self.internal_funcs[cfid.as_usize()]
    }
}
