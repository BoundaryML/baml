//! Pre-declared Cranelift function/data symbols, runtime helper imports,
//! anchor stubs, and read-only declaration snapshots for parallel codegen.

use baml_bcu::{FuncId, LocalTypeDecl, TypeDefId};
use baml_mir_linker::{LinkedMirProgram, PackageIdx, PackageKind};
use bex2_abi::{
    EXPORT_TABLE_SYMBOL, GLOBAL_COUNT_SYMBOL, PACK_DISPATCH_SYMBOL, PROGRAM_INIT_SYMBOL,
    STACK_MAPS_SYMBOL, STATIC_FN_PTRS_SYMBOL, STATIC_META_SYMBOL, STATIC_TABLES_SYMBOL,
    UNWIND_TABLE_SYMBOL,
};
use bex2_heap_types::SmallStringObject;
use cranelift_codegen::{
    ir::{self, AbiParam, Signature, types},
    isa::CallConv,
};
use cranelift_module::{DataId, FuncId as CraneliftFuncId, Linkage, Module};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    CompileError,
    reach::{
        Bep092CallAbi, Bep092ScalarKind, CallValAbi, CompiledFuncId, CompiledFuncSpec, ReachableSet,
    },
    rodata::{self, StaticMetadataPlan},
};

type EmitResult<T> = Result<T, CompileError>;

/// One `baml_rt_*` runtime function paired with its C-ABI signature and an
/// optional generated Cranelift anchor stub (for runtime calls that take
/// `mutator` and may allocate, GC, or call back into BAML).
#[derive(Debug, Clone)]
pub(crate) struct RuntimeCallSpec {
    pub rt_func_id: CraneliftFuncId,
    /// When `Some`, compiled BAML code calls this anchor stub instead of calling
    /// `rt_func_id` directly so `mutator.header.anchor_{sp,pc,fp}` is populated.
    pub anchor_func_id: Option<CraneliftFuncId>,
    pub sig: Signature,
}

impl RuntimeCallSpec {
    /// Returns the function ID compiled BAML code should call.
    #[inline]
    pub(crate) const fn call_target(&self) -> CraneliftFuncId {
        match self.anchor_func_id {
            Some(stub) => stub,
            None => self.rt_func_id,
        }
    }
}

/// All `baml_rt_*` C-ABI runtime helpers imported by compiled code.
#[derive(Debug, Clone)]
pub(crate) struct RuntimeFuncs {
    pub init_static_metadata: RuntimeCallSpec,
    pub alloc: RuntimeCallSpec,
    pub alloc_instance: RuntimeCallSpec,
    pub alloc_string: RuntimeCallSpec,
    pub alloc_array: RuntimeCallSpec,
    pub alloc_map: RuntimeCallSpec,
    pub alloc_tuple: RuntimeCallSpec,
    pub alloc_closure: RuntimeCallSpec,
    pub alloc_cell: RuntimeCallSpec,
    pub alloc_bound_method: RuntimeCallSpec,
    pub safepoint_or_overflow: RuntimeCallSpec,
    pub safepoint_poll: RuntimeCallSpec,
    pub driver_resume: RuntimeCallSpec,

    pub string_concat: RuntimeCallSpec,
    pub string_len: RuntimeCallSpec,
    pub string_byte_len: RuntimeCallSpec,
    pub string_slice: RuntimeCallSpec,
    pub string_chars: RuntimeCallSpec,
    pub string_eq: RuntimeCallSpec,
    pub string_cmp: RuntimeCallSpec,
    pub string_to_utf8: RuntimeCallSpec,
    pub string_from_utf8: RuntimeCallSpec,
    pub value_to_string: RuntimeCallSpec,
    pub value_to_string_default: RuntimeCallSpec,
    pub stack_trace_to_string: RuntimeCallSpec,
    pub error_context_to_string: RuntimeCallSpec,

    pub bytes_from_raw: RuntimeCallSpec,
    pub bytes_zeroes: RuntimeCallSpec,
    pub bytes_concat: RuntimeCallSpec,
    pub bytes_slice: RuntimeCallSpec,
    pub bytes_to_string_lossy: RuntimeCallSpec,
    pub bytes_sort: RuntimeCallSpec,

    pub array_get: RuntimeCallSpec,
    pub array_set: RuntimeCallSpec,
    pub array_push: RuntimeCallSpec,
    pub task_report: RuntimeCallSpec,
    pub task_stack: RuntimeCallSpec,
    pub array_pop: RuntimeCallSpec,
    pub array_clear: RuntimeCallSpec,
    pub array_slice: RuntimeCallSpec,
    pub array_join: RuntimeCallSpec,
    pub array_reverse: RuntimeCallSpec,
    pub array_concat: RuntimeCallSpec,
    pub array_filled: RuntimeCallSpec,
    pub array_is_primitive: RuntimeCallSpec,
    pub cleanup_begin: RuntimeCallSpec,
    pub array_primitive_sort: RuntimeCallSpec,
    pub array_remove_at: RuntimeCallSpec,
    pub array_insert: RuntimeCallSpec,
    pub array_splice: RuntimeCallSpec,

    pub map_has: RuntimeCallSpec,
    pub map_get_or_null: RuntimeCallSpec,
    pub map_get: RuntimeCallSpec,
    pub map_set: RuntimeCallSpec,
    pub map_remove: RuntimeCallSpec,
    pub map_clear: RuntimeCallSpec,
    pub map_entries: RuntimeCallSpec,
    pub map_entry_at: RuntimeCallSpec,
    pub map_get_or_insert: RuntimeCallSpec,

    pub value_eq: RuntimeCallSpec,
    pub compare_structural_default: RuntimeCallSpec,
    pub hash_structural_default: RuntimeCallSpec,
    pub dispatch_binary_op: RuntimeCallSpec,
    pub deep_copy: RuntimeCallSpec,
    pub is_truthy: RuntimeCallSpec,
    pub is_type: RuntimeCallSpec,
    pub eval_type_template: RuntimeCallSpec,
    pub current_package: RuntimeCallSpec,
    pub call_any_prepare: RuntimeCallSpec,
    pub call_value_prepare: RuntimeCallSpec,
    pub call_any_check_ret: RuntimeCallSpec,
    pub alloc_realized_func: RuntimeCallSpec,
    pub callable_type_args: RuntimeCallSpec,
    pub make_virtual_func: RuntimeCallSpec,
    pub make_virtual_bound_method: RuntimeCallSpec,
    pub alloc_bound_method_typed: RuntimeCallSpec,
    pub specialize_callable: RuntimeCallSpec,
    pub satisfies_bound: RuntimeCallSpec,
    pub virtual_resolve: RuntimeCallSpec,
    pub virtual_field_get: RuntimeCallSpec,
    pub virtual_field_set: RuntimeCallSpec,

