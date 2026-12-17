//! MIR to WebAssembly lowering.
//!
//! Emits either:
//! - a **relocatable `.o` object file** ([`compile_object`], [`compile_object_with_image`])
//!   for Option A linking via `baml-lld -flavor wasm --gc-sections`, or
//! - a **single-pass standalone dynamic `.wasm` module** ([`compile_dynamic`],
//!   [`compile`]) for `reflect.Package.compile` and unit tests.

mod calls;
mod func;
mod heap_ops;
mod places;
mod rt;
mod statics;
mod stubs;
mod suspend;
mod values;

use std::collections::BTreeSet;

use baml_bcu::{LocalTypeDecl, mir::OptLevel};
use baml_mir_linker::{LinkedMirProgram, PackageIdx};
use baml_native_plan::{
    CompileRoots,
    reach::{CompiledFuncId, HookKind, ReachOptions, ReachableSet},
    reloc::IdRelocation,
    runtime_imports::RtImport,
};
pub use rt::import_signature as runtime_import_signature;
use rustc_hash::FxHashMap;
use wasm_encoder::ValType;

use crate::{
    config::{ModuleBases, RuntimeConfig, WorkerLayout},
    error::EmitError,
    ir::{FuncId, Function, FunctionAbi, Inst, Operand, ParamKind, Terminator, TypeId},
    module::ModuleBuilder,
};

/// Whether compiled code includes the runtime's extra checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RuntimeProfile {
    /// Inline single-threaded wasm fast paths.
    #[default]
    Release,
    /// Allocate every instance through the runtime (no inline bump allocation).
    Checked,
}

/// Options for compilation.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools, reason = "independent on/off options")]
pub struct CompileOptions {
    pub opt_level: OptLevel,
    pub profile: RuntimeProfile,
    pub emit_names: bool,
    pub preemption_polls: bool,
    pub export_functions: bool,
}

impl Default for CompileOptions {
    fn default() -> Self {
        Self {
            opt_level: OptLevel::Two,
            profile: RuntimeProfile::Release,
            emit_names: true,
            preemption_polls: true,
            export_functions: false,
        }
    }
}

/// How a packed executable dispatches to the program's exported functions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackMode {
    Single {
        func_index: u32,
        display_name: String,
    },
    Subcommands(Vec<PackTargetSpec>),
}

/// One subcommand of [`PackMode::Subcommands`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackTargetSpec {
    pub func_index: u32,
    pub display_name: String,
    pub subcommand_name: String,
}

/// A MIR construct the lowering does not support.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unsupported MIR in `{function}`: {construct}: {detail}")]
pub struct UnsupportedMir {
    pub function: String,
    pub construct: String,
    pub detail: String,
}

/// An error from compiling MIR to WebAssembly.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CompileError {
    #[error(transparent)]
    UnsupportedMir(#[from] UnsupportedMir),
    #[error(transparent)]
    Emit(#[from] EmitError),
    #[error("{0}")]
    Module(String),
}

/// One imported runtime function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedFunction {
    pub name: String,
    pub params: Vec<wasm_encoder::ValType>,
    pub results: Vec<wasm_encoder::ValType>,
}

/// Result of compiling MIR to WebAssembly (either relocatable `.o` or dynamic `.wasm`).
#[derive(Debug, Clone)]
pub struct WasmObject {
    /// Encoded bytes (`.o` for [`compile_object`], `.wasm` for [`compile_dynamic`]/[`compile`]).
    pub bytes: Vec<u8>,
    /// Bytes of linear memory used from `data_base` (dynamic mode; 0 in `.o` mode).
    pub data_len: u32,
    /// Table slots used from `table_base` (dynamic mode; 0 in `.o` mode).
    pub table_len: u32,
    /// Number of safepoint sites emitted.
    pub site_count: u32,
    /// Absolute address of `BAML_PROGRAM` descriptor (dynamic mode; 0 in `.o` mode).
    pub descriptor_addr: u32,
    /// Imported functions, in declaration order.
    pub imports: Vec<ImportedFunction>,
    /// Rust crates whose `rust` functions the program calls.
    pub needed_rust_crates: BTreeSet<String>,
    /// All reachable BEP-092 `rust "<crate>"` targets (stdlib and user crates).
    pub needed_rust_crate_targets: Vec<baml_native_plan::NeededRustCrate>,
    /// Reachable BEP-092 `rust` native C-ABI symbol names (populated for
    /// compile-enabled hosts so `baml-lld` exports them for dynamic modules).
    pub rust_fn_symbols: Vec<String>,
    /// Number of compiled BAML functions.
    pub functions: usize,
    /// Total defined wasm functions (BAML functions, stubs, resume thunks).
    pub defined_functions: usize,
    /// Number of static type objects.
    pub static_type_count: u32,
}

