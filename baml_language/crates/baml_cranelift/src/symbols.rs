//! Pre-declared Cranelift function/data symbols, runtime helper imports,
//! anchor stubs, and read-only declaration snapshots for parallel codegen.

use std::ops::Index;

use baml_bcu::{FuncId, LocalTypeDecl, TypeDefId};
use baml_mir_linker::{LinkedMirProgram, PackageIdx, PackageKind};
use baml_native_plan::{
    runtime_imports::{AbiType, Availability, RUNTIME_IMPORTS, RtImport, RuntimeImport},
    static_meta::prepare_static_metadata,
    symbol_names::{ClassHookKind, class_hook_symbol, trampoline_symbol},
};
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
    rodata::StaticMetadataPlan,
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

/// Every `baml_rt_*` runtime import declared for one compilation unit, indexed
/// by [`RtImport`]. Built from [`RUNTIME_IMPORTS`], which also decides which
/// imports get an anchor stub and which are not safepoints.
#[derive(Debug, Clone)]
pub(crate) struct RuntimeFuncs {
    /// Parallel to [`RUNTIME_IMPORTS`]; `None` for imports this unit does not
    /// declare (see [`Availability`]).
    specs: Vec<Option<RuntimeCallSpec>>,
}

impl Index<RtImport> for RuntimeFuncs {
    type Output = RuntimeCallSpec;

