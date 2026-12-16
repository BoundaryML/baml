//! Pre-declared Cranelift function/data symbols, runtime helper imports,
//! anchor stubs, and read-only declaration snapshots for parallel codegen.

use std::{marker::PhantomData, ops::Deref};

use baml_bcu::{FuncId, LocalTypeDecl, TypeDefId};
use baml_mir_linker::{LinkedMirProgram, PackageIdx, PackageKind};
pub(crate) use baml_native_plan::runtime_imports::RtRet;
use baml_native_plan::runtime_imports::{AbiType, RtImport, RtKind};
use bex2_abi::{
    EXPORT_TABLE_SYMBOL, GLOBAL_COUNT_SYMBOL, PACK_DISPATCH_SYMBOL, PROGRAM_INIT_SYMBOL,
    STACK_MAPS_SYMBOL, STATIC_FN_PTRS_SYMBOL, STATIC_META_SYMBOL, STATIC_TABLES_SYMBOL,
    UNWIND_TABLE_SYMBOL,
};
use bex2_heap_types::SmallStringObject;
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

/// Expands a backend-neutral [`AbiType`] to 64-bit native CLIF parameter/return types.
const fn abi_type_to_clif(ty: AbiType) -> &'static [ir::Type] {
    match ty {
        AbiType::Ptr | AbiType::Usize | AbiType::I64 => &[types::I64],
        AbiType::I32 => &[types::I32],
        AbiType::I8 => &[types::I8],
        AbiType::F64 => &[types::F64],
        AbiType::Value => &[types::I64, types::I64],
    }
}

