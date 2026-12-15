//! Pre-declared Cranelift function/data symbols, runtime helper imports,
//! anchor stubs, and read-only declaration snapshots for parallel codegen.

use std::{marker::PhantomData, ops::Deref};

use baml_bcu::{FuncId, LocalTypeDecl, TypeDefId};
use baml_mir_linker::{LinkedMirProgram, PackageIdx, PackageKind};
use bex2_abi::{
    EXPORT_TABLE_SYMBOL, GLOBAL_COUNT_SYMBOL, PACK_DISPATCH_SYMBOL, PROGRAM_INIT_SYMBOL,
    STACK_MAPS_SYMBOL, STATIC_FN_PTRS_SYMBOL, STATIC_META_SYMBOL, STATIC_TABLES_SYMBOL,
    UNWIND_TABLE_SYMBOL,
};
use bex2_heap_types::{SmallStringObject, TruncatedTypeTag};
use cranelift_codegen::{
    ir::{self, AbiParam, InstBuilder, MemFlagsData, Signature, types},
    isa::CallConv,
};
use cranelift_frontend::FunctionBuilder;
use cranelift_module::{DataId, FuncId as CraneliftFuncId, Linkage, Module};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    CompileError,
    reach::{
        Bep092CallAbi, CallValAbi, CompiledFuncId, CompiledFuncSpec, HookKind, Hooks, ReachableSet,
        ScalarAbi,
    },
    rodata::{self, RuntimeTable, StaticMetadataPlan},
};

type EmitResult<T> = Result<T, CompileError>;

/// How compiled code reaches a runtime helper, which is also what the GC
/// verifier may assume about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RtKind {
    /// May allocate, GC or call back into BAML: takes `mutator` first and is
    /// called through a generated anchor stub that records the caller frame.
    Anchored,
    /// Never GCs, yields or calls back: called directly, not a safepoint.
    Leaf,
    /// A `return_to_scheduler` stub: called directly and never anchored, so its
    /// `SwitchFrame` sits right below the compiled BAML frame.
    Naked,
}

/// How a declared runtime import is called.
#[derive(Debug, Clone, Copy)]
pub(crate) enum RtLink {
    Anchored { stub: CraneliftFuncId },
    Leaf,
    Naked,
}

/// One imported C-ABI function (a `baml_rt_*` helper or a BEP-092 `rust
/// function`) with its signature and calling route.
#[derive(Debug, Clone)]
pub(crate) struct RuntimeCallSpec {
    pub rt_func_id: CraneliftFuncId,
    pub link: RtLink,
    pub sig: Signature,
    pub ret: RtRet,
}

impl RuntimeCallSpec {
    /// Returns the function ID compiled BAML code should call.
    #[inline]
    pub(crate) const fn call_target(&self) -> CraneliftFuncId {
        match self.link {
            RtLink::Anchored { stub } => stub,
            RtLink::Leaf | RtLink::Naked => self.rt_func_id,
        }
    }
}

/// What a runtime helper returns. `Out`, `Resumable` and `Prepared` helpers
/// also take a trailing pointer that the call fills.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RtRet {
    Void,
    /// An `i64`.
    Int,
    /// A `bool` (`I8`).
    Bool,
    /// A `bool` returned as a `0`/`1` word.
    WordBool,
    /// An `f64`.
    Float,
    /// A `(header, payload)` `Value` (naked scheduler stubs).
    Pair,
    /// A `Value` written through a trailing `out: *mut Value`.
    Out,
    /// A `*_start` step: an `I8` status, with the step written through a
    /// trailing `*mut HookStepOut`.
    Resumable,
    /// A `TrampolineFn` pointer, with its arguments written through a trailing
    /// `*mut PreparedCallArgs`.
    Prepared,
}

impl RtRet {
    const fn trailing_params(self) -> &'static [ir::Type] {
        match self {
            Self::Out | Self::Resumable | Self::Prepared => &[P],
            Self::Void | Self::Int | Self::Bool | Self::WordBool | Self::Float | Self::Pair => &[],
        }
    }

    const fn returns(self) -> &'static [ir::Type] {
        match self {
            Self::Void | Self::Out => &[],
            Self::Int | Self::WordBool | Self::Prepared => &[P],
            Self::Bool | Self::Resumable => &[types::I8],
            Self::Float => &[types::F64],
            Self::Pair => &[P, P],
        }
    }
}

