//! Bridge between Salsa-bound MIR/HIR/TIR queries and Salsa-free [`baml_bcu::BcuModule`].
//!
//! - [`BcuLookup`]: unified read-only lookup trait implemented by both
//!   [`ModuleInterner`] (while lowering/optimizing a package) and
//!   [`BcuResolver`] (for downstream consumers reading a finalized [`baml_bcu::BcuModule`]).
//! - [`ModuleInterner`]: deterministic, local-first symbol interner producing
//!   `TypeDefId`, `GlobalId`, `FuncId`, `BcuFileId`, `BcuSpan`, and `DepSlot`
//!   directly during MIR lowering and optimization.
//! - [`lower_package`] / [`lower_package_local`]: package-level Salsa queries
//!   that lower all types, globals, functions, lambdas, `implements` rules,
//!   global initializers, and `$init` directly into `Arc<BcuModule>`.
//! - `remap_mir_body`: remaps a foreign `BcuModule`'s `MirFunctionBody` into
//!   a caller's [`ModuleInterner`] when committing cross-package O2 inlining.
//! - [`BcuResolver`]: reverse mapping from `(&BcuModule, db, root)` back to
//!   `SourceRoot`, `SourceFile`, `baml_base::Span`, `DeclName`, `ClassRef`,
//!   `EnumRef`, `InterfaceRef`, `AliasRef`, `GlobalRef`, and `FunctionRef`.

mod intern;
mod lookup;
mod lower;
mod remap;
mod resolve;
#[cfg(test)]
pub(crate) mod tests;

use baml_base::{Name, SourceFile, SourceRoot, SourceRootKind};
use baml_bcu::mir as bcu_mir;
use baml_compiler2_hir::{
    file_package::{file_package, root_relative_path},
    item_data::{ClassData, FieldData},
};
use baml_compiler2_hir_ty::{
    extern_loc::ImplIdentity,
    impls::{ResolvedImplFacts, impl_facts},
};
use baml_type::DeclName;
pub use intern::ModuleInterner;
pub use lookup::{BcuLookup, ResolvedFunc};
pub use lower::{
    func_id_for_function, func_id_for_global_init, lower_package, lower_package_local,
};
pub(crate) use remap::remap_mir_body;
pub use resolve::{BcuResolveError, BcuResolver};
use rustc_hash::FxHashSet;

use crate::{RuntimeLowering, bound_sort_key_decl, tir2_to_template};

/// Root-relative display path for `file`, matching `baml_compiler2_emit`'s
/// `relative_source_path` convention.
pub fn relative_source_path(db: &dyn crate::Db, file: SourceFile) -> String {
    let root = file.source_root(db);
    match root.kind(db) {
        SourceRootKind::Workspace | SourceRootKind::Dependency | SourceRootKind::Dynamic => {
            root_relative_path(db, file).display().to_string()
        }
        SourceRootKind::Stdlib => file.path(db).display().to_string(),
    }
}

pub(super) fn is_builtin_file(db: &dyn crate::Db, file: SourceFile) -> bool {
    file.path(db).to_string_lossy().starts_with("<builtin>/")
}

pub(super) fn bcu_function_origin(
    is_builtin: bool,
    origin: baml_compiler2_ast::FunctionOrigin,
) -> bcu_mir::FunctionOrigin {
    if is_builtin {
        bcu_mir::FunctionOrigin::Builtin
    } else {
        match origin {
            baml_compiler2_ast::FunctionOrigin::UserDefined => bcu_mir::FunctionOrigin::UserDefined,
            baml_compiler2_ast::FunctionOrigin::Companion => bcu_mir::FunctionOrigin::Companion,
            baml_compiler2_ast::FunctionOrigin::Internal
            | baml_compiler2_ast::FunctionOrigin::TestInitializer => {
                bcu_mir::FunctionOrigin::Internal
            }
            baml_compiler2_ast::FunctionOrigin::AutoDerive => bcu_mir::FunctionOrigin::AutoDerive,
        }
    }
}

pub(super) fn runtime_fields<'a>(class: &'a ClassData<'_>) -> Vec<(usize, &'a FieldData)> {
    let mut seen = FxHashSet::default();
    class
        .fields
        .iter()
        .enumerate()
        .filter(|(_, field)| seen.insert(field.name.as_str()))
        .collect()
}

/// Coherence identity of an `implements` block in compiler `DeclName` space,
/// used to align `ImplKey` construction and `BcuResolver` matching.
#[derive(Debug, Clone, PartialEq, Eq, Hash, salsa::SalsaValue)]
pub(super) struct DeclBound {
    pub(super) interface: DeclName,
    pub(super) args: Vec<baml_type::TyTemplate<DeclName>>,
    pub(super) assoc: Vec<(Name, baml_type::TyTemplate<DeclName>)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, salsa::SalsaValue)]
pub(super) struct DeclImplKey {
    pub(super) interface: DeclName,
    pub(super) for_ty_pattern: baml_type::TyTemplate<DeclName>,
    pub(super) interface_args: Vec<baml_type::TyTemplate<DeclName>>,
    pub(super) generic_param_bounds: Vec<Vec<DeclBound>>,
}

pub(super) fn decl_impl_key_from_identity(
    db: &dyn crate::Db,
    package: SourceRoot,
    identity: &ImplIdentity,
) -> DeclImplKey {
    let resolved = RuntimeLowering::of(db, package);
    let frame = identity.frame();
    let template = |ty: &baml_type::Ty| tir2_to_template(ty, &resolved, &frame);
    let generic_param_bounds = identity
        .bounds
        .iter()
        .map(|bounds| {
            let mut converted: Vec<DeclBound> = bounds
                .iter()
                .map(|bound| {
                    let bound = bound.to_plain();
                    DeclBound {
                        interface: bound.name.clone(),
                        args: bound.generics.iter().map(template).collect(),
                        assoc: bound
                            .associated_types
                            .iter()
                            .map(|(name, ty)| (name.clone(), template(ty)))
                            .collect(),
                    }
                })
                .collect();
            converted.sort_by_cached_key(|bound| {
                bound_sort_key_decl(db, package, &bound.interface, &bound.args, &bound.assoc)
            });
            converted
        })
        .collect();
    DeclImplKey {
        interface: identity.interface.clone(),
        for_ty_pattern: template(&identity.for_ty_pattern.to_plain()),
        interface_args: identity
            .interface_args
            .iter()
            .map(|arg| template(&arg.to_plain()))
            .collect(),
        generic_param_bounds,
    }
}

pub(super) fn decl_impl_key_for_source_block<'db>(
    db: &'db dyn crate::Db,
    block: baml_compiler2_hir::loc::ImplLoc<'db>,
) -> Option<DeclImplKey> {
    let body_root = file_package(db, block.file(db)).root;
    let facts = impl_facts(db, block).resolved()?;
    let identity = baml_compiler2_hir_ty::extern_loc::impl_identity(&ResolvedImplFacts::Source {
        block,
        facts,
    });
    Some(decl_impl_key_from_identity(db, body_root, &identity))
}