/// The worker layout of `bex2_abi`.
pub fn worker_layout() -> WorkerLayout {
    WorkerLayout {
        stack_limit: u32_of(bex2_abi::OS_WORKER_STACK_LIMIT_OFFSET),
        top_fp: u32_of(bex2_abi::OS_WORKER_TOP_FP_OFFSET),
        status: u32_of(bex2_abi::OS_WORKER_STATUS_OFFSET),
        resume_value: u32_of(bex2_abi::OS_WORKER_RESUME_VALUE_OFFSET),
    }
}

pub(crate) fn u32_of(v: usize) -> u32 {
    u32::try_from(v).expect("value fits u32")
}

pub(crate) fn i32_of(v: usize) -> i32 {
    i32::try_from(v).expect("value fits i32")
}

/// Module-wide lowering state.
pub(crate) struct ModCx<'a> {
    pub(crate) program: &'a LinkedMirProgram,
    pub(crate) reach: &'a ReachableSet,
    pub(crate) options: &'a CompileOptions,
    pub(crate) mb: ModuleBuilder,
    pub(crate) internal: Vec<FuncId>,
    pub(crate) trampolines: FxHashMap<CompiledFuncId, FuncId>,
    pub(crate) rt_imports: FxHashMap<RtImport, FuncId>,
    pub(crate) named_imports: FxHashMap<String, FuncId>,
    pub(crate) imports: Vec<ImportedFunction>,
    pub(crate) statics: statics::StaticLayout,
    pub(crate) may_suspend: Vec<bool>,
    pub(crate) recursive_scc: Vec<u32>,
    pub(crate) tramp_ty: TypeId,
    pub(crate) reloc: IdRelocation,
    pub(crate) target: &'a Target,
}

/// A package compiled at run time, to load into a running program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DynamicSpec {
    pub reloc: IdRelocation,
    pub package: PackageIdx,
    pub type_def_base: u32,
    pub type_def_count: u32,
    pub global_base: u32,
    pub global_count: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum Target {
    #[default]
    Static,
    StaticWithImage(Vec<u8>),
    Dynamic(DynamicSpec),
}

impl Target {
    pub(crate) const fn reloc(&self) -> Option<&IdRelocation> {
        match self {
            Self::Dynamic(d) => Some(&d.reloc),
            _ => None,
        }
    }
}

/// Output mode: relocatable `.o` (Option A `wasm-ld`) vs dynamic `.wasm`.
#[derive(Debug, Clone, Copy)]
enum OutputMode {
    Object,
    Dynamic(ModuleBases),
}

/// Compiles a linked program to a **relocatable `.o` object file** for Option A
/// linking via `baml-lld -flavor wasm --gc-sections`.
pub fn compile_object(
    program: &LinkedMirProgram,
    roots: &CompileRoots,
    pack: Option<&PackMode>,
    options: &CompileOptions,
) -> Result<WasmObject, CompileError> {
    compile_impl(
        program,
        roots,
        pack,
        OutputMode::Object,
        options,
        &Target::Static,
    )
}

/// [`compile_object`] for a program that can compile packages at run time via
/// the sidecar `compiler.wasm` (carries LZ4-compressed `host_image` and dynamic link keys).
pub fn compile_object_with_image(
    program: &LinkedMirProgram,
    roots: &CompileRoots,
    pack: Option<&PackMode>,
    options: &CompileOptions,
    host_image: Vec<u8>,
) -> Result<WasmObject, CompileError> {
    compile_impl(
        program,
        roots,
        pack,
        OutputMode::Object,
        options,
        &Target::StaticWithImage(host_image),
    )
}

/// Compiles a linked program to a standalone dynamic `.wasm` module (with fixed bases).
pub fn compile(
    program: &LinkedMirProgram,
    roots: &CompileRoots,
    pack: Option<&PackMode>,
    bases: ModuleBases,
    options: &CompileOptions,
) -> Result<WasmObject, CompileError> {
    compile_impl(
        program,
        roots,
        pack,
        OutputMode::Dynamic(bases),
        options,
        &Target::Static,
    )
}

