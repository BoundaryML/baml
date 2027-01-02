//! MIR to WebAssembly lowering.
//!
//! Emits either:
//! - a **relocatable `.o` object file** ([`compile_object`])
//!   for Option A linking via `baml-lld -flavor wasm --gc-sections`, or
//! - a **position-independent scion `.wasm` module** ([`compile_dynamic_scion`])
//!   for `reflect.Package.compile`.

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
use baml_mir_linker::LinkedMirProgram;
use baml_native_plan::{
    CompileRoots,
    reach::{CompiledFuncId, HookKind, ReachOptions, ReachableSet, analyze_program},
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
    config::{RuntimeConfig, WorkerLayout},
    error::EmitError,
    ir::{FuncId, Function, FunctionAbi, Inst, Operand, ParamKind, Terminator, TypeId},
    module::ModuleBuilder,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RuntimeProfile {
    #[default]
    Release,
    Checked,
}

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackMode {
    Single {
        func_index: u32,
        display_name: String,
    },
    Subcommands(Vec<PackTargetSpec>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackTargetSpec {
    pub func_index: u32,
    pub display_name: String,
    pub subcommand_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unsupported MIR in `{function}`: {construct}: {detail}")]
pub struct UnsupportedMir {
    pub function: String,
    pub construct: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CompileError {
    #[error(transparent)]
    UnsupportedMir(#[from] UnsupportedMir),
    #[error(transparent)]
    Emit(#[from] EmitError),
    #[error("{0}")]
    Module(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedFunction {
    pub name: String,
    pub params: Vec<wasm_encoder::ValType>,
    pub results: Vec<wasm_encoder::ValType>,
}

/// Result of compiling MIR to a relocatable WebAssembly `.o`.
#[derive(Debug, Clone)]
pub struct WasmObject {
    /// Encoded `.o` bytes.
    pub bytes: Vec<u8>,
    pub site_count: u32,
    pub imports: Vec<ImportedFunction>,
    pub needed_rust_crates: BTreeSet<String>,
    pub needed_rust_crate_targets: Vec<baml_native_plan::NeededRustCrate>,
    /// Reachable BEP-092 `rust` native C-ABI symbol names (populated for
    /// compile-enabled hosts so `baml-lld` exports them for dynamic modules).
    pub rust_fn_symbols: Vec<String>,
    /// Whether the program can reach `reflect.Package.compile`, and so needs the
    /// sidecar `compiler.wasm`.
    pub reaches_runtime_compile: bool,
    pub functions: usize,
    pub defined_functions: usize,
    pub static_type_count: u32,
}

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

pub(crate) struct ScionLowerState<'a> {
    pub(crate) plan: &'a DynamicPackagePlan<'a>,
    pub(crate) arena: ArenaDefinition<Infallible, HostSymbol>,
    pub(crate) baked: BakedScionArena,
}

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
    /// Whether this is a program that can compile packages at run time.
    pub(crate) runtime_compile: bool,
    /// `true` iff any reachable function (or dynamically loaded scion) may
    /// allocate a `SlotRef`, so class field reads/writes check `TAG_OBJ_SLOT_REF`.
    pub(crate) has_slot_refs: bool,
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

fn body_uses_slot_refs(body: &baml_bcu::mir::MirFunctionBody) -> bool {
    use baml_bcu::mir::{
        AllocHeapOp, CallHeapOp, FallibleHeapOp, InlineHeapOp, Rvalue, StatementKind,
        Terminator as MirTerminator,
    };
    body.blocks.iter().any(|bb| {
        bb.statements.iter().any(|s| {
            matches!(
                s.kind,
                StatementKind::Assign {
                    value: Rvalue::Heap {
                        op: InlineHeapOp::Alloc(
                            AllocHeapOp::SlotRefNewCell
                                | AllocHeapOp::SlotRefNewField
                                | AllocHeapOp::SlotRefNewMapEntry
                                | AllocHeapOp::SlotRefNewMutex
                        ),
                        ..
                    },
                    ..
                }
            )
        }) || matches!(
            bb.terminator,
            Some(MirTerminator::HeapCall {
                op: CallHeapOp::Fallible(FallibleHeapOp::SlotRefNewArrayElem),
                ..
            })
        )
    })
}

fn func_uses_slot_refs(func: &baml_bcu::mir::MirFunction) -> bool {
    let self_uses = match &func.kind {
        baml_bcu::mir::MirFunctionKind::Bytecode(body) => body_uses_slot_refs(body),
        baml_bcu::mir::MirFunctionKind::Builtin { .. } => false,
    };
    self_uses || func.lambdas.iter().any(func_uses_slot_refs)
}

fn program_uses_slot_refs(program: &LinkedMirProgram, reach: &ReachableSet) -> bool {
    reach.funcs.iter().any(|spec| match spec.key {
        baml_native_plan::reach::CompiledFuncKey::TopLevel(fid) => {
            func_uses_slot_refs(&program.func(fid).1.body)
        }
        _ => false,
    })
}

pub fn compile_object(
    program: &LinkedMirProgram,
    roots: &CompileRoots,
    pack: Option<&PackMode>,
    options: &CompileOptions,
) -> Result<WasmObject, CompileError> {
    let reach = analyze_program(program, roots);
    compile_object_reachable(program, roots, &reach, pack, options)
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
        runtime_compile: false,
        has_slot_refs: true,
        scion: None,
        debug: baml_native_plan::debug_info::DebugTableBuilder::new(),
    };

    let stubs = stubs::declare_stubs_scion(&mut cx);
    cx.trampolines.clone_from(&stubs.trampolines);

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

/// [`compile_object`], when the caller has the [`analyze_program`] of `roots`.
pub fn compile_object_reachable(
    program: &LinkedMirProgram,
    roots: &CompileRoots,
    reach: &ReachableSet,
    pack: Option<&PackMode>,
    options: &CompileOptions,
) -> Result<WasmObject, CompileError> {
    let mut config = RuntimeConfig::for_object(worker_layout());
    config.emit_names = options.emit_names;
    let mut mb = ModuleBuilder::new_object(config);
    let tramp_ty = mb.func_type(&stubs::TRAMPOLINE_PARAMS, &[]);

    let mut internal = Vec::with_capacity(reach.funcs.len());
    for spec in &reach.funcs {
        let (params, results) = func::internal_signature(spec);
        internal.push(mb.declare_baml_function(&spec.symbol_name, &params, &results));
    }

    let analysis = suspend::analyze_may_suspend(program, reach, options.preemption_polls);
    let mut cx = ModCx {
        program,
        reach,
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
        runtime_compile: reach.has_runtime_compile(),
        has_slot_refs: program_uses_slot_refs(program, reach) || reach.has_runtime_compile(),
        scion: None,
        debug: baml_native_plan::debug_info::DebugTableBuilder::new(),
    };

    let stubs = stubs::declare_stubs(&mut cx);
    cx.trampolines.clone_from(&stubs.trampolines);
    let plan = statics::prepare_plan(&mut cx, &stubs);
    statics::emit_statics(&mut cx, roots, pack, &plan, &stubs)?;

    for (i, spec) in reach.funcs.iter().enumerate() {
        let f = func::lower_function(&mut cx, spec)?;
        cx.mb.define_function(cx.internal[i], &f)?;
    }
    stubs::define_stubs(&mut cx, &stubs)?;

    emit_register_hooks(&mut cx, &stubs)?;

    if options.export_functions {
        for (i, spec) in reach.funcs.iter().enumerate() {
            cx.mb.export_function(cx.internal[i], &spec.symbol_name);
        }
    }

    let imports = std::mem::take(&mut cx.imports);
    let static_type_count = u32_of(reach.static_types.len());
    let rust_fn_symbols = if reach.has_runtime_compile() {
        reach.rust_fns().map(|f| f.symbol_name.clone()).collect()
    } else {
        Vec::new()
    };

    let out = cx.mb.finish_object()?;
    Ok(WasmObject {
        bytes: out.bytes,
        site_count: out.site_count,
        imports,
        needed_rust_crates: reach.needed_rust_crates.clone(),
        needed_rust_crate_targets: reach.needed_rust_crate_targets.clone(),
        rust_fn_symbols,
        reaches_runtime_compile: reach.has_runtime_compile(),
        functions: reach.funcs.len(),
        defined_functions: out.defined_functions,
        static_type_count,
    })
}

/// Returns `true` when any reachable function outside `reflect`, `baml._clone_tuple`,
/// and `baml`'s own `Clone`/`ToString` impls on `reflect.*` references a `reflect.*`
/// function or top-level `reflect.*` kind-view class.
///
/// Generic `baml.Clone.clone` calls (e.g. `map.keys()`, `Array.filled()`) enqueue
/// `baml._clone_tuple`, which inspects `reflect.Tuple` strictly internally and never
/// returns or throws a `reflect.*` instance. Without this check, every lean Wasm
/// program calling `map.keys()` or `Array.filled()` would pull in the full codec
/// solely for `reflect.*`'s `ToString` hooks.
fn has_external_reflect_use(cx: &ModCx<'_>) -> bool {
    use std::ops::ControlFlow;

    use baml_bcu::mir::{FuncUse, MirVisitor};

    fn is_lang_pkg(
        program: &LinkedMirProgram,
        pkg: baml_mir_linker::PackageIdx,
        name: &str,
    ) -> bool {
        let p = &program.packages[pkg.as_usize()];
        matches!(p.kind, baml_mir_linker::PackageKind::Language(_))
            && p.display_name.as_str() == name
    }

    struct ReflectUseFinder<'a> {
        program: &'a LinkedMirProgram,
    }

    impl MirVisitor<'_, ()> for ReflectUseFinder<'_> {
        fn visit_func(&mut self, id: &MirFuncId, _use: FuncUse) -> ControlFlow<()> {
            if is_lang_pkg(self.program, self.program.func(*id).0, "reflect") {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        }

        fn visit_type_def(&mut self, id: &TypeDefId) -> ControlFlow<()> {
            let (pkg, def) = self.program.type_def(*id);
            if is_lang_pkg(self.program, *pkg, "reflect") && def.namespace.is_empty() {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        }
    }

    let mut finder = ReflectUseFinder {
        program: cx.program,
    };
    for spec in &cx.reach.funcs {
        let root_fid = match spec.key {
            baml_native_plan::reach::CompiledFuncKey::TopLevel(fid)
            | baml_native_plan::reach::CompiledFuncKey::Lambda { root: fid, .. }
            | baml_native_plan::reach::CompiledFuncKey::RustValue(fid) => fid,
        };
        let (pkg, lf) = cx.program.func(root_fid);
        if is_lang_pkg(cx.program, *pkg, "reflect") {
            continue;
        }
        if is_lang_pkg(cx.program, *pkg, "baml") {
            match &lf.key {
                FuncKey::Free(wn)
                    if wn.namespace().is_empty() && wn.name().as_str() == "_clone_tuple" =>
                {
                    continue;
                }
                FuncKey::ImplMethod { .. } => continue,
                _ => {}
            }
        }
        if finder.visit_body(spec.mir_body(cx.program)).is_break() {
            return true;
        }
    }
    false
}

/// Returns `true` when the program requires the full resumable host-boundary
/// JSON/Display codec (custom `FromJson`/`ToJson` hooks, non-`baml.errors`
/// `ToString` hooks, enums with their own `Equals`, `@json.flatten`/
/// `@json.fallback` fields, or dynamic compilation). Built-in `baml.errors.*` `ToString` hooks (such as
/// `baml.errors.Context`) are invoked directly by the lean error renderer and
/// do not require the full resumable codec.
fn needs_full_embed_codec(cx: &ModCx<'_>, stubs: &stubs::Stubs) -> bool {
    if cx.runtime_compile {
        return true;
    }
    let external_reflect_use = std::cell::OnceCell::new();
    let is_exempt_to_string = |tid: TypeDefId| {
        let (pkg, def) = cx.program.type_def(tid);
        let p = &cx.program.packages[pkg.as_usize()];
        let is_builtin_error = matches!(p.kind, baml_mir_linker::PackageKind::Language(_))
            && def.namespace.first().is_some_and(|n| n == "errors");
        if is_builtin_error {
            return true;
        }
        let is_internal_reflect = matches!(p.kind, baml_mir_linker::PackageKind::Language(_))
            && p.display_name.as_str() == "reflect"
            && def.namespace.is_empty();
        is_internal_reflect && !*external_reflect_use.get_or_init(|| has_external_reflect_use(cx))
    };
    for h in &stubs.class_hooks {
        match h.kind {
            HookKind::FromJson | HookKind::ToJson => return true,
            HookKind::ToString => {
                if !is_exempt_to_string(h.class) {
                    return true;
                }
            }
            HookKind::Eq | HookKind::Hash | HookKind::Drop => {}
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
                    let is_exempt = match &rule.for_ty_pattern {
                        baml_bcu::mir::TyTemplate::Class(tid, _)
                        | baml_bcu::mir::TyTemplate::Enum(tid) => is_exempt_to_string(*tid),
                        _ => false,
                    };
                    if !is_exempt {
                        return true;
                    }
                }
                // Such an enum cannot be a map key in JSON, which the full
                // codec checks.
                baml_native_plan::reach::BuiltinHookInterface::Equals => {
                    if matches!(rule.for_ty_pattern, baml_bcu::mir::TyTemplate::Enum(_)) {
                        return true;
                    }
                }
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

/// Returns `true` when a reachable class has a field whose type names an
/// associated type. The host-boundary decoder needs impl lookup to reduce one,
/// and has no other use for it.
fn needs_field_projections(cx: &ModCx<'_>) -> bool {
    cx.reach.types.iter().any(|&tid| {
        matches!(
            &cx.program.type_def(tid).1.decl,
            LocalTypeDecl::Class(cls) if cls.fields.iter().any(|f| f.template.has_projection())
        )
    })
}

/// Emits the link-time `baml_wasm_register_hooks(descriptor: i32) -> i32`
/// function in `program.o`. Calling `baml_wasm_enable_full_embed_codec`,
/// `baml_wasm_enable_field_projections`, and `baml_wasm_enable_runtime_compile`
/// only when actually needed lets `wasm-ld --gc-sections` dead-strip all three
/// subsystems from ordinary programs.
fn emit_register_hooks(cx: &mut ModCx<'_>, stubs: &stubs::Stubs) -> Result<(), CompileError> {
    let want_full_codec = needs_full_embed_codec(cx, stubs);
    let want_field_projections = !want_full_codec && needs_field_projections(cx);
    let want_rt_compile = cx.runtime_compile;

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
    let field_projections_fn = want_field_projections
        .then(|| cx.import_named("baml_wasm_enable_field_projections", &[], &[]));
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
    if let Some(enable_projections) = field_projections_fn {
        f.push(b0, Inst::Call(enable_projections));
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
