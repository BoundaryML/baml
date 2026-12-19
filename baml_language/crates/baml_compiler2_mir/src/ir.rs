use baml_base::Span;
pub use baml_bcu::{
    BcuFileId, BcuModule, BcuSpan, FuncId, FuncKey, GlobalId, GlobalRef as BcuGlobalRef, LocalFunc,
    LocalGlobal, LocalTypeDecl, LocalTypeDef, SymbolTable, TableEntry, TypeDefId, TypeDefRef,
    mir::*,
};
use baml_type::DeclName;

#[derive(Debug, Clone, PartialEq, Eq, salsa::SalsaValue)]
pub struct MirInternalError {
    pub message: String,
    pub span: Option<Span>,
}

impl std::fmt::Display for MirInternalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for MirInternalError {}

pub(crate) type DeclRuntimeTy = baml_type::RuntimeTy<DeclName>;

pub(crate) fn normal_ty(
    facts: &baml_compiler2_hir_ty::facts::Facts<'_>,
    ty: &DeclRuntimeTy,
) -> DeclRuntimeTy {
    use baml_type::normalize::TypeContext;
    DeclRuntimeTy::try_from(facts.normalize(ty.as_ty())).unwrap_or_else(|_| {
        unreachable!("the normal form of a run-time type has no error sentinel")
    })
}

pub(crate) fn union_of(
    facts: &baml_compiler2_hir_ty::facts::Facts<'_>,
    members: impl IntoIterator<Item = DeclRuntimeTy>,
) -> DeclRuntimeTy {
    normal_ty(facts, &DeclRuntimeTy::union(members))
}