/// Return-shape markers for [`Rt`], one per [`RtRet`] variant.
pub(crate) mod ret {
    macro_rules! markers {
        ($($name:ident),*) => {$(
            #[derive(Debug, Clone, Copy)]
            pub(crate) struct $name;
        )*};
    }
    markers!(
        Void, Int, Bool, WordBool, Float, Pair, Out, Resumable, Prepared
    );
}

/// A runtime helper whose [`RtRet`] is the marker `R`.
#[derive(Debug, Clone)]
pub(crate) struct Rt<R>(RuntimeCallSpec, PhantomData<R>);

impl<R> Deref for Rt<R> {
    type Target = RuntimeCallSpec;

    fn deref(&self) -> &RuntimeCallSpec {
        &self.0
    }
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

/// Declares the import `name` (and, for [`RtKind::Anchored`], its
/// `__baml_anchor_<name>` stub right after it).
fn declare_rt_fn<M: Module>(
    module: &mut M,
    c_conv: CallConv,
    name: &str,
    params: &[ir::Type],
    ret: RtRet,
    kind: RtKind,
) -> EmitResult<RuntimeCallSpec> {
    let mut sig = Signature::new(c_conv);
    let params = params.iter().chain(ret.trailing_params());
    sig.params.extend(params.map(|&p| c_abi_param(p)));
    sig.returns
        .extend(ret.returns().iter().map(|&r| c_abi_param(r)));
    let rt_func_id = module.declare_function(name, Linkage::Import, &sig)?;
    let link = match kind {
        RtKind::Anchored => RtLink::Anchored {
            stub: module.declare_function(
                &format!("__baml_anchor_{name}"),
                Linkage::Local,
                &sig,
            )?,
        },
        RtKind::Leaf => RtLink::Leaf,
        RtKind::Naked => RtLink::Naked,
    };
    Ok(RuntimeCallSpec {
        rt_func_id,
        link,
        sig,
        ret,
    })
}

/// A pointer-sized word.
const P: ir::Type = types::I64;

/// Generates [`RuntimeFuncs`] from one row per helper, `field: kind "symbol"
/// [params] -> ret;` ([`RtRet`]), in declaration order (which fixes the imports'
/// `FuncId`s). A row marked `if native_async` is declared only when reach found
/// a BEP-092 `//rust:async` function.
macro_rules! runtime_funcs {
    (@ty $ret:ident) => { Rt<ret::$ret> };
    (@ty $ret:ident $flag:ident) => { Option<Rt<ret::$ret>> };
    (@decl $cond:ident, $decl:expr) => { $decl };
    (@decl $cond:ident, $decl:expr, $flag:ident) => { if $cond { Some($decl) } else { None } };
    (@get $e:expr) => { Some(&*$e) };
    (@get $e:expr, $flag:ident) => { $e.as_deref() };
    ($($field:ident: $kind:ident $(if $flag:ident)? $sym:literal [$($p:expr),*] -> $ret:ident;)*) => {
        /// All `baml_rt_*` C-ABI runtime helpers imported by compiled code.
        #[derive(Debug, Clone)]
        pub(crate) struct RuntimeFuncs {
            $(pub $field: runtime_funcs!(@ty $ret $($flag)?),)*
        }

        impl RuntimeFuncs {
            #[cfg(test)]
            const FIELDS: &[&str] = &[$(stringify!($field)),*];

            /// Declares every helper (and the anchor stubs of anchored ones) in table order.
            pub(crate) fn declare<M: Module>(
                module: &mut M,
                c_conv: CallConv,
                needs_native_async: bool,
            ) -> EmitResult<Self> {
                $(let $field = runtime_funcs!(@decl needs_native_async,
                    Rt(declare_rt_fn(module, c_conv, $sym, &[$($p),*], RtRet::$ret, RtKind::$kind)?,
                        PhantomData)
                    $(, $flag)?);)*
                Ok(Self { $($field),* })
            }

            fn specs(&self) -> impl Iterator<Item = &RuntimeCallSpec> {
                [$(runtime_funcs!(@get self.$field $(, $flag)?)),*].into_iter().flatten()
            }
        }
    };
}

runtime_funcs! {
    yield_task: Naked "baml_rt_yield" [] -> Void;
    await_slow: Naked "baml_rt_await_slow" [P, P, P] -> Pair;
    await_any: Naked "baml_rt_await_any" [P, P, P] -> Pair;
    sleep: Naked "baml_rt_sleep" [P, P, P] -> Pair;
    collect_garbage: Naked "baml_rt_collect_garbage" [P] -> Void;
    sync_atomic_wait: Naked "baml_rt_sync_atomic_wait" [P, P, P] -> Pair;
    semaphore_wait_permit: Naked "baml_rt_semaphore_wait_permit" [P, P, P] -> Pair;
    channel_wait: Naked "baml_rt_channel_wait" [P, P, P, P, P] -> Pair;
    unimplemented_native_stdlib: Anchored "baml_rt_unimplemented_native_stdlib" [P, P, P] -> Out;
    async_await: Naked if native_async "baml_rt_async_await" [P, P] -> Pair;
    // Called directly from C inside `baml_program_init` before any BAML frame
    // exists (`anchor_head == NULL`); `install_well_known` roots its allocations
    // explicitly on `OSWorker::root_stack`.
    init_static_metadata: Leaf "baml_rt_init_static_metadata" [P, P, P, P, P, P] -> Void;
    alloc: Anchored "baml_rt_alloc" [P, P] -> Int;
    alloc_instance: Anchored "baml_rt_alloc_instance" [P, P] -> Out;
    alloc_array: Anchored "baml_rt_alloc_array" [P, P, P] -> Out;
    alloc_map: Anchored "baml_rt_alloc_map" [P, P, P, P] -> Out;
    alloc_tuple: Anchored "baml_rt_alloc_tuple" [P, P, P, P] -> Out;
    alloc_closure: Anchored "baml_rt_alloc_closure" [P, P, P, P, P, P, P, P] -> Out;
    alloc_cell: Anchored "baml_rt_alloc_cell" [P, P, P] -> Out;
    alloc_bound_method: Anchored "baml_rt_alloc_bound_method" [P, P, P, P, P, P] -> Out;
    safepoint_or_overflow: Anchored "baml_rt_safepoint_or_overflow" [P] -> Bool;
    safepoint_poll: Anchored "baml_rt_safepoint_poll" [P] -> Bool;
    driver_resume: Anchored "baml_rt_driver_resume" [P, P, P, P, P, P, P, P] -> Bool;
    string_concat: Anchored "baml_rt_string_concat" [P, P, P, P, P] -> Out;
    string_concat_n: Anchored "baml_rt_string_concat_n" [P, P, P] -> Out;
    string_len: Leaf "baml_rt_string_len" [P, P] -> Int;
    string_byte_len: Leaf "baml_rt_string_byte_len" [P, P] -> Int;
    string_slice: Anchored "baml_rt_string_slice" [P, P, P, P, P] -> Out;
    string_chars: Anchored "baml_rt_string_chars" [P, P, P] -> Out;
    string_eq: Leaf "baml_rt_string_eq" [P, P, P, P] -> Bool;
    string_cmp: Leaf "baml_rt_string_cmp" [P, P, P, P] -> Int;
    string_to_utf8: Anchored "baml_rt_string_to_utf8" [P, P, P] -> Out;
    string_from_utf8: Anchored "baml_rt_string_from_utf8" [P, P, P] -> Out;
    value_to_string: Anchored "baml_rt_value_to_string_start" [P, P, P] -> Resumable;
    value_to_string_default: Anchored "baml_rt_value_to_string_default_start" [P, P, P] -> Resumable;
    stack_trace_to_string: Anchored "baml_rt_stack_trace_to_string" [P, P, P] -> Out;
    error_context_to_string: Anchored "baml_rt_error_context_to_string_start" [P, P, P] -> Resumable;
    bytes_from_raw: Anchored "baml_rt_bytes_from_raw" [P, P, P] -> Out;
    bytes_zeroes: Anchored "baml_rt_bytes_zeroes" [P, P] -> Out;
    bytes_concat: Anchored "baml_rt_bytes_concat" [P, P, P, P, P] -> Out;
    bytes_slice: Anchored "baml_rt_bytes_slice" [P, P, P, P, P] -> Out;
    bytes_to_string_lossy: Anchored "baml_rt_bytes_to_string_lossy" [P, P, P] -> Out;
    bytes_sort: Anchored "baml_rt_bytes_sort" [P, P, P] -> Void;
    array_get: Anchored "baml_rt_array_get" [P, P, P, P] -> Out;
    array_set: Anchored "baml_rt_array_set" [P, P, P, P, P, P] -> Void;
    array_push: Anchored "baml_rt_array_push" [P, P, P, P, P] -> Int;
    task_report: Anchored "baml_rt_task_report" [P] -> Void;
    task_stack: Anchored "baml_rt_task_stack" [P] -> Void;
    array_pop: Anchored "baml_rt_array_pop" [P, P, P] -> Out;
    array_clear: Anchored "baml_rt_array_clear" [P, P, P] -> Void;
    array_slice: Anchored "baml_rt_array_slice" [P, P, P, P, P] -> Out;
    array_join: Anchored "baml_rt_array_join_start" [P, P, P, P, P] -> Resumable;
    array_reverse: Anchored "baml_rt_array_reverse" [P, P, P] -> Out;
    array_concat: Anchored "baml_rt_array_concat" [P, P, P, P, P] -> Out;
    array_filled: Anchored "baml_rt_array_filled" [P, P, P, P, P] -> Out;
    array_is_primitive: Leaf "baml_rt_array_is_primitive" [P, P] -> WordBool;
    cleanup_begin: Leaf "baml_rt_cleanup_begin" [P, P] -> WordBool;
    array_primitive_sort: Anchored "baml_rt_array_primitive_sort" [P, P, P] -> Out;
    array_remove_at: Anchored "baml_rt_array_remove_at" [P, P, P, P] -> Out;
    array_insert: Anchored "baml_rt_array_insert" [P, P, P, P, P, P] -> Int;
    array_splice: Anchored "baml_rt_array_splice" [P, P, P, P, P, P, P] -> Void;
    map_has: Anchored "baml_rt_map_has_start" [P, P, P, P, P] -> Resumable;
    map_get_or_null: Anchored "baml_rt_map_get_or_null_start" [P, P, P, P, P] -> Resumable;
    map_get: Anchored "baml_rt_map_get_start" [P, P, P, P, P] -> Resumable;
    map_set: Anchored "baml_rt_map_set_start" [P, P, P, P, P, P, P] -> Resumable;
    map_remove: Anchored "baml_rt_map_remove_start" [P, P, P, P, P] -> Resumable;
    map_clear: Anchored "baml_rt_map_clear" [P, P, P] -> Void;
    map_entries: Anchored "baml_rt_map_entries" [P, P, P] -> Out;
    map_entry_at: Anchored "baml_rt_map_entry_at" [P, P, P, P] -> Out;
    map_get_or_insert: Anchored "baml_rt_map_get_or_insert_start" [P, P, P, P, P, P, P] -> Resumable;
    value_eq: Anchored "baml_rt_value_eq_start" [P, P, P, P, P] -> Resumable;
    compare_structural_default: Anchored "baml_rt_compare_structural_default_start" [P, P, P, P, P, P, P] -> Resumable;
    hash_structural_default: Anchored "baml_rt_hash_structural_default_start" [P, P, P, P, P, P, P] -> Resumable;
    dispatch_binary_op: Anchored "baml_rt_dispatch_binary_op_start" [P, P, P, P, P, P, P] -> Resumable;
    deep_copy: Anchored "baml_rt_deep_copy" [P, P, P] -> Out;
    is_truthy: Leaf "baml_rt_is_truthy" [P, P] -> Bool;
    is_type: Leaf "baml_rt_is_type" [P, P, P, P] -> Bool;
    eval_type_template: Anchored "baml_rt_eval_type_template" [P, P, P, P] -> Out;
    current_package: Anchored "baml_rt_current_package" [P, P] -> Out;
    call_any_prepare: Anchored "baml_rt_call_any_prepare" [P, P, P, P, P] -> Prepared;
    call_value_prepare: Anchored "baml_rt_call_value_prepare" [P, P, P, P, P, P, P] -> Prepared;
    call_any_check_ret: Anchored "baml_rt_call_any_check_ret" [P, P, P, P, P] -> Void;
    alloc_realized_func: Anchored "baml_rt_alloc_realized_func" [P, P, P, P] -> Out;
    callable_type_args: Leaf "baml_rt_callable_type_args" [P, P, P, P] -> Int;
    make_virtual_func: Anchored "baml_rt_make_virtual_func" [P, P, P, P, P, P, types::I32, P, P] -> Out;
    make_virtual_bound_method: Anchored "baml_rt_make_virtual_bound_method" [P, P, P, P, P, P, types::I32, P, P] -> Out;
    alloc_bound_method_typed: Anchored "baml_rt_alloc_bound_method_typed" [P, P, P, P, P, P, types::I8] -> Out;
    specialize_callable: Anchored "baml_rt_specialize_callable" [P, P, P, P, P] -> Out;
    satisfies_bound: Leaf "baml_rt_satisfies_bound" [P, P, P, P, P] -> Bool;
    virtual_resolve: Anchored "baml_rt_virtual_resolve" [P, P, P, P, P, P, types::I32, P, P, P] -> Int;
    virtual_field_get: Anchored "baml_rt_virtual_field_get" [P, P, P, P, types::I32] -> Out;
    virtual_field_set: Anchored "baml_rt_virtual_field_set" [P, P, P, P, types::I32, P, P] -> Void;
    throw: Anchored "baml_rt_throw" [P, P, P] -> Void;
    rethrow: Anchored "baml_rt_rethrow" [P, P, P, P, P] -> Void;
    preserve_error_context: Leaf "baml_rt_preserve_error_context" [P, P, P, P, P] -> Void;
    trap: Anchored "baml_rt_trap" [P, types::I8, P, P] -> Void;
    eprintln: Anchored "baml_rt_eprintln_start" [P, P, P] -> Resumable;
    fmod: Leaf "baml_rt_fmod" [types::F64, types::F64] -> Float;
    json_parse: Anchored "baml_rt_json_parse_start" [P, P, P, P, P] -> Resumable;
    json_to: Anchored "baml_rt_json_to_start" [P, P, P, P, P, P] -> Resumable;
    json_stringify: Anchored "baml_rt_json_stringify_start" [P, P, P, P, P, P, P] -> Resumable;
    json_from: Anchored "baml_rt_json_from_start" [P, P, P, P, P, P] -> Resumable;
    bigint_from_i64: Anchored "baml_rt_bigint_from_i64" [P, P] -> Out;
    bigint_from_le_bytes: Anchored "baml_rt_bigint_from_le_bytes" [P, P, P] -> Out;
    bigint_binop: Anchored "baml_rt_bigint_binop" [P, types::I32, P, P, P, P] -> Out;
    bigint_cmp: Leaf "baml_rt_bigint_cmp" [P, P, P, P] -> Int;
    bigint_neg: Anchored "baml_rt_bigint_neg" [P, P, P] -> Out;
    shield_enter: Leaf "baml_rt_shield_enter" [P] -> Void;
    shield_exit: Leaf "baml_rt_shield_exit" [P] -> Void;
    spawn_closure: Anchored "baml_rt_spawn_closure_typed" [P, P, P, P, P] -> Out;
    spawn_plan_direct: Anchored "baml_rt_spawn_plan_direct" [P, P, P, P] -> Out;
    future_cancel: Leaf "baml_rt_future_cancel" [P, P, P] -> Bool;
    future_state: Leaf "baml_rt_future_state" [P, P, P, P] -> Out;
    future_id: Leaf "baml_rt_future_id" [P, P] -> Int;
    cancel_token_new: Anchored "baml_rt_cancel_token_new" [P, P] -> Out;
    cancel_token_any: Anchored "baml_rt_cancel_token_any" [P, P, P, P] -> Out;
    cancel_token_cancel: Leaf "baml_rt_cancel_token_cancel" [P, P, P] -> Int;
    cancel_token_is_cancelled: Leaf "baml_rt_cancel_token_is_cancelled" [P, P] -> Bool;
    semaphore_new: Anchored "baml_rt_semaphore_new" [P, P, P] -> Out;
    semaphore_capacity: Leaf "baml_rt_semaphore_capacity" [P, P] -> Int;
    semaphore_active_count: Leaf "baml_rt_semaphore_active_count" [P, P] -> Int;
    semaphore_queued_count: Leaf "baml_rt_semaphore_queued_count" [P, P] -> Int;
    semaphore_admit: Anchored "baml_rt_semaphore_admit_permit" [P, P, P, P] -> Out;
    semaphore_admitted: Leaf "baml_rt_semaphore_admitted" [P, P] -> Bool;
    permit_release: Leaf "baml_rt_permit_release" [P, P, P] -> Void;
    sync_held: Anchored "baml_rt_sync_held" [P, P, P] -> Out;
    sync_enter: Anchored "baml_rt_sync_enter" [P, P, P] -> Out;
    sync_exit: Leaf "baml_rt_sync_exit" [P, P, P] -> Void;
    channel_new: Anchored "baml_rt_channel_new" [P, P, P, P, P] -> Out;
    channel_try_send_fast: Leaf "baml_rt_channel_try_send_fast" [P, P, P, P, P] -> Int;
    channel_try_recv_fast: Leaf "baml_rt_channel_try_recv_fast" [P, P, P, P] -> Int;
    channel_close: Leaf "baml_rt_channel_close" [P, P, P] -> Void;
    channel_is_closed: Leaf "baml_rt_channel_is_closed" [P, P] -> Bool;
    channel_len: Leaf "baml_rt_channel_len" [P, P] -> Int;
    channel_capacity: Leaf "baml_rt_channel_capacity" [P, P] -> Out;
    channel_deadline_ns: Leaf "baml_rt_channel_deadline_ns" [P, P] -> Int;
    channel_last_status: Leaf "baml_rt_channel_last_status" [P] -> Int;
    channel_throw_recv_err: Anchored "baml_rt_channel_throw_recv_err" [P, P, P, P, P, P] -> Void;
    channel_wait_unsupported: Anchored "baml_rt_channel_wait_unsupported" [P] -> Void;
    task_id_current: Anchored "baml_rt_task_id_current" [P, P] -> Out;
    task_id_eq: Leaf "baml_rt_task_id_eq" [P, P, P, P] -> Bool;
    task_id_hash: Anchored "baml_rt_task_id_hash" [P, P, P] -> Out;
    task_id_to_string: Anchored "baml_rt_task_id_to_string" [P, P, P] -> Out;
}

/// Pre-declared C-ABI hook adapter function IDs for a reachable class.
pub(crate) type ClassHookFuncs = Hooks<(CompiledFuncId, CraneliftFuncId)>;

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
    /// `true` iff `bex2_scheduler::switch` implements green-thread stack switching for this target
    /// (`aarch64` everywhere, plus non-Windows `x86_64`).
    pub supports_stack_switch: bool,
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