fn declare_rt_sig<M: Module>(
    module: &mut M,
    name: &str,
    sig: Signature,
    ret: RtRet,
    kind: RtKind,
) -> EmitResult<RuntimeCallSpec> {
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

/// Declares a runtime helper from its [`baml_native_plan::runtime_imports`] descriptor.
fn declare_rt_abi<M: Module>(
    module: &mut M,
    c_conv: CallConv,
    name: &str,
    params: &[AbiType],
    results: &[AbiType],
    ret: RtRet,
    kind: RtKind,
) -> EmitResult<RuntimeCallSpec> {
    let mut sig = Signature::new(c_conv);
    for &p in params {
        sig.params
            .extend(abi_type_to_clif(p).iter().map(|&t| c_abi_param(t)));
    }
    for &r in results {
        sig.returns
            .extend(abi_type_to_clif(r).iter().map(|&t| c_abi_param(t)));
    }
    declare_rt_sig(module, name, sig, ret, kind)
}

/// Declares a BEP-092 `rust function` import (and its anchor stub if anchored).
fn declare_bep092_fn<M: Module>(
    module: &mut M,
    c_conv: CallConv,
    name: &str,
    params: &[ir::Type],
    ret: RtRet,
    kind: RtKind,
) -> EmitResult<RuntimeCallSpec> {
    let trailing: &[ir::Type] = match ret {
        RtRet::Out | RtRet::Resumable | RtRet::Prepared => &[P],
        RtRet::Void | RtRet::Int | RtRet::Bool | RtRet::WordBool | RtRet::Float | RtRet::Pair => {
            &[]
        }
    };
    let returns: &[ir::Type] = match ret {
        RtRet::Void | RtRet::Out => &[],
        RtRet::Int | RtRet::WordBool | RtRet::Prepared => &[P],
        RtRet::Bool | RtRet::Resumable => &[types::I8],
        RtRet::Float => &[types::F64],
        RtRet::Pair => &[P, P],
    };
    let mut sig = Signature::new(c_conv);
    sig.params
        .extend(params.iter().chain(trailing).map(|&p| c_abi_param(p)));
    sig.returns.extend(returns.iter().map(|&r| c_abi_param(r)));
    declare_rt_sig(module, name, sig, ret, kind)
}

/// A pointer-sized word.
const P: ir::Type = types::I64;

/// Generates [`RuntimeFuncs`] from [`baml_native_plan::with_runtime_imports!`].
///
/// `PackMain` (`baml_rt_main`) is handled separately by `CompiledSymbols::c_main_fn`
/// and skipped here; `NativeAsync` rows are `Option<Rt<_>>`.
macro_rules! define_cranelift_runtime_funcs {
    (@ty Always $ret:ident) => { Rt<ret::$ret> };
    (@ty NativeAsync $ret:ident) => { Option<Rt<ret::$ret>> };
    (@ty PackMain $ret:ident) => { () };

    (@decl Always $module:ident $c_conv:ident $cond:ident $sym:literal ($($p:ident),*) -> ($($r:ident),*) [$ret:ident] $kind:ident) => {
        Rt(
            declare_rt_abi(
                $module,
                $c_conv,
                $sym,
                &[$(AbiType::$p),*],
                &[$(AbiType::$r),*],
                RtRet::$ret,
                RtKind::$kind,
            )?,
            PhantomData,
        )
    };
    (@decl NativeAsync $module:ident $c_conv:ident $cond:ident $sym:literal ($($p:ident),*) -> ($($r:ident),*) [$ret:ident] $kind:ident) => {
        if $cond {
            Some(Rt(
                declare_rt_abi(
                    $module,
                    $c_conv,
                    $sym,
                    &[$(AbiType::$p),*],
                    &[$(AbiType::$r),*],
                    RtRet::$ret,
                    RtKind::$kind,
                )?,
                PhantomData,
            ))
        } else {
            None
        }
    };
    (@decl PackMain $module:ident $c_conv:ident $cond:ident $sym:literal ($($p:ident),*) -> ($($r:ident),*) [$ret:ident] $kind:ident) => {
        ()
    };

    (@get Always $e:expr) => { Some(&*$e) };
    (@get NativeAsync $e:expr) => { $e.as_deref() };
    (@get PackMain $e:expr) => { None };

    (@field Always $field:ident) => { Some(stringify!($field)) };
    (@field NativeAsync $field:ident) => { Some(stringify!($field)) };
    (@field PackMain $field:ident) => { None };

    (@lookup Always $e:expr, $sym:literal) => { &*$e };
    (@lookup NativeAsync $e:expr, $sym:literal) => {
        $e.as_deref().unwrap_or_else(|| panic!("runtime helper `{}` not declared", $sym))
    };
    (@lookup PackMain $e:expr, $sym:literal) => {
        panic!("runtime helper `{}` is PackMain, not in RuntimeFuncs", $sym)
    };

    ($(
        $variant:ident / $field:ident : $kind:ident $sym:literal ( $($p:ident),* ) -> ( $($r:ident),* ) [$ret:ident],
            $effects:expr, $avail:ident;
    )*) => {
        /// All `baml_rt_*` C-ABI runtime helpers imported by compiled code.
        #[derive(Debug, Clone)]
        #[allow(dead_code)]
        pub(crate) struct RuntimeFuncs {
            $(pub $field: define_cranelift_runtime_funcs!(@ty $avail $ret),)*
        }

        impl RuntimeFuncs {
            #[cfg(test)]
            const FIELDS: &[Option<&str>] = &[$(define_cranelift_runtime_funcs!(@field $avail $field)),*];

            /// Declares every helper (and the anchor stubs of anchored ones) in table order.
            pub(crate) fn declare<M: Module>(
                module: &mut M,
                c_conv: CallConv,
                needs_native_async: bool,
            ) -> EmitResult<Self> {
                $(let $field = define_cranelift_runtime_funcs!(
                    @decl $avail module c_conv needs_native_async $sym ($($p),*) -> ($($r),*) [$ret] $kind
                );)*
                Ok(Self { $($field),* })
            }

            /// Looks up a declared runtime helper by its backend-neutral [`RtImport`].
            pub(crate) fn get(&self, imp: RtImport) -> &RuntimeCallSpec {
                match imp {
                    $(RtImport::$variant => define_cranelift_runtime_funcs!(@lookup $avail self.$field, $sym),)*
                }
            }

            fn specs(&self) -> impl Iterator<Item = &RuntimeCallSpec> {
                [$(define_cranelift_runtime_funcs!(@get $avail self.$field)),*].into_iter().flatten()
            }
        }
    };
}

baml_native_plan::with_runtime_imports!(define_cranelift_runtime_funcs);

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
            let call = declare_bep092_fn(module, c_conv, &spec.symbol_name, &params, ret, kind)?;
            bep092_rust_funcs.insert(spec.fid, call);
        }

        // 4. Build & Borsh-serialize StaticProgramMetadata and declare runtime pointer tables.
        let bep092_handles: FxHashMap<FuncId, CraneliftFuncId> = bep092_rust_funcs
            .iter()
            .map(|(&fid, spec)| (fid, spec.rt_func_id))
            .collect();
        let static_meta_plan = rodata::prepare_static_metadata(
            program,
            reach,
            &trampolines,
            &class_hook_funcs,
            &bep092_handles,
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

pub(crate) trait CallValAbiClifExt {
    /// The CLIF words this value occupies at an internal call boundary.
    fn clif_types(self) -> &'static [ir::Type];
}

impl CallValAbiClifExt for CallValAbi {
    fn clif_types(self) -> &'static [ir::Type] {
        match self {
            Self::Boxed => &[types::I64, types::I64],
            Self::Int => &[types::I64],
            Self::Float => &[types::F64],
            Self::Bool => &[types::I8],
        }
    }
}

