//! Backend-independent AOT planning shared by `baml_cranelift` and `baml_wasm`.
//!
//! Contains everything that depends only on MIR and the `bex2` runtime data
//! model—reachability, runtime import signatures & effects, table-driven heap
//! op lowerings, static metadata serialization, safepoint analysis, MIR
//! pattern matchers, ID relocation, and shared compilation root/pack types.
//! Builds cleanly for `wasm32-unknown-unknown` with zero Cranelift dependency.

pub mod debug_info;
pub mod heap_ops;
pub mod patterns;
pub mod reach;
pub mod reloc;
pub use bex2_abi::{runtime_imports, with_runtime_imports};
pub mod safepoint;
pub mod scion_plan;
pub mod static_meta;
pub mod symbol_names;
pub mod threads;

use baml_bcu::{FuncId, FuncKey, GlobalId, TypeDefId, mir::MirFunctionKind};
use baml_mir_linker::LinkedMirProgram;

/// Explicit compilation roots exported from the compiled program.
#[derive(Debug, Clone, Default)]
pub struct CompileRoots {
    /// Exported BAML functions (order determines `ExportTable::funcs_ptr` indices).
    pub funcs: Vec<FuncId>,
    /// Exported nominal type definitions (`Class`, `Enum`, `Interface`).
    pub types: Vec<TypeDefId>,
    /// Exported top-level program globals.
    pub globals: Vec<GlobalId>,
}

impl CompileRoots {
    /// Collects every user-callable free function, nominal type, and global
    /// declared in `program.root_package`, in deterministic table order.
    pub fn root_package(program: &LinkedMirProgram) -> Self {
        let pkg = program.package(program.root_package);

        let funcs = pkg
            .func_range
            .clone()
            .map(FuncId::new)
            .filter(|&fid| {
                let (_, lf) = program.func(fid);
                matches!(lf.key, FuncKey::Free(_))
                    && lf.body.origin.is_user_callable()
                    && matches!(lf.body.kind, MirFunctionKind::Bytecode(_))
            })
            .collect();

        let types = pkg.type_def_range.clone().map(TypeDefId::new).collect();
        let globals = pkg.global_range.clone().map(GlobalId::new).collect();

        Self {
            funcs,
            types,
            globals,
        }
    }
}

/// CLI entrypoint dispatch configuration embedded into `baml_pack_dispatch`.
#[derive(Debug, Clone)]
pub enum PackMode {
    /// Single-entrypoint packed executable running root `func`.
    Single { func: FuncId, display_name: String },
    /// Multi-subcommand packed executable dispatching on `argv[1]`.
    Subcommands(Vec<PackTargetSpec>),
}

/// One subcommand target in [`PackMode::Subcommands`].
#[derive(Debug, Clone)]
pub struct PackTargetSpec {
    /// The root function the subcommand runs.
    pub func: FuncId,
    pub display_name: String,
    pub subcommand_name: String,
}

/// Controls inline allocation fast paths vs checked slow-path allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RuntimeProfile {
    /// Inline bump allocation fast path for non-finalizable class instances.
    #[default]
    Release,
    /// Routes all allocations through runtime slow paths so `BAML_GC_STRESS=1`
    /// triggers collection on every single allocation.
    Checked,
}

/// A reachable BEP-092 `rust "<crate>"` target required to link a compiled object.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NeededRustCrate {
    /// `true` when declared in a language/stdlib package (`PackageKind::Language(_)`).
    pub is_stdlib: bool,
    /// The declaring BAML package. Two packages can have the same name.
    pub package: baml_mir_linker::PackageIdx,
    /// Effective Rust crate name (`"default"` when omitted on the declaration).
    pub crate_name: String,
}

/// Diagnostic payload for an unsupported MIR construct encountered during lowering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsupportedMir {
    pub function: String,
    pub construct: String,
    pub detail: String,
}

impl std::fmt::Display for UnsupportedMir {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "unsupported MIR in `{}` ({}): {}",
            self.function, self.construct, self.detail
        )
    }
}