    pub throw: RuntimeCallSpec,
    pub rethrow: RuntimeCallSpec,
    pub preserve_error_context: RuntimeCallSpec,
    pub trap: RuntimeCallSpec,
    pub unimplemented_native_stdlib: RuntimeCallSpec,

    pub eprintln: RuntimeCallSpec,

    pub fmod: RuntimeCallSpec,

    pub json_parse: RuntimeCallSpec,
    pub json_to: RuntimeCallSpec,
    pub json_stringify: RuntimeCallSpec,
    pub json_from: RuntimeCallSpec,

    // ── Bigint operations ────────────────────────────────────────────────
    pub bigint_from_i64: RuntimeCallSpec,
    pub bigint_from_le_bytes: RuntimeCallSpec,
    pub bigint_binop: RuntimeCallSpec,
    pub bigint_cmp: RuntimeCallSpec,
    pub bigint_neg: RuntimeCallSpec,

    // ── Concurrency & scheduler primitives ───────────────────────────────
    pub shield_enter: RuntimeCallSpec,
    pub shield_exit: RuntimeCallSpec,

    pub spawn_closure: RuntimeCallSpec,
    pub spawn_plan_direct: RuntimeCallSpec,
    pub yield_task: RuntimeCallSpec,
    pub await_slow: RuntimeCallSpec,
    pub await_any: RuntimeCallSpec,
    pub sleep: RuntimeCallSpec,
    pub collect_garbage: RuntimeCallSpec,
    pub sync_atomic_wait: RuntimeCallSpec,
    pub semaphore_wait_permit: RuntimeCallSpec,
    pub channel_wait: RuntimeCallSpec,

    pub future_cancel: RuntimeCallSpec,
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
    pub permit_release: RuntimeCallSpec,

    pub sync_held: RuntimeCallSpec,
    pub sync_enter: RuntimeCallSpec,
    pub sync_exit: RuntimeCallSpec,

    pub channel_new: RuntimeCallSpec,
    pub channel_try_send_fast: RuntimeCallSpec,
    pub channel_try_recv_fast: RuntimeCallSpec,
    pub channel_close: RuntimeCallSpec,
    pub channel_is_closed: RuntimeCallSpec,
    pub channel_len: RuntimeCallSpec,
    pub channel_capacity: RuntimeCallSpec,
    pub channel_deadline_ns: RuntimeCallSpec,
    pub channel_last_status: RuntimeCallSpec,

    pub task_id_current: RuntimeCallSpec,
    pub task_id_eq: RuntimeCallSpec,
    pub task_id_hash: RuntimeCallSpec,
    pub task_id_to_string: RuntimeCallSpec,

    /// Optional BEP-092 async C-ABI hooks exported by `bex2_runtime/src/native_abi.rs`.
    pub native_abi: Option<NativeAbiRuntimeFuncs>,
}

/// Optional BEP-092 async C-ABI hooks exported by `bex2_scheduler` / `bex2_runtime`.
#[derive(Debug, Clone)]
pub(crate) struct NativeAbiRuntimeFuncs {
    /// Stack-safe naked stub switching to `OSWorker.scheduler_sp` before polling.
    pub async_await: RuntimeCallSpec,
}

/// Constructs a C-ABI [`AbiParam`], attaching `uext` (`ArgumentExtension::Uext`)
/// to `types::I8` (`bool`) parameters and returns so upper register bits are
/// zero-extended across the C/Rust boundary (`NB-79`).
#[inline]
fn c_abi_param(ty: ir::Type) -> AbiParam {
    if ty == types::I8 {
        AbiParam::new(ty).uext()
    } else {
        AbiParam::new(ty)
    }
}

