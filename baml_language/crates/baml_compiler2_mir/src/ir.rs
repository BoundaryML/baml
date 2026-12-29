//! MIR data structures (re-exported from `baml_bcu`) and normal-form type helpers.

use baml_base::Span;
pub use baml_bcu::{
    BcuFileId, BcuModule, BcuSpan, FuncId, FuncKey, GlobalId, GlobalRef as BcuGlobalRef, LocalFunc,
    LocalGlobal, LocalTypeDecl, LocalTypeDef, SymbolTable, TableEntry, TypeDefId, TypeDefRef,
    mir::*,
};
use baml_type::DeclName;

/// A point where lowering could not produce code for a CHECKED program: what
/// the checker recorded and what lowering finds disagree, which is a compiler
/// bug and never a user error (lowering runs only on a program with no
/// errors). A function or initializer that hits one has no MIR — lowering
/// answers with this instead, and the compile fails.
#[derive(Debug, Clone, PartialEq, Eq, salsa::SalsaValue)]
pub struct MirInternalError {
    pub message: String,
    /// The source being lowered when the inconsistency was found.
    pub span: Option<Span>,
}

impl std::fmt::Display for MirInternalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for MirInternalError {}

/// Compiler-internal runtime type headed by [`DeclName`] (for `Facts` subtype
/// queries, dispatch resolution, and contract checking).
pub(crate) type DeclRuntimeTy = baml_type::RuntimeTy<DeclName>;

/// `ty` in the checker's normal form: each union flat, without repeats or
/// `never`, a member another one holds absorbed (so a union with `unknown`
/// is `unknown`).
pub(crate) fn normal_ty(
    facts: &baml_compiler2_hir_ty::facts::Facts<'_>,
    ty: &DeclRuntimeTy,
) -> DeclRuntimeTy {
    use baml_type::normalize::TypeContext;
    DeclRuntimeTy::try_from(baml_type::erase_readonly(&facts.normalize(ty.as_ty()))).unwrap_or_else(
        |_| unreachable!("the normal form of a run-time type has no error sentinel"),
    )
}

/// The union of `members` as one type, in its [normal form](normal_ty).
pub(crate) fn union_of(
    facts: &baml_compiler2_hir_ty::facts::Facts<'_>,
    members: impl IntoIterator<Item = DeclRuntimeTy>,
) -> DeclRuntimeTy {
    normal_ty(facts, &DeclRuntimeTy::union(members))
}
