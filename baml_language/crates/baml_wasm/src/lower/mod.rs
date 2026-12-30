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

use std::{cell::RefCell, collections::BTreeSet, convert::Infallible};

use baml_bcu::{FuncId as MirFuncId, FuncKey, GlobalId, LocalTypeDecl, TypeDefId, mir::OptLevel};
use baml_mir_linker::{LinkedMirProgram, PackageIdx};
use baml_native_plan::{
    CompileRoots,
    reach::{CompiledFuncId, HookKind, ReachOptions, ReachableSet, seed_language_roots},
    reloc::IdRelocation,
    runtime_imports::RtImport,
    scion_plan::{BakedScionArena, DynamicPackagePlan, bake_dynamic_package_arena},
};
use bex2_abi::{
    ArenaDefinition, ArenaImage, HostSymbol, ImageAddress, ImageLayout, RuntimeAbi, Scion,
    ScionCode,
};
use bex2_heap_types::{ImageSection, Symbol};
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
        stack_floor: u32_of(bex2_abi::OS_WORKER_STACK_FLOOR_OFFSET),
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

/// Scion lowering state held in `ModCx` when compiling a dynamic `Scion`.
pub(crate) struct ScionLowerState<'a> {
    pub(crate) plan: &'a DynamicPackagePlan<'a>,
    pub(crate) arena: ArenaDefinition<Infallible, HostSymbol>,
    pub(crate) baked: BakedScionArena,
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
    pub(crate) may_recurse: Vec<bool>,
    pub(crate) recursive_scc: Vec<u32>,
    pub(crate) tramp_ty: TypeId,
    pub(crate) reloc: IdRelocation,
    pub(crate) target: &'a Target,
    pub(crate) scion: Option<RefCell<ScionLowerState<'a>>>,
    pub(crate) debug: baml_native_plan::debug_info::DebugTableBuilder,
}

impl ModCx<'_> {
    pub(crate) fn is_scion(&self) -> bool {
        self.scion.is_some()
    }

    pub(crate) fn is_foreign_func(&self, fid: MirFuncId) -> bool {
        self.scion
            .as_ref()
            .is_some_and(|sc| !sc.borrow().plan.is_local_func(fid))
    }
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

/// Whether code reachable from `roots` calls `reflect.Package.compile`.
pub fn reaches_runtime_compile(program: &LinkedMirProgram, roots: &CompileRoots) -> bool {
    baml_native_plan::reach::reaches_runtime_compile(program, roots)
}