pub(crate) trait ScalarAbiClifExt {
    fn clif_type(self) -> ir::Type;
    /// Converts a boxed scalar's `i64` payload to this ABI's register value.
    fn unbox_payload(self, b: &mut FunctionBuilder<'_>, pay: ir::Value) -> ir::Value;
    /// Converts a register value (an `i8` or `i64` bool) to a boxed scalar's
    /// `i64` payload.
    fn box_payload(self, b: &mut FunctionBuilder<'_>, v: ir::Value) -> ir::Value;
    /// A fresh zero of this ABI's register type.
    fn zero(self, b: &mut FunctionBuilder<'_>) -> ir::Value;
}

impl ScalarAbiClifExt for ScalarAbi {
    fn clif_type(self) -> ir::Type {
        match self {
            Self::Int => types::I64,
            Self::Float => types::F64,
            Self::Bool => types::I8,
        }
    }

    fn unbox_payload(self, b: &mut FunctionBuilder<'_>, pay: ir::Value) -> ir::Value {
        match self {
            Self::Int => pay,
            Self::Float => b.ins().bitcast(types::F64, MemFlagsData::new(), pay),
            Self::Bool => b.ins().ireduce(types::I8, pay),
        }
    }

    fn box_payload(self, b: &mut FunctionBuilder<'_>, v: ir::Value) -> ir::Value {
        match self {
            Self::Int => v,
            Self::Float => b.ins().bitcast(types::I64, MemFlagsData::new(), v),
            Self::Bool if b.func.dfg.value_type(v) == types::I64 => v,
            Self::Bool => b.ins().uextend(types::I64, v),
        }
    }

    fn zero(self, b: &mut FunctionBuilder<'_>) -> ir::Value {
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
            "baml_native_plan/src/reach.rs",
            "baml_native_plan/src/heap_ops.rs",
            "baml_bcu/src/mir/heap_op.rs",
            "baml_wasm/src/lower/values.rs",
            "baml_wasm/src/lower/calls.rs",
            "baml_wasm/src/lower/heap_ops.rs",
            "baml_wasm/src/lower/func.rs",
            "baml_wasm/src/lower/places.rs",
            "baml_wasm/src/lower/statics.rs",
        ]
        .into_iter()
        .map(|file| {
            std::fs::read_to_string(crates.join(file))
                .unwrap_or_else(|e| panic!("read {file}: {e}"))
        })
        .collect();
        let bytes = combined.as_bytes();
        let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
        let has_token = |needle: &str| {
            combined.match_indices(needle).any(|(at, _)| {
                let end = at + needle.len();
                matches!(
                    at.checked_sub(1).map(|i| bytes[i]),
                    Some(b'.' | b'[' | b':')
                ) && !bytes.get(end).is_some_and(|&b| is_ident(b))
            })
        };
        let to_pascal = |snake: &str| -> String {
            snake
                .split('_')
                .map(|part| {
                    let mut chars = part.chars();
                    match chars.next() {
                        Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
                        None => String::new(),
                    }
                })
                .collect()
        };
        let unused: Vec<&str> = RuntimeFuncs::FIELDS
            .iter()
            .copied()
            .flatten()
            .filter(|field| !has_token(field) && !has_token(&to_pascal(field)))
            .collect();
        assert!(unused.is_empty(), "unused runtime helpers: {unused:?}");
    }
}