/// [`compile`] with an embedded `host_image` for dynamic mode.
pub fn compile_with_image(
    program: &LinkedMirProgram,
    roots: &CompileRoots,
    pack: Option<&PackMode>,
    bases: ModuleBases,
    options: &CompileOptions,
    host_image: Vec<u8>,
) -> Result<WasmObject, CompileError> {
    compile_impl(
        program,
        roots,
        pack,
        OutputMode::Dynamic(bases),
        options,
        &Target::StaticWithImage(host_image),
    )
}

const COMPILE_NATIVE_SYMBOL: &str = "__baml_rust_M_7_reflect_0_7_Package_9__ucompile";

/// Whether code reachable from `roots` calls `reflect.Package.compile`.
pub fn reaches_runtime_compile(program: &LinkedMirProgram, roots: &CompileRoots) -> bool {
    let reach = baml_native_plan::reach::analyze_with(
        program,
        roots,
        ReachOptions {
            runtime_compile_natives: true,
            open_world: false,
        },
    );
    reach
        .rust_fns()
        .any(|f| f.symbol_name == COMPILE_NATIVE_SYMBOL)
}

fn seed_language_roots(program: &LinkedMirProgram, roots: &CompileRoots) -> CompileRoots {
    let mut r = roots.clone();
    for pkg in &program.packages {
        if matches!(pkg.kind, baml_mir_linker::PackageKind::Language(_)) {
            for raw in pkg.func_range.clone() {
                let fid = baml_bcu::FuncId::new(raw);
                if !r.funcs.contains(&fid) {
                    r.funcs.push(fid);
                }
            }
            for raw in pkg.type_def_range.clone() {
                let tid = baml_bcu::TypeDefId::new(raw);
                if !r.types.contains(&tid) {
                    r.types.push(tid);
                }
            }
            for raw in pkg.global_range.clone() {
                let gid = baml_bcu::GlobalId::new(raw);
                if !r.globals.contains(&gid) {
                    r.globals.push(gid);
                }
            }
        }
    }
    r
}

/// Computes the non-stdlib user Rust crates reachable for a Wasm compilation,
/// matching the exact effective roots and `ReachOptions` used by
/// [`compile_object`] / [`compile_object_with_image`].
pub fn reachable_user_rust_crates(
    program: &LinkedMirProgram,
    roots: &CompileRoots,
    with_image: bool,
) -> Vec<baml_native_plan::NeededRustCrate> {
    let seeded_roots;
    let effective_roots = if with_image {
        seeded_roots = seed_language_roots(program, roots);
        &seeded_roots
    } else {
        roots
    };
    baml_native_plan::reach::analyze_with(
        program,
        effective_roots,
        ReachOptions {
            runtime_compile_natives: true,
            open_world: false,
        },
    )
    .needed_rust_crate_targets
    .into_iter()
    .filter(|c| !c.is_stdlib)
    .collect()
}

/// Compiles a dynamic package for `reflect.Package.compile` (single-pass `.wasm`).
pub fn compile_dynamic(
    program: &LinkedMirProgram,
    roots: &CompileRoots,
    bases: ModuleBases,
    options: &CompileOptions,
    spec: DynamicSpec,
) -> Result<WasmObject, CompileError> {
    compile_impl(
        program,
        roots,
        None,
        OutputMode::Dynamic(bases),
        options,
        &Target::Dynamic(spec),
    )
}