/// Compiles a single dynamically loaded package into a relocatable [`Scion`]
/// (`ArenaImage` + `ScionCode::Wasm`) ready for `bex2_runtime::graft::graft_scion`.
///
/// Only functions declared in `plan.root_package()` are lowered; all references
/// to mounted packages (user packages, dynamic packages, and built-in stdlib
/// packages) are emitted as `HostSymbol::DependencyItem` fixups in the scion's
/// `ArenaImage` and uniform `TrampolineFn` calls through live `RawFunctionObject`s.
#[allow(clippy::too_many_lines)]
pub fn compile_dynamic_scion(
    plan: &DynamicPackagePlan<'_>,
    surface_bytes: Vec<u8>,
    options: &CompileOptions,
) -> Result<Scion, CompileError> {
    let program = plan.program;
    let root_pkg_idx = plan.root_package();
    let root_pkg = program.package(root_pkg_idx);

    let mut roots = CompileRoots::root_package(program);
    for raw_fid in root_pkg.func_range.clone() {
        let fid = MirFuncId::new(raw_fid);
        let lf = &program.func(fid).1;
        let is_callable = matches!(lf.body.kind, baml_bcu::mir::MirFunctionKind::Bytecode(_));
        if !is_callable {
            continue;
        }
        let expose = match &lf.key {
            FuncKey::Free(_) => lf.body.origin.is_exported(),
            FuncKey::Method { .. }
            | FuncKey::InterfaceDefault { .. }
            | FuncKey::DefaultImplMethod { .. }
            | FuncKey::ImplMethod { .. } => true,
            _ => false,
        };
        if expose && !roots.funcs.contains(&fid) {
            roots.funcs.push(fid);
        }
    }
    for raw_gid in root_pkg.global_range.clone() {
        let gid = GlobalId::new(raw_gid);
        if !roots.globals.contains(&gid) {
            roots.globals.push(gid);
        }
    }

    let reach = baml_native_plan::reach::analyze_with(
        program,
        &roots,
        ReachOptions {
            open_world: true,
            runtime_compile_natives: true,
        },
    );

    let mut config = RuntimeConfig::new(worker_layout());
    config.emit_names = options.emit_names;
    let mut mb = ModuleBuilder::new_scion(config);
    let tramp_ty = mb.func_type(&stubs::TRAMPOLINE_PARAMS, &[]);

    let mut internal = Vec::with_capacity(reach.funcs.len());
    for spec in &reach.funcs {
        let (params, results) = func::internal_signature(spec);
        internal.push(mb.declare_baml_function(&spec.symbol_name, &params, &results));
    }

    let analysis = suspend::analyze_may_suspend(program, &reach, options.preemption_polls);
    let target = Target::Static;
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
        may_recurse: analysis.may_recurse,
        recursive_scc: analysis.recursive_scc,
        tramp_ty,
        reloc: IdRelocation::default(),
        target: &target,
        scion: None,
        debug: baml_native_plan::debug_info::DebugTableBuilder::new(),
    };

    let stubs = stubs::declare_stubs_scion(&mut cx);
    cx.trampolines.clone_from(&stubs.trampolines);

    // Reserve 0-based local table slots for every trampoline, class hook, and `$init`.
    let mut tramp_slots: FxHashMap<CompiledFuncId, u32> = FxHashMap::default();
    for (&cfid, &wasm_fn) in &stubs.trampolines {
        let slot = cx.mb.reserve_table_slot(wasm_fn)?;
        tramp_slots.insert(cfid, slot);
    }
    let mut class_hooks_map: FxHashMap<TypeDefId, Vec<(String, Symbol<HostSymbol>)>> =
        FxHashMap::default();
    for h in &stubs.class_hooks {
        let slot = cx.mb.reserve_table_slot(h.func)?;
        class_hooks_map.entry(h.class).or_default().push((
            h.kind.method().to_owned(),
            Symbol::External(HostSymbol::WasmTableEntry(slot)),
        ));
    }
    let init_slot = match stubs.init_trampoline {
        Some(tf) => Some(cx.mb.reserve_table_slot(tf)?),
        None => None,
    };

    // Bake all own declarations, types, strings, and raw bytes into `ArenaDefinition`.
    let mut arena: ArenaDefinition<Infallible, HostSymbol> = ArenaDefinition::default();
    let baked = bake_dynamic_package_arena(
        plan,
        &reach,
        surface_bytes,
        &mut arena,
        |cfid| {
            tramp_slots
                .get(&cfid)
                .map(|&slot| Symbol::External(HostSymbol::WasmTableEntry(slot)))
        },
        &class_hooks_map,
    );
    cx.scion = Some(RefCell::new(ScionLowerState { plan, arena, baked }));

    // Lower every local BAML function and stub against the baked scion arena.
    for (i, spec) in reach.funcs.iter().enumerate() {
        let f = func::lower_function(&mut cx, spec)?;
        cx.mb.define_function(cx.internal[i], &f)?;
    }
    stubs::define_stubs(&mut cx, &stubs)?;

    let scion_state = cx.scion.take().expect("scion state present").into_inner();
    let own_globals = scion_state.baked.own_globals;
    let (contents, layout) = ImageLayout::lay_out(scion_state.arena).map_err(|e| {
        CompileError::Emit(EmitError::Module(format!("scion layout failed: {e:?}")))
    })?;
    let interface_meta = scion_state
        .baked
        .interface_meta
        .into_iter()
        .map(|(ptr, assoc_names, requires)| {
            let interface = layout.address(ptr.allocation()).map_err(|e| {
                CompileError::Emit(EmitError::Module(format!(
                    "scion interface_meta address lookup failed: {e:?}"
                )))
            })?;
            Ok(bex2_abi::ScionInterfaceMeta {
                interface,
                assoc_names,
                requires,
            })
        })
        .collect::<Result<Vec<_>, CompileError>>()?;
    let out = cx.mb.finish_scion(&layout)?;

    Ok(Scion {
        image: ArenaImage {
            contents,
            dependencies: plan.dependencies.clone(),
        },
        runtime_abi: RuntimeAbi::CURRENT,
        own_globals,
        init_fn: init_slot.map(|slot| ImageAddress {
            section: ImageSection::Text,
            offset: u64::from(slot),
        }),
        interface_meta,
        diagnostics: Vec::new(),
        code: ScionCode::Wasm {
            wasm_bytes: out.wasm_bytes,
            table_len: out.table_len,
            site_table: out.site_table,
        },
    })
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
            open_world: with_image,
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
            open_world: matches!(mode, OutputMode::Dynamic(_))
                || matches!(target, Target::StaticWithImage(_)),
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
        may_recurse: analysis.may_recurse,
        recursive_scc: analysis.recursive_scc,
        tramp_ty,
        reloc: target.reloc().cloned().unwrap_or_default(),
        target,
        scion: None,
        debug: baml_native_plan::debug_info::DebugTableBuilder::new(),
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
    // Generic-class `FromJson` hooks and specialized/conditional `ToJson` /
    // `ToString` hooks are registered only as `InterfaceObject` rules rather
    // than unconditional `ClassObject` `$hook.*` entries, so check retained
    // structural interface rules as well before selecting the lean codec.
    for (&iface_id, rule_indices) in &cx.reach.interface_rules {
        let Some(kind) = baml_native_plan::reach::builtin_hook_interface(cx.program, iface_id)
        else {
            continue;
        };
        for &rule_idx in rule_indices {
            let (_, rule) = &cx.program.impl_rules[rule_idx];
            let has_custom_method = kind.hook_methods().iter().any(|&method_name| {
                rule.methods.iter().any(|(n, fid)| {
                    n.as_str() == method_name
                        && !cx.program.func(*fid).1.body.origin.is_auto_derived()
                })
            });
            if !has_custom_method {
                continue;
            }
            match kind {
                baml_native_plan::reach::BuiltinHookInterface::FromJson
                | baml_native_plan::reach::BuiltinHookInterface::ToJson => return true,
                baml_native_plan::reach::BuiltinHookInterface::ToString => {
                    let is_builtin_error = match &rule.for_ty_pattern {
                        baml_bcu::mir::TyTemplate::Class(tid, _)
                        | baml_bcu::mir::TyTemplate::Enum(tid) => {
                            let (pkg, def) = cx.program.type_def(*tid);
                            matches!(
                                cx.program.packages[pkg.as_usize()].kind,
                                baml_mir_linker::PackageKind::Language(_)
                            ) && def.namespace.first().is_some_and(|n| n == "errors")
                        }
                        _ => false,
                    };
                    if !is_builtin_error {
                        return true;
                    }
                }
                baml_native_plan::reach::BuiltinHookInterface::Equals => {}
            }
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
            && cls.fields.iter().any(|f| {
                baml_type::contains_ty_where(f.ty.as_ty(), &|t| {
                    matches!(t, baml_type::Ty::AssociatedTypeProjection { .. })
                })
            })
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

    let debug_info_hook = if !cx.debug.is_empty() && !cx.mb.site_debug_chains().is_empty() {
        let site_chains = cx.mb.site_debug_chains().to_vec();
        let info = std::mem::take(&mut cx.debug).into_wasm(site_chains);
        let bytes = borsh::to_vec(&info).expect("failed to Borsh-serialize WasmDebugInfo");
        let len = i32_of(bytes.len());
        let seg = cx.mb.add_data_segment(
            ".rodata.__baml_debug_info",
            4,
            bytes,
            Vec::new(),
            Vec::new(),
        );
        let reg_fn = cx.import_named(
            "baml_wasm_register_debug_info",
            &[ValType::I32, ValType::I32, ValType::I32],
            &[],
        );
        Some((reg_fn, seg, len))
    } else {
        None
    };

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
    if let Some((reg_dbg, dbg_seg, dbg_len)) = debug_info_hook {
        f.push(b0, Inst::local_get(desc_param));
        f.push(
            b0,
            Inst::DataAddr {
                segment: dbg_seg,
                offset: 0,
            },
        );
        f.push(b0, Inst::i32_const(dbg_len));
        f.push(b0, Inst::Call(reg_dbg));
    }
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
