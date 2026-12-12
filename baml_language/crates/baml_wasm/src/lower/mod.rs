//! MIR to WebAssembly lowering.
//!
//! [`compile`] turns a [`LinkedMirProgram`] into one program module (see
//! `WASM_BACKEND.md`, "Module model"). The lowering follows the native
//! Cranelift backend construct by construct; it differs where wasm needs it:
//! frames live in linear memory and every safepoint is an explicit
//! [`crate::ir::Terminator::Safepoint`] that the planner expands.
//!
//! The code is split by area:
//!
//! | Module | Contents |
//! |---|---|
//! | `statics` | static data, the function-pointer array, tables, descriptor |
//! | `rt` | runtime import signatures and the call helpers |
//! | `func` | per-function state, locals, prologue, statements, exceptions |
//! | `values` | constants, operators, type tests |
//! | `places` | places, aggregates, cells, globals |
//! | `calls` | direct, tail, indirect, and virtual calls |
//! | `suspend` | await, spawn, resumable runtime operations, may-suspend analysis |
//! | `heap_ops` | `Rvalue::Heap` and `Terminator::HeapCall` |
//! | `stubs` | trampolines, class hook adapters, cleanup adapters, program init |

mod calls;
mod func;
mod heap_ops;
mod places;
mod rt;
mod statics;
mod stubs;
mod suspend;
mod values;

pub use rt::import_signature as runtime_import_signature;

use std::collections::BTreeSet;

use baml_bcu::mir::OptLevel;
use baml_mir_linker::LinkedMirProgram;
use baml_mir_linker::PackageIdx;
use baml_native_plan::{
    CompileRoots,
    reach::{CompiledFuncId, ReachOptions, ReachableSet},
    reloc::IdRelocation,
    runtime_imports::RtImport,
};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    config::{ModuleBases, RuntimeConfig, WorkerLayout},
    error::EmitError,
    ir::{FuncId, TypeId},
    module::{ModuleBuilder, validate_module},
};

/// Whether compiled code includes the runtime's extra checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RuntimeProfile {
    /// Inline fast paths.
    #[default]
    Release,
    /// Allocate every instance through the runtime (no inline bump
    /// allocation), as the native `Checked` profile does.
    Checked,
}

/// Options for [`compile`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools, reason = "independent on/off options")]
pub struct CompileOptions {
    /// Optimization level. The lowering does not optimize yet; the value is
    /// recorded for parity with the native backend.
    pub opt_level: OptLevel,
    /// Runtime profile.
    pub profile: RuntimeProfile,
    /// Emit a `name` section.
    pub emit_names: bool,
    /// Emit a fuel poll on every loop back edge (see `WASM_BACKEND.md`,
    /// "Preemption").
    pub preemption_polls: bool,
    /// Return a text dump of the module in [`WasmObject::text`].
    pub emit_text: bool,
    /// Export every compiled BAML function under its symbol name (for
    /// tests that call functions directly).
    pub export_functions: bool,
}

impl Default for CompileOptions {
    fn default() -> Self {
        CompileOptions {
            opt_level: OptLevel::Two,
            profile: RuntimeProfile::Release,
            emit_names: true,
            preemption_polls: true,
            emit_text: false,
            export_functions: false,
        }
    }
}

/// How a packed executable dispatches to the program's exported functions.
/// Mirrors the native backend's `PackMode`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackMode {
    /// One entry point.
    Single {
        /// Index into the exported functions.
        func_index: u32,
        /// Name shown in help output.
        display_name: String,
    },
    /// One subcommand per entry point.
    Subcommands(Vec<PackTargetSpec>),
}

/// One subcommand of [`PackMode::Subcommands`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackTargetSpec {
    /// Index into the exported functions.
    pub func_index: u32,
    /// Name shown in help output.
    pub display_name: String,
    /// The subcommand.
    pub subcommand_name: String,
}