    /// Each [`RuntimeTable`] (indexed by `RuntimeTable as usize`), declared iff non-empty.
    runtime_tables: [Option<DataId>; RuntimeTable::ALL.len()],
    /// Exported writable `.bss` `*const ClassObject` descriptor slots parallel to `static_meta_plan.class_symbols`.
    pub class_symbol_data: Vec<DataId>,
    /// Exported writable `.bss` `*const EnumObject` descriptor slots parallel to `static_meta_plan.enum_symbols`.
    pub enum_symbol_data: Vec<DataId>,
    /// Read-only relocated pointer array `__baml_class_symbol_slots` (one slot per class).
    pub class_symbol_slots_data: Option<DataId>,
    /// Read-only relocated pointer array `__baml_enum_symbol_slots` (one slot per enum).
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
    if spec.is_closure() {
        sig.params.push(AbiParam::new(types::I64)); // closure_ptr
    }
    for _ in 0..spec.type_arity {
        sig.params.push(AbiParam::new(types::I64)); // type_arg_hdr
        sig.params.push(AbiParam::new(types::I64)); // type_arg_pay
    }
    for &abi in &spec.param_abis {
        sig.params
            .extend(abi.clif_types().iter().map(|&t| AbiParam::new(t)));
    }
    sig.returns
        .extend(spec.ret_abi.clif_types().iter().map(|&t| AbiParam::new(t)));
    sig
}

