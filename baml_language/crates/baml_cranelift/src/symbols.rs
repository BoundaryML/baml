//! Pre-declared Cranelift function/data symbols, runtime helper imports,
//! anchor stubs, and read-only declaration snapshots for parallel codegen.

use baml_bcu::{FuncId, TypeDefId};
use bex2_abi::{
    EXPORT_TABLE_SYMBOL, GLOBAL_COUNT_SYMBOL, PACK_DISPATCH_SYMBOL, PROGRAM_INIT_SYMBOL,
    STACK_MAPS_SYMBOL, STATIC_FN_PTRS_SYMBOL, STATIC_META_SYMBOL, STATIC_TABLES_SYMBOL,
    UNWIND_TABLE_SYMBOL,
    runtime_functions::{
        AbiClass, AbiValue, RuntimeConditions, RuntimeFunctionClass, RuntimeFunctions,
    },
};
use bex2_heap_types::SmallStringObject;
use cranelift_codegen::{
    ir::{self, AbiParam, Signature, types},
    isa::CallConv,
};
use cranelift_module::{DataId, FuncId as CraneliftFuncId, Linkage, Module};
use rustc_hash::FxHashMap;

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
    /// What a call can do to the calling task.
    pub class: RuntimeFunctionClass,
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

const fn clif_type(class: AbiClass) -> ir::Type {
    match class {
        AbiClass::I64 => types::I64,
        AbiClass::I32 => types::I32,
        AbiClass::I8 => types::I8,
        AbiClass::F64 => types::F64,
    }
}

/// All `baml_rt_*` C-ABI runtime helpers imported by compiled code: one
/// field per entry of the list in [`bex2_abi::runtime_functions`].
pub(crate) type RuntimeFuncs = RuntimeFunctions<RuntimeCallSpec>;

/// Declares the runtime functions and their anchor stubs in `module`, in the
/// order of their names.
fn declare_runtime_functions<M: Module>(
    module: &mut M,
    c_conv: CallConv,
    conditions: RuntimeConditions,
) -> EmitResult<RuntimeFuncs> {
    RuntimeFuncs::declare(conditions, |function| {
        let abi_params = |values: &[AbiValue]| {
            values
                .iter()
                .map(|value| c_abi_param(clif_type(value.class)))
                .collect()
        };
        let sig = Signature {
            params: abi_params(function.parameters),
            returns: abi_params(function.returns),
            call_conv: c_conv,
        };
        let rt_func_id = module.declare_function(function.name, Linkage::Import, &sig)?;
        let anchor_func_id = match function.class {
            RuntimeFunctionClass::Anchored => {
                let stub_name = format!("__baml_anchor_{}", function.name);
                Some(module.declare_function(&stub_name, Linkage::Local, &sig)?)
            }
            RuntimeFunctionClass::NeverSafepoint | RuntimeFunctionClass::Suspends => None,
        };
        Ok(RuntimeCallSpec {
            rt_func_id,
            anchor_func_id,
            sig,
            class: function.class,
        })
    })
}

/// The runtime functions compiled code calls through an anchor stub, in
/// the order of their names.
fn anchor_specs(runtime: &RuntimeFuncs) -> Vec<&RuntimeCallSpec> {
    runtime
        .iter()
        .filter(|spec| spec.class == RuntimeFunctionClass::Anchored)
        .collect()
}

/// The `CraneliftFuncId::as_u32()` set of runtime helper imports that are
/// guaranteed never to trigger GC or suspend/yield (excludes anchor-wrapped
/// helpers AND naked scheduler-yield stubs).
#[cfg(any(debug_assertions, test))]
fn non_safepoint_func_ids(runtime: &RuntimeFuncs) -> rustc_hash::FxHashSet<u32> {
    runtime
        .iter()
        .filter(|spec| spec.class == RuntimeFunctionClass::NeverSafepoint)
        .map(|spec| spec.rt_func_id.as_u32())
        .collect()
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
        let runtime = declare_runtime_functions(
            module,
            c_conv,
            RuntimeConditions {
                needs_native_async: reach.needs_native_async,
            },
        )?;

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
                Bep092CallAbi::BareScalar { params, ret } => {
                    for &k in params {
                        sig.params.push(c_abi_param(bep092_scalar_clif_type(k)));
                    }
                    if *ret != Bep092ScalarKind::Null {
                        sig.returns.push(c_abi_param(bep092_scalar_clif_type(*ret)));
                    }
                    false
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
                    class: if needs_anchor {
                        RuntimeFunctionClass::Anchored
                    } else {
                        RuntimeFunctionClass::NeverSafepoint
                    },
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

        let mut class_symbol_data = Vec::with_capacity(static_meta_plan.class_symbols.len());
        for sym in &static_meta_plan.class_symbols {
            class_symbol_data.push(module.declare_data(sym, Linkage::Export, true, false)?);
        }
        let class_symbol_slots_data = if class_symbol_data.is_empty() {
            None
        } else {
            Some(module.declare_data("__baml_class_symbol_slots", Linkage::Local, false, false)?)
        };

        let mut enum_symbol_data = Vec::with_capacity(static_meta_plan.enum_symbols.len());
        for sym in &static_meta_plan.enum_symbols {
            enum_symbol_data.push(module.declare_data(sym, Linkage::Export, true, false)?);
        }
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
        let mut specs = anchor_specs(&self.runtime);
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
        let mut set = non_safepoint_func_ids(&self.runtime);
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
        let fields = super::RuntimeFuncs::FIELD_NAMES;
        assert!(!fields.is_empty());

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
        for field in fields {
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
                unused.push(*field);
            }
        }
        assert!(
            unused.is_empty(),
            "unused RuntimeCallSpec fields in baml_cranelift/src/symbols.rs: {unused:?}"
        );
    }
}