/// A MIR construct the lowering does not support.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unsupported MIR in `{function}`: {construct}: {detail}")]
pub struct UnsupportedMir {
    /// The function's display name.
    pub function: String,
    /// The construct.
    pub construct: String,
    /// Details.
    pub detail: String,
}

/// An error from [`compile`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CompileError {
    /// A construct is not supported.
    #[error(transparent)]
    UnsupportedMir(#[from] UnsupportedMir),
    /// The emitter rejected the lowered IR.
    #[error(transparent)]
    Emit(#[from] EmitError),
    /// The inputs are inconsistent.
    #[error("{0}")]
    Module(String),
}

/// One imported runtime function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedFunction {
    /// The import's field name (module `env`).
    pub name: String,
    /// Wasm parameter types.
    pub params: Vec<wasm_encoder::ValType>,
    /// Wasm result types.
    pub results: Vec<wasm_encoder::ValType>,
}

/// The result of [`compile`].
#[derive(Debug, Clone)]
pub struct WasmObject {
    /// The encoded program module.
    pub bytes: Vec<u8>,
    /// Bytes of linear memory used from `data_base`.
    pub data_len: u32,
    /// Table slots used from `table_base`.
    pub table_len: u32,
    /// Site ids used from `site_base`.
    pub site_count: u32,
    /// Absolute address of the program descriptor.
    pub descriptor_addr: u32,
    /// Imported functions, in import order.
    pub imports: Vec<ImportedFunction>,
    /// Rust crates whose `rust` functions the program calls.
    pub needed_rust_crates: BTreeSet<String>,
    /// Number of compiled BAML functions.
    pub functions: usize,
    /// Number of defined wasm functions (BAML functions, stubs, thunks).
    pub defined_functions: usize,
    /// A text dump, when [`CompileOptions::emit_text`] is set.
    pub text: Option<String>,
    /// Number of static type objects; a dynamic module reserves this many
    /// indices of the runtime's type index space.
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
    /// The wasm function of each compiled BAML function.
    pub(crate) internal: Vec<FuncId>,
    /// Trampolines by compiled function.
    pub(crate) trampolines: FxHashMap<CompiledFuncId, FuncId>,
    /// Imported runtime functions, declared on first use.
    pub(crate) rt_imports: FxHashMap<RtImport, FuncId>,
    /// Other imports (BEP-092 functions, unimplemented-builtin stubs) by name.
    pub(crate) named_imports: FxHashMap<String, FuncId>,
    pub(crate) imports: Vec<ImportedFunction>,
    /// Static data addresses.
    pub(crate) statics: statics::StaticLayout,
    /// Whether each compiled function may suspend.
    pub(crate) may_suspend: Vec<bool>,
    /// Recursive direct-call component of each compiled function
    /// (`u32::MAX` if none); see `suspend::analyze_may_suspend`.
    pub(crate) recursive_scc: Vec<u32>,
    /// The `TrampolineFn` type.
    pub(crate) tramp_ty: TypeId,
    /// Set when a function marked non-suspending emitted a suspending call.
    pub(crate) suspend_miss: Option<usize>,
    /// Maps linker ids to runtime ids (identity for a static program).
    pub(crate) reloc: IdRelocation,
    /// What makes this module different from a plain static program.
    pub(crate) target: &'a Target,
}

/// A package compiled at run time, to load into a running program (see
/// `WASM_BACKEND.md`, "Runtime compilation").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DynamicSpec {
    /// Linker ids to the runtime's ids; `reloc.type_index_base` is the start
    /// of the type index range the runtime reserved.
    pub reloc: IdRelocation,
    /// Linker index of the new package.
    pub package: PackageIdx,
    /// Runtime ids of the type definitions the new package defines:
    /// `type_def_base..type_def_base + type_def_count`.
    pub type_def_base: u32,
    pub type_def_count: u32,
    /// Runtime global slots the new package defines.
    pub global_base: u32,
    pub global_count: u32,
}