/// A `c_conv` signature with plain `params` and `returns`.
fn c_sig(c_conv: CallConv, params: &[ir::Type], returns: &[ir::Type]) -> Signature {
    let mut sig = Signature::new(c_conv);
    sig.params.extend(params.iter().map(|&t| AbiParam::new(t)));
    sig.returns
        .extend(returns.iter().map(|&t| AbiParam::new(t)));
    sig
}

/// Uniform C-ABI `TrampolineFn` signature:
/// `(mutator: *mut c_void, args: *const Value, arg_count: usize, out: *mut Value, type_args: *const Value, type_arg_count: usize)`.
pub(crate) fn trampoline_sig(c_conv: CallConv) -> Signature {
    c_sig(c_conv, &[types::I64; 6], &[])
}

/// C-ABI signature for `CleanupFn`: `(mutator: *mut c_void, obj: *mut u8)`.
pub(crate) fn cleanup_hook_sig(c_conv: CallConv) -> Signature {
    c_sig(c_conv, &[types::I64; 2], &[])
}

/// C-ABI signature for `baml_program_init`: `(mutator: *mut c_void)`.
pub(crate) fn program_init_sig(c_conv: CallConv) -> Signature {
    c_sig(c_conv, &[types::I64], &[])
}

/// C-ABI signature for the exported `main` entrypoint:
/// `(argc: c_int, argv: *const *const c_char) -> c_int`.
pub(crate) fn c_main_sig(c_conv: CallConv) -> Signature {
    c_sig(c_conv, &[types::I32, types::I64], &[types::I32])
}