fn compile_impl(
    program: &LinkedMirProgram,
    roots: &CompileRoots,
    pack: Option<&PackMode>,
    mode: OutputMode,
    options: &CompileOptions,
    target: &Target,
) -> Result<WasmObject, CompileError> {
    if let OutputMode::Dynamic(bases) = mode {
        if bases.table_base == 0 {
            return Err(CompileError::Emit(EmitError::Module(
                "dynamic table_base must be >= 1".into(),
            )));
        }
        if bases.site_base == 0 {
            return Err(CompileError::Emit(EmitError::Module(
                "dynamic site_base must be >= 1".into(),
            )));
        }
    }

    // When compiling a host that enables `reflect.Package.compile`
    // (`StaticWithImage`), seed every built-in language-package declaration so
    // `program.o` emits all stdlib `__baml_class_*` / `__baml_enum_*` slots and
    // `needed_rust_crates` + `rust_fn_symbols` cover the full stdlib native
    // surface for dynamically compiled packages. Ordinary hosts stay minimal.
    let seeded_roots;
    let effective_roots = if matches!(target, Target::StaticWithImage(_)) {
        seeded_roots = seed_language_roots(program, roots);
        &seeded_roots
    } else {
        roots
    };

    let reach = baml_native_plan::reach::analyze_with(
        program,
        effective_roots,
        ReachOptions {
            runtime_compile_natives: true,
            open_world: matches!(mode, OutputMode::Dynamic(_)),
        },
    );

    let mut config = match mode {
        OutputMode::Object => RuntimeConfig::for_object(worker_layout()),
        OutputMode::Dynamic(_) => RuntimeConfig::new(worker_layout()),
    };
    config.emit_names = options.emit_names;
    let mut mb = match mode {
        OutputMode::Object => ModuleBuilder::new_object(config),
        OutputMode::Dynamic(bases) => ModuleBuilder::new_dynamic(config, bases),
    };
    let tramp_ty = mb.func_type(&stubs::TRAMPOLINE_PARAMS, &[]);

    let mut internal = Vec::with_capacity(reach.funcs.len());
    for spec in &reach.funcs {
        let (params, results) = func::internal_signature(spec);
        internal.push(mb.declare_baml_function(&spec.symbol_name, &params, &results));
    }

    let analysis = suspend::analyze_may_suspend(program, &reach, options.preemption_polls);
    let mut cx = ModCx {
        program,
        reach: &reach,
        options,
        mb,
        internal,
        trampolines: FxHashMap::default(),
        rt_imports: FxHashMap::default(),
        named_imports: FxHashMap::default(),
        imports: Vec::new(),
        statics: statics::StaticLayout::default(),
        may_suspend: analysis.may_suspend,
        recursive_scc: analysis.recursive_scc,
        tramp_ty,
        reloc: target.reloc().cloned().unwrap_or_default(),
        target,
    };

    let stubs = stubs::declare_stubs(&mut cx);
    cx.trampolines.clone_from(&stubs.trampolines);
    let plan = statics::prepare_plan(&mut cx, &stubs);
    let desc_seg = statics::emit_statics(&mut cx, roots, pack, &plan, &stubs)?;

    for (i, spec) in reach.funcs.iter().enumerate() {
        let f = func::lower_function(&mut cx, spec)?;
        cx.mb.define_function(cx.internal[i], &f)?;
    }
    stubs::define_stubs(&mut cx, &stubs)?;

    if matches!(mode, OutputMode::Object) {
        emit_register_hooks(&mut cx, &stubs)?;
    }

    if options.export_functions {
        for (i, spec) in reach.funcs.iter().enumerate() {
            cx.mb.export_function(cx.internal[i], &spec.symbol_name);
        }
    }

    let imports = std::mem::take(&mut cx.imports);
    let static_type_count = u32_of(reach.static_types.len());
    let rust_fn_symbols = if matches!(target, Target::StaticWithImage(_)) {
        reach.rust_fns().map(|f| f.symbol_name.clone()).collect()
    } else {
        Vec::new()
    };

    match mode {
        OutputMode::Object => {
            let out = cx.mb.finish_object()?;
            Ok(WasmObject {
                bytes: out.bytes,
                data_len: 0,
                table_len: 0,
                site_count: out.site_count,
                descriptor_addr: 0,
                imports,
                needed_rust_crates: reach.needed_rust_crates.clone(),
                needed_rust_crate_targets: reach.needed_rust_crate_targets.clone(),
                rust_fn_symbols,
                functions: reach.funcs.len(),
                defined_functions: out.defined_functions,
                static_type_count,
            })
        }
        OutputMode::Dynamic(_) => {
            cx.mb
                .export_data_global(bex2_abi::PROGRAM_DESCRIPTOR_EXPORT, desc_seg);
            let defined_functions = cx.mb.defined_function_count();
            let out = cx.mb.finish_dynamic()?;
            let descriptor_addr = out.seg_addrs[desc_seg.index() as usize];
            Ok(WasmObject {
                bytes: out.bytes,
                data_len: out.data_len,
                table_len: out.table_len,
                site_count: out.site_count,
                descriptor_addr,
                imports,
                needed_rust_crates: reach.needed_rust_crates.clone(),
                needed_rust_crate_targets: reach.needed_rust_crate_targets.clone(),
                rust_fn_symbols,
                functions: reach.funcs.len(),
                defined_functions,
                static_type_count,
            })
        }
    }
}