/// The module kind [`compile_reachable`] emits.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum Target {
    /// A static program with a version 1 descriptor.
    #[default]
    Static,
    /// A static program that can compile packages at run time: version 2
    /// descriptor with link keys and the LZ4-compressed host image.
    StaticWithImage(Vec<u8>),
    /// A dynamically loaded package.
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

/// Compiles a linked program to a wasm program module.
///
/// # Errors
/// [`CompileError::UnsupportedMir`] for a construct the lowering does not
/// handle, [`CompileError::Emit`] if the emitter rejects the lowered code.
pub fn compile(
    program: &LinkedMirProgram,
    roots: &CompileRoots,
    pack: Option<&PackMode>,
    bases: ModuleBases,
    options: &CompileOptions,
) -> Result<WasmObject, CompileError> {
    compile_target(program, roots, pack, bases, options, &Target::Static)
}

/// [`compile`] for a program that can compile packages at run time: the
/// module carries `host_image` (the LZ4-compressed `HostImage` bytes) and a
/// version 2 descriptor with the link keys dynamic modules bind against.
///
/// # Errors
/// As for [`compile`].
pub fn compile_with_image(
    program: &LinkedMirProgram,
    roots: &CompileRoots,
    pack: Option<&PackMode>,
    bases: ModuleBases,
    options: &CompileOptions,
    host_image: Vec<u8>,
) -> Result<WasmObject, CompileError> {
    compile_target(
        program,
        roots,
        pack,
        bases,
        options,
        &Target::StaticWithImage(host_image),
    )
}

/// The symbol of the `reflect.Package._compile` native.
const COMPILE_NATIVE_SYMBOL: &str = "__baml_rust_M_7_reflect_0_7_Package_9__ucompile";

/// Whether the code reachable from `roots` can call
/// `reflect.Package.compile`. A static build of such a program needs
/// [`compile_with_image`] and a runtime module that contains the compiler.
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
        .bep092_rust_fns
        .iter()
        .any(|f| f.symbol_name == COMPILE_NATIVE_SYMBOL)
}

/// Compiles a package for loading into a running program.
///
/// `program` is the package linked against the packages it uses, with its
/// `init_order` holding only the new package; `roots` are the declarations
/// to compile (usually every free function, type, and global of the new
/// package). The module defines everything reachable from them, including
/// copies of functions of other packages, and describes every declaration it
/// refers to, so that registration binds to the existing objects. Its
/// descriptor is version 2 with the dynamic flag.
///
/// # Errors
/// As for [`compile`].
pub fn compile_dynamic(
    program: &LinkedMirProgram,
    roots: &CompileRoots,
    bases: ModuleBases,
    options: &CompileOptions,
    spec: DynamicSpec,
) -> Result<WasmObject, CompileError> {
    compile_target(program, roots, None, bases, options, &Target::Dynamic(spec))
}

fn compile_target(
    program: &LinkedMirProgram,
    roots: &CompileRoots,
    pack: Option<&PackMode>,
    bases: ModuleBases,
    options: &CompileOptions,
    target: &Target,
) -> Result<WasmObject, CompileError> {
    let reach = baml_native_plan::reach::analyze_with(
        program,
        roots,
        ReachOptions {
            runtime_compile_natives: true,
            open_world: matches!(target, Target::Dynamic(_)),
        },
    );
    // The may-suspend analysis is conservative except for suspending runtime
    // operations it does not see (map indexing in places). When the lowering
    // finds one in a function marked non-suspending, mark it and start over.
    let mut forced = FxHashSet::default();
    loop {
        match compile_reachable(program, roots, &reach, pack, bases, options, &forced, target) {
            Err(Attempt::Retry(f)) => {
                forced.insert(f);
            }
            Err(Attempt::Failed(e)) => return Err(e),
            Ok(o) => return Ok(o),
        }
    }
}