/// C-ABI signature for `baml_rt_main`:
/// `(argc: c_int, argv: *const *const c_char, export_table, pack_dispatch, stack_maps, unwind_table, init_fn, global_count) -> c_int`.
fn rt_main_sig(c_conv: CallConv) -> Signature {
    let i64 = types::I64;
    c_sig(
        c_conv,
        &[types::I32, i64, i64, i64, i64, i64, i64, i64],
        &[types::I32],
    )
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
    /// The `.bss` table `t`, or `None` when it has no slots.
    pub(crate) fn table(&self, t: RuntimeTable) -> Option<DataId> {
        self.runtime_tables[t as usize]
    }

    /// Pre-declares all functions and static data symbols in deterministic order.
    pub(crate) fn declare<M: Module>(
        module: &mut M,
        program: &baml_mir_linker::LinkedMirProgram,
        reach: &ReachableSet,
        c_conv: CallConv,
        emit_c_main: bool,
    ) -> EmitResult<Self> {
        let triple = module.isa().triple();
        let supports_stack_switch =
            matches!(
                triple.architecture,
                target_lexicon::Architecture::Aarch64(_)
            ) || (matches!(triple.architecture, target_lexicon::Architecture::X86_64)
                && !matches!(
                    triple.operating_system,
                    target_lexicon::OperatingSystem::Windows
                ));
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
            for (kind, (slot, hook)) in HookKind::ALL.into_iter().zip(cf.iter_mut().zip(hooks)) {
                if let Some(id) = *hook {
                    let sym = format!("__baml_hook_{}_{}", kind.name(), tid.raw());
                    let sig = if kind == HookKind::Cleanup {
                        &c_sig
                    } else {
                        &t_sig
                    };
                    *slot = Some((id, module.declare_function(&sym, Linkage::Local, sig)?));
                }
            }
            class_hook_funcs.insert(tid, cf);
        }

        // 3b. BEP-092 external `rust function` symbols (+ anchor stubs).
        let mut bep092_rust_funcs = FxHashMap::default();
        for spec in reach.rust_fns() {
            let (params, ret, kind) = match &spec.abi {
                // `([ctx,] scalars...)`; anchored when it catches a Rust panic.
                Bep092CallAbi::BareScalar {
                    params,
                    ret,
                    catch_unwind,
                } => (
                    catch_unwind
                        .then_some(P)
                        .into_iter()
                        .chain(params.iter().map(|s| s.clif_type()))
                        .collect(),
                    match ret {
                        Some(ScalarAbi::Int) => RtRet::Int,
                        Some(ScalarAbi::Float) => RtRet::Float,
                        Some(ScalarAbi::Bool) => RtRet::Bool,
                        None => RtRet::Void,
                    },
                    if *catch_unwind {
                        RtKind::Anchored
                    } else {
                        RtKind::Leaf
                    },
                ),
                // `(ctx, argv, out)`
                Bep092CallAbi::MarshaledSync { .. } => (vec![P; 2], RtRet::Out, RtKind::Anchored),
                // `(ctx, argv) -> *mut NativeAsyncOp`
                Bep092CallAbi::Async { .. } => (vec![P; 2], RtRet::Int, RtKind::Anchored),
            };
            let call = declare_rt_fn(module, c_conv, &spec.symbol_name, &params, ret, kind)?;
            bep092_rust_funcs.insert(spec.fid, call);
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

        let mut runtime_tables = [None; RuntimeTable::ALL.len()];
        for t in RuntimeTable::ALL {
            if static_meta_plan.table_len(t) > 0 {
                runtime_tables[t as usize] = Some(module.declare_data(
                    &format!("__baml_{}_table", t.name()),
                    Linkage::Local,
                    true,
                    false,
                )?);
            }
        }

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
            funcs_snap.insert(fid, (decl.signature.clone(), decl.linkage.is_final()));
        }
        let mut data_snap = FxHashMap::default();
        for (did, decl) in module.declarations().get_data_objects() {
            data_snap.insert(did, decl.linkage.is_final());
        }

        Ok(Self {
            c_conv,
            supports_stack_switch,
            runtime,
            internal_funcs,
            trampolines,
            static_meta_plan,
            static_meta_data,
            static_fn_ptrs_data,
            static_tables_data,
            runtime_tables,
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

    /// Returns every anchor stub with the import it wraps (runtime helpers, then
    /// BEP-092 `rust function`s).
    pub(crate) fn all_anchor_specs(
        &self,
        reach: &ReachableSet,
    ) -> Vec<(CraneliftFuncId, &RuntimeCallSpec)> {
        let rust_fns = reach.rust_fns().map(|rf| &self.bep092_rust_funcs[&rf.fid]);
        self.runtime
            .specs()
            .chain(rust_fns)
            .filter_map(|spec| match spec.link {
                RtLink::Anchored { stub } => Some((stub, spec)),
                RtLink::Leaf | RtLink::Naked => None,
            })
            .collect()
    }

    /// Returns the `CraneliftFuncId::as_u32()` set of all leaf imports (runtime
    /// helpers and stdlib bare-scalar BEP-092 functions): calls to them are not
    /// safepoints.
    #[cfg(any(debug_assertions, test))]
    pub(crate) fn non_safepoint_func_ids(&self) -> FxHashSet<u32> {
        self.runtime
            .specs()
            .chain(self.bep092_rust_funcs.values())
            .filter(|spec| matches!(spec.link, RtLink::Leaf))
            .map(|spec| spec.rt_func_id.as_u32())
            .collect()
    }
}

impl CallValAbi {
    /// The CLIF words this value occupies at an internal call boundary.
    pub(crate) const fn clif_types(self) -> &'static [ir::Type] {
        match self {
            Self::Boxed => &[types::I64, types::I64],
            Self::Int => &[types::I64],
            Self::Float => &[types::F64],
            Self::Bool => &[types::I8],
        }
    }
}

impl ScalarAbi {
    pub(crate) const fn clif_type(self) -> ir::Type {
        match self {
            Self::Int => types::I64,
            Self::Float => types::F64,
            Self::Bool => types::I8,
        }
    }

    /// The runtime `Value` header tag of a boxed scalar.
    pub(crate) const fn tag(self) -> TruncatedTypeTag {
        match self {
            Self::Int => TruncatedTypeTag::INT,
            Self::Float => TruncatedTypeTag::FLOAT,
            Self::Bool => TruncatedTypeTag::BOOL,
        }
    }

    /// Converts a boxed scalar's `i64` payload to this ABI's register value.
    pub(crate) fn unbox_payload(self, b: &mut FunctionBuilder<'_>, pay: ir::Value) -> ir::Value {
        match self {
            Self::Int => pay,
            Self::Float => b.ins().bitcast(types::F64, MemFlagsData::new(), pay),
            Self::Bool => b.ins().ireduce(types::I8, pay),
        }
    }

    /// Converts a register value (an `i8` or `i64` bool) to a boxed scalar's
    /// `i64` payload.
    pub(crate) fn box_payload(self, b: &mut FunctionBuilder<'_>, v: ir::Value) -> ir::Value {
        match self {
            Self::Int => v,
            Self::Float => b.ins().bitcast(types::I64, MemFlagsData::new(), v),
            Self::Bool if b.func.dfg.value_type(v) == types::I64 => v,
            Self::Bool => b.ins().uextend(types::I64, v),
        }
    }

    /// A fresh zero of this ABI's register type.
    pub(crate) fn zero(self, b: &mut FunctionBuilder<'_>) -> ir::Value {
        match self {
            Self::Float => b.ins().f64const(0.0),
            s => b.ins().iconst(s.clif_type(), 0),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::RuntimeFuncs;

    /// Every helper is called by codegen or named by a heap op's lowering
    /// (`[field(` in the `baml_bcu` heap-op table).
    #[test]
    fn all_runtime_call_specs_are_referenced_in_cranelift() {
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let combined: String = [
            "baml_cranelift/src/lower.rs",
            "baml_cranelift/src/codegen.rs",
            "baml_cranelift/src/trampoline.rs",
            "baml_cranelift/src/rodata.rs",
            "baml_cranelift/src/reach.rs",
            "baml_bcu/src/mir/heap_op.rs",
        ]
        .into_iter()
        .map(|file| {
            std::fs::read_to_string(crates.join(file))
                .unwrap_or_else(|e| panic!("read {file}: {e}"))
        })
        .collect();
        let bytes = combined.as_bytes();
        let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
        let unused: Vec<&str> = RuntimeFuncs::FIELDS
            .iter()
            .copied()
            .filter(|field| {
                !combined.match_indices(field).any(|(at, _)| {
                    let end = at + field.len();
                    matches!(at.checked_sub(1).map(|i| bytes[i]), Some(b'.' | b'['))
                        && !bytes.get(end).is_some_and(|&b| is_ident(b))
                })
            })
            .collect();
        assert!(unused.is_empty(), "unused runtime helpers: {unused:?}");
    }
}