impl RuntimeFuncs {
    /// Declares all `baml_rt_*` imports (and conditionally `baml_native_rt_*`
    /// async hooks) and their anchor stubs in `module`.
    pub(crate) fn declare<M: Module>(
        module: &mut M,
        c_conv: CallConv,
        needs_native_async: bool,
    ) -> EmitResult<Self> {
        fn decl_raw<M: Module>(
            module: &mut M,
            c_conv: CallConv,
            name: &str,
            params: &[ir::Type],
            rets: &[ir::Type],
            needs_anchor: bool,
        ) -> EmitResult<RuntimeCallSpec> {
            let mut sig = Signature::new(c_conv);
            for &p in params {
                sig.params.push(c_abi_param(p));
            }
            for &r in rets {
                sig.returns.push(c_abi_param(r));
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
        let yield_task = decl_raw(module, c_conv, "baml_rt_yield", &[], &[], false)?;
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
        let collect_garbage =
            decl_raw(module, c_conv, "baml_rt_collect_garbage", &[p], &[], false)?;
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
        let channel_wait = decl_raw(
            module,
            c_conv,
            "baml_rt_channel_wait",
            &[p, p, p, p, p],
            &[p, p],
            false,
        )?;

        let unimplemented_native_stdlib = decl_raw(
            module,
            c_conv,
            "baml_rt_unimplemented_native_stdlib",
            &[p, p, p, p],
            &[],
            true,
        )?;

        let native_abi = if needs_native_async {
            Some(NativeAbiRuntimeFuncs {
                async_await: decl_raw(
                    module,
                    c_conv,
                    "baml_rt_async_await",
                    &[p, p],
                    &[p, p],
                    false,
                )?,
            })
        } else {
            None
        };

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
            // Called directly from C inside `baml_program_init` before any BAML
            // frame exists (`anchor_head == NULL`); internal heap allocations in
            // `install_well_known` root explicitly on `OSWorker::root_stack`.
            init_static_metadata: decl(
                "baml_rt_init_static_metadata",
                &[p, p, p, p, p, p],
                None,
                false,
            )?,
            alloc: decl("baml_rt_alloc", &[p, p], Some(p), true)?,
            alloc_instance: decl("baml_rt_alloc_instance", &[p, p, p], None, true)?,
            alloc_string: decl("baml_rt_alloc_string", &[p, p, p, p], None, true)?,
            alloc_array: decl("baml_rt_alloc_array", &[p, p, p, p], None, true)?,
            alloc_map: decl("baml_rt_alloc_map", &[p, p, p, p, p], None, true)?,
            alloc_tuple: decl("baml_rt_alloc_tuple", &[p, p, p, p, p], None, true)?,
            alloc_closure: decl(
                "baml_rt_alloc_closure",
                &[p, p, p, p, p, p, p, p, p],
                None,
                true,
            )?,
            alloc_cell: decl("baml_rt_alloc_cell", &[p, p, p, p], None, true)?,
            alloc_bound_method: decl(
                "baml_rt_alloc_bound_method",
                &[p, p, p, p, p, p, p],
                None,
                true,
            )?,
            safepoint_or_overflow: decl("baml_rt_safepoint_or_overflow", &[p], Some(i8_t), true)?,
            safepoint_poll: decl("baml_rt_safepoint_poll", &[p], Some(i8_t), true)?,
            driver_resume: decl(
                "baml_rt_driver_resume",
                &[p, p, p, p, p, p, p, p],
                Some(i8_t),
                true,
            )?,

            string_concat: decl("baml_rt_string_concat", &[p, p, p, p, p, p], None, true)?,
            string_len: decl("baml_rt_string_len", &[p, p], Some(p), false)?,
            string_byte_len: decl("baml_rt_string_byte_len", &[p, p], Some(p), false)?,
            string_slice: decl("baml_rt_string_slice", &[p, p, p, p, p, p], None, true)?,
            string_chars: decl("baml_rt_string_chars", &[p, p, p, p], None, true)?,
            string_eq: decl("baml_rt_string_eq", &[p, p, p, p], Some(i8_t), false)?,
            string_cmp: decl("baml_rt_string_cmp", &[p, p, p, p], Some(p), false)?,
            string_to_utf8: decl("baml_rt_string_to_utf8", &[p, p, p, p], None, true)?,
            string_from_utf8: decl("baml_rt_string_from_utf8", &[p, p, p, p], None, true)?,
            value_to_string: decl(
                "baml_rt_value_to_string_start",
                &[p, p, p, p],
                Some(i8_t),
                true,
            )?,
            value_to_string_default: decl(
                "baml_rt_value_to_string_default_start",
                &[p, p, p, p],
                Some(i8_t),
                true,
            )?,
            stack_trace_to_string: decl(
                "baml_rt_stack_trace_to_string",
                &[p, p, p, p],
                None,
                true,
            )?,
            error_context_to_string: decl(
                "baml_rt_error_context_to_string_start",
                &[p, p, p, p],
                Some(i8_t),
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
            bytes_sort: decl("baml_rt_bytes_sort", &[p, p, p], None, true)?,

            array_get: decl("baml_rt_array_get", &[p, p, p, p, p], None, true)?,
            array_set: decl("baml_rt_array_set", &[p, p, p, p, p, p], None, true)?,
            array_push: decl("baml_rt_array_push", &[p, p, p, p, p], Some(p), true)?,
            task_report: decl("baml_rt_task_report", &[p], None, true)?,
            task_stack: decl("baml_rt_task_stack", &[p], None, true)?,
            array_pop: decl("baml_rt_array_pop", &[p, p, p, p], None, true)?,
            array_clear: decl("baml_rt_array_clear", &[p, p, p], None, true)?,
            array_slice: decl("baml_rt_array_slice", &[p, p, p, p, p, p], None, true)?,
            array_join: decl(
                "baml_rt_array_join_start",
                &[p, p, p, p, p, p],
                Some(i8_t),
                true,
            )?,
            array_reverse: decl("baml_rt_array_reverse", &[p, p, p, p], None, true)?,
            array_concat: decl("baml_rt_array_concat", &[p, p, p, p, p, p], None, true)?,
            array_filled: decl("baml_rt_array_filled", &[p, p, p, p, p, p], None, true)?,
            array_is_primitive: decl("baml_rt_array_is_primitive", &[p, p], Some(p), false)?,
            cleanup_begin: decl("baml_rt_cleanup_begin", &[p, p], Some(p), false)?,
            array_primitive_sort: decl("baml_rt_array_primitive_sort", &[p, p, p, p], None, true)?,
            array_remove_at: decl("baml_rt_array_remove_at", &[p, p, p, p, p], None, true)?,
            array_insert: decl("baml_rt_array_insert", &[p, p, p, p, p, p], Some(p), true)?,
            array_splice: decl("baml_rt_array_splice", &[p, p, p, p, p, p, p], None, true)?,

            map_has: decl(
                "baml_rt_map_has_start",
                &[p, p, p, p, p, p],
                Some(i8_t),
                true,
            )?,
            map_get_or_null: decl(
                "baml_rt_map_get_or_null_start",
                &[p, p, p, p, p, p],
                Some(i8_t),
                true,
            )?,
            map_get: decl(
                "baml_rt_map_get_start",
                &[p, p, p, p, p, p],
                Some(i8_t),
                true,
            )?,
            map_set: decl(
                "baml_rt_map_set_start",
                &[p, p, p, p, p, p, p, p],
                Some(i8_t),
                true,
            )?,
            map_remove: decl(
                "baml_rt_map_remove_start",
                &[p, p, p, p, p, p],
                Some(i8_t),
                true,
            )?,
            map_clear: decl("baml_rt_map_clear", &[p, p, p], None, true)?,
            map_entries: decl("baml_rt_map_entries", &[p, p, p, p], None, true)?,
            map_entry_at: decl("baml_rt_map_entry_at", &[p, p, p, p, p], None, true)?,
            map_get_or_insert: decl(
                "baml_rt_map_get_or_insert_start",
                &[p, p, p, p, p, p, p, p],
                Some(i8_t),
                true,
            )?,

            value_eq: decl(
                "baml_rt_value_eq_start",
                &[p, p, p, p, p, p],
                Some(i8_t),
                true,
            )?,
            compare_structural_default: decl(
                "baml_rt_compare_structural_default_start",
                &[p, p, p, p, p, p, p, p],
                Some(i8_t),
                true,
            )?,
            hash_structural_default: decl(
                "baml_rt_hash_structural_default_start",
                &[p, p, p, p, p, p, p, p],
                Some(i8_t),
                true,
            )?,
            dispatch_binary_op: decl(
                "baml_rt_dispatch_binary_op_start",
                &[p, p, p, p, p, p, p, p],
                Some(i8_t),
                true,
            )?,
            deep_copy: decl("baml_rt_deep_copy", &[p, p, p, p], None, true)?,
            is_truthy: decl("baml_rt_is_truthy", &[p, p], Some(i8_t), false)?,
            is_type: decl("baml_rt_is_type", &[p, p, p, p], Some(i8_t), false)?,
            eval_type_template: decl("baml_rt_eval_type_template", &[p, p, p, p, p], None, true)?,
            current_package: decl("baml_rt_current_package", &[p, p, p], None, true)?,
            call_any_prepare: decl(
                "baml_rt_call_any_prepare",
                &[p, p, p, p, p, p],
                Some(p),
                true,
            )?,
            call_value_prepare: decl(
                "baml_rt_call_value_prepare",
                &[p, p, p, p, p, p, p, p],
                Some(p),
                true,
            )?,
            call_any_check_ret: decl("baml_rt_call_any_check_ret", &[p, p, p, p, p], None, true)?,
            alloc_realized_func: decl("baml_rt_alloc_realized_func", &[p, p, p, p, p], None, true)?,
            callable_type_args: decl("baml_rt_callable_type_args", &[p, p, p, p], Some(p), false)?,
            make_virtual_func: decl(
                "baml_rt_make_virtual_func",
                &[p, p, p, p, p, p, i32_t, p, p, p],
                None,
                true,
            )?,
            make_virtual_bound_method: decl(
                "baml_rt_make_virtual_bound_method",
                &[p, p, p, p, p, p, i32_t, p, p, p],
                None,
                true,
            )?,
            alloc_bound_method_typed: decl(
                "baml_rt_alloc_bound_method_typed",
                &[p, p, p, p, p, p, i8_t, p],
                None,
                true,
            )?,
            specialize_callable: decl(
                "baml_rt_specialize_callable",
                &[p, p, p, p, p, p],
                None,
                true,
            )?,
            satisfies_bound: decl(
                "baml_rt_satisfies_bound",
                &[p, p, p, p, p],
                Some(i8_t),
                false,
            )?,
            virtual_resolve: decl(
                "baml_rt_virtual_resolve",
                &[p, p, p, p, p, p, i32_t, p, p, p],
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
            preserve_error_context: decl(
                "baml_rt_preserve_error_context",
                &[p, p, p, p, p],
                None,
                false,
            )?,
            trap: decl("baml_rt_trap", &[p, i8_t, p, p], None, true)?,
            unimplemented_native_stdlib,

            eprintln: decl("baml_rt_eprintln_start", &[p, p, p, p], Some(i8_t), true)?,

            fmod: decl("baml_rt_fmod", &[f64_t, f64_t], Some(f64_t), false)?,

            json_parse: decl(
                "baml_rt_json_parse_start",
                &[p, p, p, p, p, p],
                Some(i8_t),
                true,
            )?,
            json_to: decl(
                "baml_rt_json_to_start",
                &[p, p, p, p, p, p, p],
                Some(i8_t),
                true,
            )?,
            json_stringify: decl(
                "baml_rt_json_stringify_start",
                &[p, p, p, p, p, p, p, p],
                Some(i8_t),
                true,
            )?,
            json_from: decl(
                "baml_rt_json_from_start",
                &[p, p, p, p, p, p, p],
                Some(i8_t),
                true,
            )?,

            bigint_from_i64: decl("baml_rt_bigint_from_i64", &[p, p, p], None, true)?,
            bigint_from_le_bytes: decl("baml_rt_bigint_from_le_bytes", &[p, p, p, p], None, true)?,
            bigint_binop: decl(
                "baml_rt_bigint_binop",
                &[p, i32_t, p, p, p, p, p],
                None,
                true,
            )?,
            bigint_cmp: decl("baml_rt_bigint_cmp", &[p, p, p, p], Some(p), false)?,
            bigint_neg: decl("baml_rt_bigint_neg", &[p, p, p, p], None, true)?,

            shield_enter: decl("baml_rt_shield_enter", &[p], None, false)?,
            shield_exit: decl("baml_rt_shield_exit", &[p], None, false)?,

            spawn_closure: decl(
                "baml_rt_spawn_closure_typed",
                &[p, p, p, p, p, p],
                None,
                true,
            )?,
            spawn_plan_direct: decl("baml_rt_spawn_plan_direct", &[p, p, p, p, p], None, true)?,
            yield_task,
            await_slow,
            await_any,
            sleep,
            collect_garbage,
            sync_atomic_wait,
            semaphore_wait_permit,
            channel_wait,

            future_cancel: decl("baml_rt_future_cancel", &[p, p, p], Some(i8_t), false)?,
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

            semaphore_new: decl("baml_rt_semaphore_new", &[p, p, p, p], None, true)?,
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
            permit_release: decl("baml_rt_permit_release", &[p, p, p], None, false)?,

            sync_held: decl("baml_rt_sync_held", &[p, p, p, p], None, true)?,
            sync_enter: decl("baml_rt_sync_enter", &[p, p, p, p], None, true)?,
            sync_exit: decl("baml_rt_sync_exit", &[p, p, p], None, false)?,

            channel_new: decl("baml_rt_channel_new", &[p, p, p, p, p, p], None, true)?,
            channel_try_send_fast: decl(
                "baml_rt_channel_try_send_fast",
                &[p, p, p, p, p],
                Some(p),
                false,
            )?,
            channel_try_recv_fast: decl(
                "baml_rt_channel_try_recv_fast",
                &[p, p, p, p],
                Some(p),
                false,
            )?,
            channel_close: decl("baml_rt_channel_close", &[p, p, p], None, false)?,
            channel_is_closed: decl("baml_rt_channel_is_closed", &[p, p], Some(i8_t), false)?,
            channel_len: decl("baml_rt_channel_len", &[p, p], Some(p), false)?,
            channel_capacity: decl("baml_rt_channel_capacity", &[p, p, p], None, false)?,
            channel_deadline_ns: decl("baml_rt_channel_deadline_ns", &[p, p], Some(p), false)?,
            channel_last_status: decl("baml_rt_channel_last_status", &[p], Some(p), false)?,

            task_id_current: decl("baml_rt_task_id_current", &[p, p, p], None, true)?,
            task_id_eq: decl("baml_rt_task_id_eq", &[p, p, p, p], Some(i8_t), false)?,
            task_id_hash: decl("baml_rt_task_id_hash", &[p, p, p, p], None, true)?,
            task_id_to_string: decl("baml_rt_task_id_to_string", &[p, p, p, p], None, true)?,

            native_abi,
        })
    }

    /// Returns all [`RuntimeCallSpec`]s that require an anchor stub, in deterministic order.
    pub(crate) fn anchor_specs(&self) -> Vec<&RuntimeCallSpec> {
        let all = [
            &self.alloc,
            &self.alloc_instance,
            &self.alloc_string,
            &self.alloc_array,
            &self.alloc_map,
            &self.alloc_tuple,
            &self.alloc_closure,
            &self.alloc_cell,
            &self.alloc_bound_method,
            &self.safepoint_or_overflow,
            &self.safepoint_poll,
            &self.driver_resume,
            &self.string_concat,
            &self.string_len,
            &self.string_byte_len,
            &self.string_slice,
            &self.string_chars,
            &self.string_eq,
            &self.string_to_utf8,
            &self.string_from_utf8,
            &self.value_to_string,
            &self.value_to_string_default,
            &self.stack_trace_to_string,
            &self.error_context_to_string,
            &self.bytes_from_raw,
            &self.bytes_zeroes,
            &self.bytes_concat,
            &self.bytes_slice,
            &self.bytes_to_string_lossy,
            &self.bytes_sort,
            &self.array_get,
            &self.array_set,
            &self.array_push,
            &self.task_report,
            &self.task_stack,
            &self.array_pop,
            &self.array_clear,
            &self.array_slice,
            &self.array_join,
            &self.array_reverse,
            &self.array_concat,
            &self.array_filled,
            &self.array_is_primitive,
            &self.cleanup_begin,
            &self.array_primitive_sort,
            &self.array_remove_at,
            &self.array_insert,
            &self.array_splice,
            &self.map_has,
            &self.map_get_or_null,
            &self.map_get,
            &self.map_set,
            &self.map_remove,
            &self.map_clear,
            &self.map_entries,
            &self.map_entry_at,
            &self.map_get_or_insert,
            &self.value_eq,
            &self.compare_structural_default,
            &self.hash_structural_default,
            &self.dispatch_binary_op,
            &self.deep_copy,
            &self.is_truthy,
            &self.is_type,
            &self.eval_type_template,
            &self.current_package,
            &self.call_any_prepare,
            &self.call_value_prepare,
            &self.call_any_check_ret,
            &self.alloc_realized_func,
            &self.callable_type_args,
            &self.make_virtual_func,
            &self.make_virtual_bound_method,
            &self.alloc_bound_method_typed,
            &self.specialize_callable,
            &self.virtual_resolve,
            &self.virtual_field_get,
            &self.virtual_field_set,
            &self.throw,
            &self.rethrow,
            &self.trap,
            &self.unimplemented_native_stdlib,
            &self.eprintln,
            &self.fmod,
            &self.json_parse,
            &self.json_to,
            &self.json_stringify,
            &self.json_from,
            &self.bigint_from_i64,
            &self.bigint_from_le_bytes,
            &self.bigint_binop,
            &self.bigint_cmp,
            &self.bigint_neg,
            &self.spawn_closure,
            &self.spawn_plan_direct,
            &self.cancel_token_new,
            &self.cancel_token_any,
            &self.semaphore_new,
            &self.semaphore_admit,
            &self.sync_held,
            &self.sync_enter,
            &self.channel_new,
            &self.task_id_current,
            &self.task_id_hash,
            &self.task_id_to_string,
        ];
        all.into_iter()
            .filter(|s| s.anchor_func_id.is_some())
            .collect()
    }

    /// Returns the `CraneliftFuncId::as_u32()` set of runtime helper imports that are
    /// guaranteed never to trigger GC or suspend/yield (excludes anchor-wrapped
    /// helpers AND naked scheduler-yield stubs).
    #[cfg(any(debug_assertions, test))]
    pub(crate) fn non_safepoint_func_ids(&self) -> rustc_hash::FxHashSet<u32> {
        let non_safepoint_specs = [
            &self.init_static_metadata,
            &self.string_len,
            &self.string_byte_len,
            &self.string_eq,
            &self.string_cmp,
            &self.array_is_primitive,
            &self.callable_type_args,
            &self.is_truthy,
            &self.is_type,
            &self.satisfies_bound,
            &self.preserve_error_context,
            &self.cleanup_begin,
            &self.fmod,
            &self.bigint_cmp,
            &self.shield_enter,
            &self.shield_exit,
            &self.future_cancel,
            &self.future_state,
            &self.future_id,
            &self.cancel_token_cancel,
            &self.cancel_token_is_cancelled,
            &self.semaphore_capacity,
            &self.semaphore_active_count,
            &self.semaphore_queued_count,
            &self.semaphore_admitted,
            &self.permit_release,
            &self.sync_exit,
            &self.channel_try_send_fast,
            &self.channel_try_recv_fast,
            &self.channel_close,
            &self.channel_is_closed,
            &self.channel_len,
            &self.channel_capacity,
            &self.channel_deadline_ns,
            &self.channel_last_status,
            &self.task_id_eq,
        ];
        non_safepoint_specs
            .into_iter()
            .map(|spec| {
                debug_assert!(
                    spec.anchor_func_id.is_none(),
                    "non-safepoint helper must not have an anchor stub"
                );
                spec.rt_func_id.as_u32()
            })
            .collect()
    }
}

/// Pre-declared C-ABI hook adapter function IDs for a reachable class.
#[derive(Debug, Clone, Default)]
pub(crate) struct ClassHookFuncs {
    pub from_json: Option<(FuncId, CraneliftFuncId)>,
    pub to_json: Option<(FuncId, CraneliftFuncId)>,
    pub eq: Option<(FuncId, CraneliftFuncId)>,
    pub hash: Option<(FuncId, CraneliftFuncId)>,
    pub to_string: Option<(FuncId, CraneliftFuncId)>,
    pub cleanup: Option<(FuncId, CraneliftFuncId)>,
}

/// Read-only snapshot of every declared Cranelift function and data symbol so
/// parallel rayon workers can lower MIR to CLIF without locking `ObjectModule`.
#[derive(Debug, Clone)]
pub(crate) struct SymbolDecls {
    pub funcs: FxHashMap<CraneliftFuncId, (Signature, bool)>,
    pub data_colocated: FxHashMap<DataId, bool>,
}

impl SymbolDecls {
    /// Imports `cl_func_id` into `func` matching `ObjectModule::declare_func_in_func`.
    pub(crate) fn import_func_in_func(
        &self,
        cl_func_id: CraneliftFuncId,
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
    pub internal_funcs: Vec<CraneliftFuncId>,
    /// Uniform C-ABI `TrampolineFn` per `CompiledFuncId` that needs one.
    pub trampolines: FxHashMap<CompiledFuncId, CraneliftFuncId>,

    /// Pre-serialized `StaticProgramMetadata` plan & deterministic table indices.
    pub static_meta_plan: StaticMetadataPlan,

    /// Borsh-encoded `StaticProgramMetadata` blob (`__baml_static_meta`).
    pub static_meta_data: DataId,
    /// Relocated compiled function pointer array (`__baml_static_fn_ptrs`).
    pub static_fn_ptrs_data: Option<DataId>,
    /// `StaticRuntimeTables` descriptor (`__baml_static_tables`).
    pub static_tables_data: DataId,

    /// Writable `.bss` runtime pointer tables populated once by `baml_rt_init_static_metadata`.
    pub classes_table_data: Option<DataId>,
    pub enums_table_data: Option<DataId>,
    pub variants_table_data: Option<DataId>,
    pub interfaces_table_data: Option<DataId>,
    pub types_table_data: Option<DataId>,
    pub funcs_table_data: Option<DataId>,
    pub strings_table_data: Option<DataId>,
    /// Exported writable `.bss` `*const ClassObject` descriptor slots parallel to `static_meta_plan.class_symbols`.
    pub class_symbol_data: Vec<DataId>,
    /// Exported writable `.bss` `*const EnumObject` descriptor slots parallel to `static_meta_plan.enum_symbols`.
    pub enum_symbol_data: Vec<DataId>,
    /// Read-only relocated pointer array `__baml_class_symbol_slots` (`length == class_count`).
    pub class_symbol_slots_data: Option<DataId>,
    /// Read-only relocated pointer array `__baml_enum_symbol_slots` (`length == enum_count`).
    pub enum_symbol_slots_data: Option<DataId>,

    /// Inline static `SmallStringObject` `.rodata` keyed by `reach.strings` index
    /// (for strings `<= SmallStringObject::MAX_LEN`).
    pub small_string_data: FxHashMap<usize, DataId>,
    /// Raw `.rodata` byte blobs parallel to `reach.raw_bytes` (panic messages & `Uint8Array`).
    pub raw_bytes_data: Vec<DataId>,

    /// Class hook C-ABI adapter functions per class.
    pub class_hook_funcs: FxHashMap<TypeDefId, ClassHookFuncs>,

    /// Declared external BEP-092 `rust function` symbols (+ anchor stubs for non-bare calls).
    pub bep092_rust_funcs: FxHashMap<FuncId, RuntimeCallSpec>,

    /// Exported `baml_program_init` function.
    pub program_init_fn: CraneliftFuncId,
    /// Exported C `main` entrypoint and imported `baml_rt_main` target, emitted
    /// only for standalone packed executables (`pack.is_some()`).
    pub c_main_fn: Option<(CraneliftFuncId, CraneliftFuncId)>,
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
/// `(mutator: *mut c_void, args: *const Value, arg_count: usize, out: *mut Value, type_args: *const Value, type_arg_count: usize)`.
pub(crate) fn trampoline_sig(c_conv: CallConv) -> Signature {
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

/// C-ABI signature for the exported `main` entrypoint:
/// `(argc: c_int, argv: *const *const c_char) -> c_int`.
pub(crate) fn c_main_sig(c_conv: CallConv) -> Signature {
    let mut sig = Signature::new(c_conv);
    sig.params.push(AbiParam::new(types::I32));
    sig.params.push(AbiParam::new(types::I64));
    sig.returns.push(AbiParam::new(types::I32));
    sig
}

/// C-ABI signature for `baml_rt_main`:
/// `(argc: c_int, argv: *const *const c_char, export_table, pack_dispatch, stack_maps, unwind_table, init_fn, global_count) -> c_int`.
fn rt_main_sig(c_conv: CallConv) -> Signature {
    let mut sig = Signature::new(c_conv);
    sig.params.push(AbiParam::new(types::I32));
    for _ in 0..7 {
        sig.params.push(AbiParam::new(types::I64));
    }
    sig.returns.push(AbiParam::new(types::I32));
    sig
}

/// Packages whose class and enum descriptors Rust glue may link against by
/// symbol: each ordinary package with reachable Rust code, and everything it
/// depends on, since bindings name only the package's own and imported types.
///
/// The standard library's glue is left out. It names only its own types, and
/// each of its packages is linked once, so it never meets a duplicate.
fn packages_named_by_rust_glue(
    program: &LinkedMirProgram,
    reach: &ReachableSet,
    bep092_rust_funcs: &FxHashMap<FuncId, RuntimeCallSpec>,
) -> FxHashSet<PackageIdx> {
    let rust_funcs = bep092_rust_funcs.keys().map(|&fid| program.func(fid).0);
    let rust_classes = reach.types.iter().filter_map(|&tid| {
        let (package, def) = program.type_def(tid);
        matches!(&def.decl, LocalTypeDecl::Class(cls) if cls.rust.is_some()).then_some(*package)
    });
    let mut pending: Vec<PackageIdx> = rust_funcs
        .chain(rust_classes)
        .filter(|&idx| matches!(program.package(idx).kind, PackageKind::Ordinary))
        .collect();
    let mut named = FxHashSet::default();
    while let Some(idx) = pending.pop() {
        if named.insert(idx) {
            pending.extend(program.package(idx).edges.iter().map(|edge| edge.target));
        }
    }
    named
}

impl CompiledSymbols {
    /// Pre-declares all functions and static data symbols in deterministic order.
    pub(crate) fn declare<M: Module>(
        module: &mut M,
        program: &baml_mir_linker::LinkedMirProgram,
        reach: &ReachableSet,
        c_conv: CallConv,
        colocated: bool,
        emit_c_main: bool,
    ) -> EmitResult<Self> {
        let runtime = RuntimeFuncs::declare(module, c_conv, reach.needs_native_async)?;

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
        for &compiled_func_id in &reach.trampoline_funcs {
            let spec = &reach.funcs[compiled_func_id.as_usize()];
            let sym = format!("__baml_trampoline_{}", spec.id.0);
            let cl_id = module.declare_function(&sym, Linkage::Local, &t_sig)?;
            trampolines.insert(compiled_func_id, cl_id);
        }

        // 3. Class hook adapters (FromJson, ToJson, Eq, Hash, ToString share `TrampolineFn`;
        //    Cleanup keeps its dedicated `CleanupFn` signature).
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
                cf.from_json = Some((fid, module.declare_function(&sym, Linkage::Local, &t_sig)?));
            }
            if let Some(fid) = hooks.to_json
                && reach.compiled_func_id(fid).is_some()
            {
                let sym = format!("__baml_hook_to_json_{}", tid.raw());
                cf.to_json = Some((fid, module.declare_function(&sym, Linkage::Local, &t_sig)?));
            }
            if let Some(fid) = hooks.eq
                && reach.compiled_func_id(fid).is_some()
            {
                let sym = format!("__baml_hook_eq_{}", tid.raw());
                cf.eq = Some((fid, module.declare_function(&sym, Linkage::Local, &t_sig)?));
            }
            if let Some(fid) = hooks.hash
                && reach.compiled_func_id(fid).is_some()
            {
                let sym = format!("__baml_hook_hash_{}", tid.raw());
                cf.hash = Some((fid, module.declare_function(&sym, Linkage::Local, &t_sig)?));
            }
            if let Some(fid) = hooks.to_string
                && reach.compiled_func_id(fid).is_some()
            {
                let sym = format!("__baml_hook_to_string_{}", tid.raw());
                cf.to_string = Some((fid, module.declare_function(&sym, Linkage::Local, &t_sig)?));
            }
            if let Some(fid) = hooks.cleanup
                && reach.compiled_func_id(fid).is_some()
            {
                let sym = format!("__baml_hook_cleanup_{}", tid.raw());
                cf.cleanup = Some((fid, module.declare_function(&sym, Linkage::Local, &c_sig)?));
            }
            class_hook_funcs.insert(tid, cf);
        }

        // 3b. BEP-092 external `rust function` symbols (+ anchor stubs).
        let mut bep092_rust_funcs = FxHashMap::default();
        for spec in &reach.bep092_rust_fns {
            let mut sig = Signature::new(c_conv);
            let needs_anchor = match &spec.abi {
                Bep092CallAbi::BareScalar {
                    params,
                    ret,
                    catch_unwind,
                } => {
                    if *catch_unwind {
                        sig.params.push(AbiParam::new(types::I64)); // ctx
                    }
                    for &k in params {
                        sig.params.push(c_abi_param(bep092_scalar_clif_type(k)));
                    }
                    if *ret != Bep092ScalarKind::Null {
                        sig.returns.push(c_abi_param(bep092_scalar_clif_type(*ret)));
                    }
                    *catch_unwind
                }
                Bep092CallAbi::MarshaledSync { .. } => {
                    sig.params.push(AbiParam::new(types::I64)); // ctx
                    sig.params.push(AbiParam::new(types::I64)); // argv
                    sig.params.push(AbiParam::new(types::I64)); // out
                    true
                }
                Bep092CallAbi::Async { .. } => {
                    sig.params.push(AbiParam::new(types::I64)); // ctx
                    sig.params.push(AbiParam::new(types::I64)); // argv
                    sig.returns.push(AbiParam::new(types::I64)); // *mut c_void (NativeAsyncOp)
                    true
                }
            };
            let rt_func_id = module.declare_function(&spec.symbol_name, Linkage::Import, &sig)?;
            let anchor_func_id = if needs_anchor {
                let stub_name = format!("__baml_anchor_{}", spec.symbol_name);
                Some(module.declare_function(&stub_name, Linkage::Local, &sig)?)
            } else {
                None
            };
            bep092_rust_funcs.insert(
                spec.fid,
                RuntimeCallSpec {
                    rt_func_id,
                    anchor_func_id,
                    sig,
                },
            );
        }

        // 4. Build & Borsh-serialize StaticProgramMetadata and declare runtime pointer tables.
        let static_meta_plan = rodata::prepare_static_metadata(
            program,
            reach,
            &trampolines,
            &class_hook_funcs,
            &bep092_rust_funcs,
        );

        let static_meta_data =
            module.declare_data(STATIC_META_SYMBOL, Linkage::Local, false, false)?;
        let static_fn_ptrs_data = if static_meta_plan.fn_ptrs.is_empty() {
            None
        } else {
            Some(module.declare_data(STATIC_FN_PTRS_SYMBOL, Linkage::Local, false, false)?)
        };
        let static_tables_data =
            module.declare_data(STATIC_TABLES_SYMBOL, Linkage::Local, false, false)?;

        let mut decl_bss = |name: &str, count: usize| -> EmitResult<Option<DataId>> {
            if count == 0 {
                Ok(None)
            } else {
                Ok(Some(module.declare_data(
                    name,
                    Linkage::Local,
                    true,
                    false,
                )?))
            }
        };
        let classes_table_data = decl_bss("__baml_classes_table", static_meta_plan.class_count)?;
        let enums_table_data = decl_bss("__baml_enums_table", static_meta_plan.enum_count)?;
        let variants_table_data =
            decl_bss("__baml_variants_table", static_meta_plan.variant_count)?;
        let interfaces_table_data =
            decl_bss("__baml_interfaces_table", static_meta_plan.interface_count)?;
        let types_table_data = decl_bss("__baml_types_table", static_meta_plan.type_count)?;
        let funcs_table_data = decl_bss("__baml_funcs_table", static_meta_plan.func_count)?;
        let strings_table_data =
            decl_bss("__baml_strings_table", static_meta_plan.long_string_count)?;

        let glue_packages = packages_named_by_rust_glue(program, reach, &bep092_rust_funcs);
        let mut decl_descriptor_symbols =
            |syms: &[String], slots: &FxHashMap<TypeDefId, u32>| -> EmitResult<Vec<DataId>> {
                let mut named_by_glue = vec![false; syms.len()];
                for (&tid, &slot) in slots {
                    named_by_glue[slot as usize] = glue_packages.contains(&program.type_def(tid).0);
                }
                let mut counts: FxHashMap<&str, (usize, usize)> = FxHashMap::default();
                for (sym, &named) in syms.iter().zip(&named_by_glue) {
                    let (total, glue) = counts.entry(sym.as_str()).or_default();
                    *total += 1;
                    *glue += usize::from(named);
                }
                let mut out = Vec::with_capacity(syms.len());
                for (i, sym) in syms.iter().enumerate() {
                    let (total, glue) = counts[sym.as_str()];
                    if glue > 1 {
                        return Err(CompileError::Module(format!(
                            "duplicate native descriptor symbol `{sym}` across distinct packages \
                             with identical metadata digest"
                        )));
                    }
                    let did = if total == 1 || named_by_glue[i] {
                        module.declare_data(sym, Linkage::Export, true, false)?
                    } else {
                        // No Rust glue names this copy, so it only needs a slot
                        // of its own, without `DuplicateDefinition`.
                        let local_sym = format!("{sym}__dup{i}");
                        module.declare_data(&local_sym, Linkage::Local, true, false)?
                    };
                    out.push(did);
                }
                Ok(out)
            };

        let class_symbol_data =
            decl_descriptor_symbols(&static_meta_plan.class_symbols, &static_meta_plan.class_idx)?;
        let enum_symbol_data =
            decl_descriptor_symbols(&static_meta_plan.enum_symbols, &static_meta_plan.enum_idx)?;
        let class_symbol_slots_data = if class_symbol_data.is_empty() {
            None
        } else {
            Some(module.declare_data("__baml_class_symbol_slots", Linkage::Local, false, false)?)
        };
        let enum_symbol_slots_data = if enum_symbol_data.is_empty() {
            None
        } else {
            Some(module.declare_data("__baml_enum_symbol_slots", Linkage::Local, false, false)?)
        };

        // 5. Inline static SmallStringObjects (<= 29 bytes) in `.rodata`.
        let mut small_string_data = FxHashMap::default();
        for (i, text) in reach.strings.iter().enumerate() {
            if text.len() <= SmallStringObject::MAX_LEN {
                let sym = format!("__baml_small_str_{i}");
                let did = module.declare_data(&sym, Linkage::Local, false, false)?;
                small_string_data.insert(i, did);
            }
        }

        // 6. Raw `.rodata` byte blobs (runtime panic messages & `Rvalue::Uint8Array` literals).
        let mut raw_bytes_data = Vec::with_capacity(reach.raw_bytes.len());
        for i in 0..reach.raw_bytes.len() {
            let sym = format!("__baml_raw_bytes_{i}");
            let did = module.declare_data(&sym, Linkage::Local, false, false)?;
            raw_bytes_data.push(did);
        }

        // 8. Exported entry symbols.
        let init_sig = program_init_sig(c_conv);
        let program_init_fn =
            module.declare_function(PROGRAM_INIT_SYMBOL, Linkage::Export, &init_sig)?;
        let c_main_fn = if emit_c_main {
            let rt_sig = rt_main_sig(c_conv);
            let rt_main_id = module.declare_function("baml_rt_main", Linkage::Import, &rt_sig)?;
            let main_sig = c_main_sig(c_conv);
            let main_id = module.declare_function("main", Linkage::Export, &main_sig)?;
            Some((main_id, rt_main_id))
        } else {
            None
        };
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
            static_meta_plan,
            static_meta_data,
            static_fn_ptrs_data,
            static_tables_data,
            classes_table_data,
            enums_table_data,
            variants_table_data,
            interfaces_table_data,
            types_table_data,
            funcs_table_data,
            strings_table_data,
            class_symbol_data,
            enum_symbol_data,
            class_symbol_slots_data,
            enum_symbol_slots_data,
            small_string_data,
            raw_bytes_data,
            class_hook_funcs,
            bep092_rust_funcs,
            program_init_fn,
            c_main_fn,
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
    pub(crate) fn internal_func_id(&self, compiled_func_id: CompiledFuncId) -> CraneliftFuncId {
        self.internal_funcs[compiled_func_id.as_usize()]
    }

    /// Returns every anchor stub spec (runtime helpers + BEP-092 `rust function`s)
    /// in deterministic order.
    pub(crate) fn all_anchor_specs(&self, reach: &ReachableSet) -> Vec<&RuntimeCallSpec> {
        let mut specs = self.runtime.anchor_specs();
        for rf in &reach.bep092_rust_fns {
            if let Some(call_spec) = self.bep092_rust_funcs.get(&rf.fid)
                && call_spec.anchor_func_id.is_some()
            {
                specs.push(call_spec);
            }
        }
        specs
    }

    /// Returns the `CraneliftFuncId::as_u32()` set of all non-safepoint functions
    /// (both runtime helpers and bare-scalar BEP-092 functions).
    #[cfg(any(debug_assertions, test))]
    pub(crate) fn non_safepoint_func_ids(&self) -> rustc_hash::FxHashSet<u32> {
        let mut set = self.runtime.non_safepoint_func_ids();
        for spec in self.bep092_rust_funcs.values() {
            if spec.anchor_func_id.is_none() {
                set.insert(spec.rt_func_id.as_u32());
            }
        }
        set
    }
}

const fn bep092_scalar_clif_type(kind: Bep092ScalarKind) -> ir::Type {
    match kind {
        Bep092ScalarKind::Int => types::I64,
        Bep092ScalarKind::Float => types::F64,
        Bep092ScalarKind::Bool => types::I8,
        Bep092ScalarKind::Null => types::I64,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    #[test]
    fn all_runtime_call_specs_are_referenced_in_cranelift() {
        let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let symbols_rs =
            std::fs::read_to_string(src_dir.join("symbols.rs")).expect("read symbols.rs");

        let mut fields = Vec::new();
        for line in symbols_rs.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("pub ")
                && let Some((name, ty)) = rest.split_once(':')
                && ty.trim().starts_with("RuntimeCallSpec")
            {
                fields.push(name.trim().to_owned());
            }
        }
        assert!(
            !fields.is_empty(),
            "failed to parse any RuntimeCallSpec fields from symbols.rs"
        );

        let mut combined = String::new();
        for file in [
            "lower.rs",
            "codegen.rs",
            "trampoline.rs",
            "rodata.rs",
            "reach.rs",
        ] {
            let content = std::fs::read_to_string(src_dir.join(file))
                .unwrap_or_else(|e| panic!("read {file}: {e}"));
            combined.push_str(&content);
            combined.push('\n');
        }

        let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
        let bytes = combined.as_bytes();
        let mut unused = Vec::new();
        for field in &fields {
            let needle = format!(".{field}");
            let mut found = false;
            let mut offset = 0;
            while let Some(rel) = combined[offset..].find(&needle) {
                let end = offset + rel + needle.len();
                let next_is_ident = bytes.get(end).is_some_and(|&b| is_ident(b));
                if !next_is_ident {
                    found = true;
                    break;
                }
                offset = end;
            }
            if !found {
                unused.push(field.as_str());
            }
        }
        assert!(
            unused.is_empty(),
            "unused RuntimeCallSpec fields in baml_cranelift/src/symbols.rs: {unused:?}"
        );
    }
}