/// The outcome of one compile attempt that did not produce a module.
pub(crate) enum Attempt {
    /// Compiled function `.0` suspends; retry with it marked.
    Retry(usize),
    Failed(CompileError),
}

impl From<CompileError> for Attempt {
    fn from(e: CompileError) -> Self {
        Attempt::Failed(e)
    }
}

impl From<UnsupportedMir> for Attempt {
    fn from(e: UnsupportedMir) -> Self {
        Attempt::Failed(e.into())
    }
}

impl From<EmitError> for Attempt {
    fn from(e: EmitError) -> Self {
        Attempt::Failed(e.into())
    }
}

#[expect(clippy::too_many_arguments)]
fn compile_reachable(
    program: &LinkedMirProgram,
    roots: &CompileRoots,
    reach: &ReachableSet,
    pack: Option<&PackMode>,
    bases: ModuleBases,
    options: &CompileOptions,
    forced: &FxHashSet<usize>,
    target: &Target,
) -> Result<WasmObject, Attempt> {
    let mut config = RuntimeConfig::new(worker_layout());
    config.emit_names = options.emit_names;
    let mut mb = ModuleBuilder::new(config, bases);
    let tramp_ty = mb.func_type(&stubs::TRAMPOLINE_PARAMS, &[]);

    // Declare every compiled function first so calls can refer to them.
    let mut internal = Vec::with_capacity(reach.funcs.len());
    for spec in &reach.funcs {
        let (params, results) = func::internal_signature(spec);
        internal.push(mb.declare_function(&spec.symbol_name, &params, &results));
    }
    let analysis = suspend::analyze_may_suspend(program, reach, options.preemption_polls, forced);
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
        recursive_scc: analysis.recursive_scc,
        suspend_miss: None,
        tramp_ty,
        reloc: target.reloc().cloned().unwrap_or_default(),
        target,
    };
    let stubs = stubs::declare_stubs(&mut cx);
    cx.trampolines.clone_from(&stubs.trampolines);
    let plan = statics::prepare_plan(&mut cx, &stubs);
    let descriptor_addr = statics::emit_statics(&mut cx, roots, pack, &plan, &stubs)?;

    for (i, spec) in reach.funcs.iter().enumerate() {
        let f = match func::lower_function(&mut cx, spec) {
            Ok(f) => f,
            Err(e) => {
                if let Some(miss) = cx.suspend_miss {
                    return Err(Attempt::Retry(miss));
                }
                return Err(e.into());
            }
        };
        cx.mb.define_function(cx.internal[i], f)?;
    }
    stubs::define_stubs(&mut cx, &stubs)?;
    if options.export_functions {
        for (i, spec) in reach.funcs.iter().enumerate() {
            cx.mb.export_function(cx.internal[i], &spec.symbol_name);
        }
    }
    cx.mb.export_global_i32(
        bex2_abi::PROGRAM_DESCRIPTOR_EXPORT,
        descriptor_addr,
    );

    let defined_functions = cx.internal.len() + stubs.count();
    let imports = std::mem::take(&mut cx.imports);
    let enc = cx.mb.finish()?;
    // An emitter that itself runs in a wasm engine (runtime compilation)
    // hands the module straight to that engine, which validates it. Leaving
    // validation and the text dump out there keeps `wasmparser` and the
    // instruction formatters out of the runtime module.
    let in_engine = cfg!(target_family = "wasm");
    if !in_engine {
        validate_module(&enc.bytes)?;
    }
    let text = if options.emit_text && !in_engine {
        Some(format!("{:#?}", enc.functions))
    } else {
        None
    };
    Ok(WasmObject {
        bytes: enc.bytes,
        data_len: enc.data_len,
        table_len: enc.table_len,
        site_count: enc.site_count,
        descriptor_addr,
        imports,
        needed_rust_crates: reach.needed_rust_crates.clone(),
        functions: reach.funcs.len(),
        defined_functions,
        text,
        static_type_count: u32_of(reach.static_types.len()),
    })
}
