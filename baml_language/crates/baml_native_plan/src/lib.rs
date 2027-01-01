//! Backend-independent AOT planning shared by `baml_cranelift` and `baml_wasm`.
//!
//! Contains everything that depends only on MIR and the `bex2` runtime data
//! model—reachability, runtime import signatures & effects, table-driven heap
//! op lowerings, the scan for runtime calls back into BAML, static metadata
//! serialization, safepoint analysis, MIR pattern matchers, link keys, and
//! shared compilation root/pack types.
//! Builds cleanly for `wasm32-unknown-unknown` with zero Cranelift dependency.

pub mod debug_info;
pub mod heap_ops;
pub mod hook_scan;
pub mod link_keys;
pub mod patterns;
pub mod reach;
pub use bex2_abi::{runtime_imports, with_runtime_imports};
pub mod safepoint;
pub mod scion_plan;
pub mod static_meta;
pub mod symbol_names;
pub mod threads;

use baml_bcu::{FuncId, FuncKey, GlobalId, TypeDefId, mir::MirFunctionKind};
use baml_mir_linker::LinkedMirProgram;

#[derive(Debug, Clone, Default)]
pub struct CompileRoots {
    /// Exported BAML functions (order determines `ExportTable::funcs_ptr` indices).
    pub funcs: Vec<FuncId>,
    pub types: Vec<TypeDefId>,
    pub globals: Vec<GlobalId>,
}

impl CompileRoots {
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

#[derive(Debug, Clone)]
pub enum PackMode {
    Single { func: FuncId, display_name: String },
    Subcommands(Vec<PackTargetSpec>),
}

#[derive(Debug, Clone)]
pub struct PackTargetSpec {
    pub func: FuncId,
    pub display_name: String,
    pub subcommand_name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RuntimeProfile {
    #[default]
    Release,
    /// Routes all allocations through runtime slow paths so `BAML_GC_STRESS=1`
    /// triggers collection on every single allocation.
    Checked,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NeededRustCrate {
    pub is_stdlib: bool,
    /// The declaring BAML package. Two packages can have the same name.
    pub package: baml_mir_linker::PackageIdx,
    pub crate_name: String,
}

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