/// Returns `true` when the program requires the full resumable host-boundary
/// JSON/Display codec (custom `FromJson`/`ToJson` hooks, non-`baml.errors`
/// `ToString` hooks, `@json.flatten`/`@json.fallback` fields, or dynamic
/// compilation). Built-in `baml.errors.*` `ToString` hooks (such as
/// `baml.errors.Context`) are invoked directly by the lean error renderer and
/// do not require the full resumable codec.
fn needs_full_embed_codec(cx: &ModCx<'_>, stubs: &stubs::Stubs) -> bool {
    if matches!(cx.target, Target::StaticWithImage(_)) {
        return true;
    }
    for h in &stubs.class_hooks {
        match h.kind {
            HookKind::FromJson | HookKind::ToJson => return true,
            HookKind::ToString => {
                let (pkg, def) = cx.program.type_def(h.class);
                let is_builtin_error = matches!(
                    cx.program.packages[pkg.as_usize()].kind,
                    baml_mir_linker::PackageKind::Language(_)
                ) && def.namespace.first().is_some_and(|n| n == "errors");
                if !is_builtin_error {
                    return true;
                }
            }
            HookKind::Eq | HookKind::Hash | HookKind::Cleanup => {}
        }
    }
    for &tid in &cx.reach.types {
        if let LocalTypeDecl::Class(cls) = &cx.program.type_def(tid).1.decl
            && cls.fields.iter().any(|f| f.json_flatten || f.json_fallback)
        {
            return true;
        }
    }
    false
}

/// Returns `true` when the program uses runtime type-algebra operations
/// (`baml_rt_is_type`, `baml.reflect`, or associated-type projections) that
/// need canonical `baml_type::normalize` hashing, equivalence, or projection.
fn needs_type_algebra(cx: &ModCx<'_>) -> bool {
    if cx.rt_imports.contains_key(&RtImport::IsType) {
        return true;
    }
    if cx
        .reach
        .rust_fns()
        .any(|f| f.symbol_name.contains("reflect"))
    {
        return true;
    }
    for &tid in &cx.reach.types {
        if let LocalTypeDecl::Class(cls) = &cx.program.type_def(tid).1.decl
            && cls
                .fields
                .iter()
                .any(|f| matches!(f.ty, baml_type::RuntimeTy::AssociatedTypeProjection { .. }))
        {
            return true;
        }
    }
    false
}

/// Emits the link-time `baml_wasm_register_hooks(descriptor: i32) -> i32`
/// function in `program.o`. Calling `baml_wasm_enable_full_embed_codec`,
/// `baml_wasm_enable_type_algebra`, and `baml_wasm_enable_runtime_compile` only
/// when actually needed lets `wasm-ld --gc-sections` dead-strip all three
/// subsystems from ordinary programs.
fn emit_register_hooks(cx: &mut ModCx<'_>, stubs: &stubs::Stubs) -> Result<(), CompileError> {
    let want_full_codec = needs_full_embed_codec(cx, stubs);
    let want_type_algebra = !want_full_codec && needs_type_algebra(cx);
    let want_rt_compile = matches!(cx.target, Target::StaticWithImage(_));

    let full_codec_fn =
        want_full_codec.then(|| cx.import_named("baml_wasm_enable_full_embed_codec", &[], &[]));
    let type_algebra_fn =
        want_type_algebra.then(|| cx.import_named("baml_wasm_enable_type_algebra", &[], &[]));
    let rt_compile_fn = want_rt_compile.then(|| {
        cx.import_named(
            "baml_wasm_enable_runtime_compile",
            &[ValType::I32],
            &[ValType::I32],
        )
    });

    let hook_fid =
        cx.mb
            .declare_raw_function("baml_wasm_register_hooks", &[ValType::I32], &[ValType::I32]);
    cx.mb
        .export_linker_symbol(hook_fid, "baml_wasm_register_hooks");

    let mut f = Function::new(
        "baml_wasm_register_hooks",
        FunctionAbi::Raw,
        &[ParamKind::Scalar(ValType::I32)],
        &[ValType::I32],
    );
    let desc_param = f.param(0)[0];
    let b0 = f.entry();
    if let Some(enable_codec) = full_codec_fn {
        f.push(b0, Inst::Call(enable_codec));
    }
    if let Some(enable_ta) = type_algebra_fn {
        f.push(b0, Inst::Call(enable_ta));
    }
    if let Some(enable_rt) = rt_compile_fn {
        let rc = f.new_local(ValType::I32, crate::ir::LocalClass::Scalar);
        f.push(b0, Inst::local_get(desc_param));
        f.push(b0, Inst::Call(enable_rt));
        f.push(b0, Inst::local_set(rc));
        f.terminate(b0, Terminator::Return(vec![Operand::Local(rc)]));
    } else {
        f.terminate(b0, Terminator::Return(vec![Operand::I32(0)]));
    }
    cx.mb.define_function(hook_fid, &f)?;
    Ok(())
}