    fn index(&self, id: RtImport) -> &RuntimeCallSpec {
        self.get(id)
            .unwrap_or_else(|| panic!("runtime import `{}` is not declared", id.symbol()))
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

/// Appends the native C-ABI parameters for one table type: pointers, `usize`,
/// and `i64` are `I64`; a `Value` is its header and payload as two `I64`s.
fn push_native_abi_type(out: &mut Vec<AbiParam>, ty: AbiType) {
    match ty {
        AbiType::Ptr | AbiType::Usize | AbiType::I64 => out.push(c_abi_param(types::I64)),
        AbiType::I32 => out.push(c_abi_param(types::I32)),
        AbiType::I8 => out.push(c_abi_param(types::I8)),
        AbiType::F64 => out.push(c_abi_param(types::F64)),
        AbiType::Value => {
            out.push(c_abi_param(types::I64));
            out.push(c_abi_param(types::I64));
        }
    }
}

/// Builds the native C-ABI signature of a runtime import.
fn runtime_import_sig(import: &RuntimeImport, c_conv: CallConv) -> Signature {
    let mut sig = Signature::new(c_conv);
    for &ty in import.params {
        push_native_abi_type(&mut sig.params, ty);
    }
    for &ty in import.results {
        push_native_abi_type(&mut sig.returns, ty);
    }
    sig
}

/// Symbol of the anchor stub that wraps the import or BEP-092 function `name`.
fn anchor_stub_symbol(name: &str) -> String {
    format!("__baml_anchor_{name}")
}

impl RuntimeFuncs {
    /// Declares every runtime import available to this unit, in table order,
    /// each followed by its anchor stub when the import collects garbage
    /// without suspending ([`RuntimeImport::collects_in_place`]).
    ///
    /// `baml_rt_main` ([`Availability::PackMain`]) is not declared here; the C
    /// `main` declaration in [`CompiledSymbols::declare`] imports it.
    pub(crate) fn declare<M: Module>(
        module: &mut M,
        c_conv: CallConv,
        needs_native_async: bool,
    ) -> EmitResult<Self> {
        let mut specs = Vec::with_capacity(RUNTIME_IMPORTS.len());
        for import in RUNTIME_IMPORTS {
            let declared = match import.availability {
                Availability::Always => true,
                Availability::NativeAsync => needs_native_async,
                Availability::PackMain => false,
            };
            if !declared {
                specs.push(None);
                continue;
            }
            let sig = runtime_import_sig(import, c_conv);
            let rt_func_id = module.declare_function(import.symbol, Linkage::Import, &sig)?;
            let anchor_func_id = if import.collects_in_place() {
                let stub_name = anchor_stub_symbol(import.symbol);
                Some(module.declare_function(&stub_name, Linkage::Local, &sig)?)
            } else {
                None
            };
            specs.push(Some(RuntimeCallSpec {
                rt_func_id,
                anchor_func_id,
                sig,
            }));
        }
        Ok(Self { specs })
    }

    /// Returns the declared import `id`, or `None` if this unit does not
    /// declare it.
    pub(crate) fn get(&self, id: RtImport) -> Option<&RuntimeCallSpec> {
        self.specs[id as usize].as_ref()
    }

    /// Returns all [`RuntimeCallSpec`]s that require an anchor stub, in table order.
    pub(crate) fn anchor_specs(&self) -> Vec<&RuntimeCallSpec> {
        self.specs
            .iter()
            .flatten()
            .filter(|s| s.anchor_func_id.is_some())
            .collect()
    }

    /// Returns the `CraneliftFuncId::as_u32()` set of runtime helper imports that are
    /// guaranteed never to trigger GC or suspend/yield (excludes anchor-wrapped
    /// helpers AND naked scheduler-yield stubs).
    #[cfg(any(debug_assertions, test))]
    pub(crate) fn non_safepoint_func_ids(&self) -> rustc_hash::FxHashSet<u32> {
        RUNTIME_IMPORTS
            .iter()
            .zip(&self.specs)
            .filter(|(import, _)| !import.is_safepoint())
            .filter_map(|(_, spec)| spec.as_ref())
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
pub(crate) type ClassHookFuncs = baml_native_plan::static_meta::ClassHookFuncs<CraneliftFuncId>;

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
            let sym = trampoline_symbol(spec.id);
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
                let sym = class_hook_symbol(ClassHookKind::FromJson, tid);
                cf.from_json = Some((fid, module.declare_function(&sym, Linkage::Local, &t_sig)?));
            }
            if let Some(fid) = hooks.to_json
                && reach.compiled_func_id(fid).is_some()
            {
                let sym = class_hook_symbol(ClassHookKind::ToJson, tid);
                cf.to_json = Some((fid, module.declare_function(&sym, Linkage::Local, &t_sig)?));
            }
            if let Some(fid) = hooks.eq
                && reach.compiled_func_id(fid).is_some()
            {
                let sym = class_hook_symbol(ClassHookKind::Eq, tid);
                cf.eq = Some((fid, module.declare_function(&sym, Linkage::Local, &t_sig)?));
            }
            if let Some(fid) = hooks.hash
                && reach.compiled_func_id(fid).is_some()
            {
                let sym = class_hook_symbol(ClassHookKind::Hash, tid);
                cf.hash = Some((fid, module.declare_function(&sym, Linkage::Local, &t_sig)?));
            }
            if let Some(fid) = hooks.to_string
                && reach.compiled_func_id(fid).is_some()
            {
                let sym = class_hook_symbol(ClassHookKind::ToString, tid);
                cf.to_string = Some((fid, module.declare_function(&sym, Linkage::Local, &t_sig)?));
            }
            if let Some(fid) = hooks.cleanup
                && reach.compiled_func_id(fid).is_some()
            {
                let sym = class_hook_symbol(ClassHookKind::Cleanup, tid);
                cf.cleanup = Some((fid, module.declare_function(&sym, Linkage::Local, &c_sig)?));
            }
            class_hook_funcs.insert(tid, cf);
        }

        // 3b. BEP-092 external `rust function` symbols (+ anchor stubs).
        let mut bep092_rust_funcs = FxHashMap::default();
        for spec in &reach.bep092_rust_fns {
            let mut sig = Signature::new(c_conv);
            match &spec.abi {
                Bep092CallAbi::BareScalar { params, ret } => {
                    for &k in params {
                        sig.params.push(c_abi_param(bep092_scalar_clif_type(k)));
                    }
                    if *ret != Bep092ScalarKind::Null {
                        sig.returns.push(c_abi_param(bep092_scalar_clif_type(*ret)));
                    }
                }
                Bep092CallAbi::MarshaledSync { .. } => {
                    sig.params.push(AbiParam::new(types::I64)); // ctx
                    sig.params.push(AbiParam::new(types::I64)); // argv
                    sig.params.push(AbiParam::new(types::I64)); // out
                }
                Bep092CallAbi::Async { .. } => {
                    sig.params.push(AbiParam::new(types::I64)); // ctx
                    sig.params.push(AbiParam::new(types::I64)); // argv
                    sig.returns.push(AbiParam::new(types::I64)); // *mut c_void (NativeAsyncOp)
                }
            }
            let rt_func_id = module.declare_function(&spec.symbol_name, Linkage::Import, &sig)?;
            let anchor_func_id = if spec.abi.may_collect() {
                let stub_name = anchor_stub_symbol(&spec.symbol_name);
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
        let bep092_entries: FxHashMap<FuncId, CraneliftFuncId> = bep092_rust_funcs
            .iter()
            .map(|(&fid, spec)| (fid, spec.rt_func_id))
            .collect();
        let static_meta_plan = prepare_static_metadata(
            program,
            reach,
            &trampolines,
            &class_hook_funcs,
            &bep092_entries,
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
            let rt_main = RtImport::RtMain.entry();
            let rt_sig = runtime_import_sig(rt_main, c_conv);
            let rt_main_id = module.declare_function(rt_main.symbol, Linkage::Import, &rt_sig)?;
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
    use std::{collections::BTreeSet, path::Path};

    use baml_native_plan::runtime_imports::{Availability, RUNTIME_IMPORTS};

    /// Every runtime import in the shared table must be used by this backend,
    /// so the table does not accumulate dead entries.
    #[test]
    fn all_runtime_imports_are_referenced_in_cranelift() {
        let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut combined = String::new();
        for file in [
            "lower.rs",
            "codegen.rs",
            "trampoline.rs",
            "rodata.rs",
            "symbols.rs",
        ] {
            let content = std::fs::read_to_string(src_dir.join(file))
                .unwrap_or_else(|e| panic!("read {file}: {e}"));
            // Exclude test modules so a test cannot satisfy the check.
            let content = content
                .split_once("#[cfg(test)]\nmod tests")
                .map_or(content.as_str(), |(code, _)| code);
            combined.push_str(content);
            combined.push('\n');
        }

        let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
        let bytes = combined.as_bytes();
        let mut unused = Vec::new();
        for import in RUNTIME_IMPORTS {
            let needle = format!("RtImport::{:?}", import.id);
            let mut found = false;
            let mut offset = 0;
            while let Some(rel) = combined[offset..].find(&needle) {
                let end = offset + rel + needle.len();
                if !bytes.get(end).is_some_and(|&b| is_ident(b)) {
                    found = true;
                    break;
                }
                offset = end;
            }
            if !found {
                unused.push(import.symbol);
            }
        }
        assert!(
            unused.is_empty(),
            "runtime imports never referenced in baml_cranelift: {unused:?}"
        );
    }

    /// Imports wrapped in anchor stubs, as declared before the shared table
    /// existed. The table's effects must reproduce this set exactly.
    const ANCHORED: &[&str] = &[
        "baml_rt_alloc",
        "baml_rt_alloc_array",
        "baml_rt_alloc_bound_method",
        "baml_rt_alloc_bound_method_typed",
        "baml_rt_alloc_cell",
        "baml_rt_alloc_closure",
        "baml_rt_alloc_instance",
        "baml_rt_alloc_map",
        "baml_rt_alloc_realized_func",
        "baml_rt_alloc_string",
        "baml_rt_alloc_tuple",
        "baml_rt_array_clear",
        "baml_rt_array_concat",
        "baml_rt_array_filled",
        "baml_rt_array_get",
        "baml_rt_array_insert",
        "baml_rt_array_join_start",
        "baml_rt_array_pop",
        "baml_rt_array_primitive_sort",
        "baml_rt_array_push",
        "baml_rt_array_remove_at",
        "baml_rt_array_reverse",
        "baml_rt_array_set",
        "baml_rt_array_slice",
        "baml_rt_array_splice",
        "baml_rt_bigint_binop",
        "baml_rt_bigint_from_i64",
        "baml_rt_bigint_from_le_bytes",
        "baml_rt_bigint_neg",
        "baml_rt_bytes_concat",
        "baml_rt_bytes_from_raw",
        "baml_rt_bytes_slice",
        "baml_rt_bytes_sort",
        "baml_rt_bytes_to_string_lossy",
        "baml_rt_bytes_zeroes",
        "baml_rt_call_any_check_ret",
        "baml_rt_call_any_prepare",
        "baml_rt_call_value_prepare",
        "baml_rt_cancel_token_any",
        "baml_rt_cancel_token_new",
        "baml_rt_compare_structural_default_start",
        "baml_rt_current_package",
        "baml_rt_deep_copy",
        "baml_rt_dispatch_binary_op_start",
        "baml_rt_driver_resume",
        "baml_rt_eprintln_start",
        "baml_rt_error_context_to_string_start",
        "baml_rt_eval_type_template",
        "baml_rt_hash_structural_default_start",
        "baml_rt_json_from_start",
        "baml_rt_json_parse_start",
        "baml_rt_json_stringify_start",
        "baml_rt_json_to_start",
        "baml_rt_make_virtual_bound_method",
        "baml_rt_make_virtual_func",
        "baml_rt_map_clear",
        "baml_rt_map_entries",
        "baml_rt_map_entry_at",
        "baml_rt_map_get_or_insert_start",
        "baml_rt_map_get_or_null_start",
        "baml_rt_map_get_start",
        "baml_rt_map_has_start",
        "baml_rt_map_remove_start",
        "baml_rt_map_set_start",
        "baml_rt_rethrow",
        "baml_rt_safepoint_or_overflow",
        "baml_rt_safepoint_poll",
        "baml_rt_semaphore_admit_permit",
        "baml_rt_semaphore_new",
        "baml_rt_spawn_closure_typed",
        "baml_rt_spawn_plan_direct",
        "baml_rt_specialize_callable",
        "baml_rt_stack_trace_to_string",
        "baml_rt_string_chars",
        "baml_rt_string_concat",
        "baml_rt_string_from_utf8",
        "baml_rt_string_slice",
        "baml_rt_string_to_utf8",
        "baml_rt_sync_enter",
        "baml_rt_sync_held",
        "baml_rt_task_report",
        "baml_rt_task_stack",
        "baml_rt_throw",
        "baml_rt_trap",
        "baml_rt_unimplemented_native_stdlib",
        "baml_rt_value_eq_start",
        "baml_rt_value_to_string_default_start",
        "baml_rt_value_to_string_start",
        "baml_rt_virtual_field_get",
        "baml_rt_virtual_field_set",
        "baml_rt_virtual_resolve",
    ];

    /// Scheduler stubs called without an anchor because they switch stacks.
    const NAKED_SUSPEND: &[&str] = &[
        "baml_rt_async_await",
        "baml_rt_await_any",
        "baml_rt_await_slow",
        "baml_rt_collect_garbage",
        "baml_rt_semaphore_wait_permit",
        "baml_rt_sleep",
        "baml_rt_sync_atomic_wait",
        "baml_rt_yield",
    ];

    #[test]
    fn runtime_import_classification_matches_native_anchoring() {
        let anchored: BTreeSet<&str> = RUNTIME_IMPORTS
            .iter()
            .filter(|i| i.availability != Availability::PackMain && i.collects_in_place())
            .map(|i| i.symbol)
            .collect();
        assert_eq!(anchored, ANCHORED.iter().copied().collect());

        let naked: BTreeSet<&str> = RUNTIME_IMPORTS
            .iter()
            .filter(|i| i.availability != Availability::PackMain && i.effects.may_suspend())
            .map(|i| i.symbol)
            .collect();
        assert_eq!(naked, NAKED_SUSPEND.iter().copied().collect());

        // Everything else is a non-safepoint helper for `gc_verify`.
        for import in RUNTIME_IMPORTS {
            if import.availability == Availability::PackMain {
                continue;
            }
            let listed =
                ANCHORED.contains(&import.symbol) || NAKED_SUSPEND.contains(&import.symbol);
            assert_eq!(
                import.is_safepoint(),
                listed,
                "{} safepoint classification changed",
                import.symbol
            );
        }
    }
}
