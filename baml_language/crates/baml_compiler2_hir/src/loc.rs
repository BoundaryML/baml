use baml_base::SourceFile;

use crate::ids::{
    ClassMarker, EnumMarker, FunctionMarker, ImplMarker, InterfaceMarker, LetMarker, LocalItemId,
    TypeAliasMarker,
};

#[salsa::interned]
pub struct FunctionLoc<'db> {
    #[returns(clone)]
    pub file: SourceFile,
    #[returns(clone)]
    pub id: LocalItemId<FunctionMarker>,
}

#[salsa::interned]
pub struct ClassLoc<'db> {
    #[returns(clone)]
    pub file: SourceFile,
    #[returns(clone)]
    pub id: LocalItemId<ClassMarker>,
}

#[salsa::interned]
pub struct EnumLoc<'db> {
    #[returns(clone)]
    pub file: SourceFile,
    #[returns(clone)]
    pub id: LocalItemId<EnumMarker>,
}

#[salsa::interned]
pub struct InterfaceLoc<'db> {
    #[returns(clone)]
    pub file: SourceFile,
    #[returns(clone)]
    pub id: LocalItemId<InterfaceMarker>,
}

#[salsa::interned]
pub struct TypeAliasLoc<'db> {
    #[returns(clone)]
    pub file: SourceFile,
    #[returns(clone)]
    pub id: LocalItemId<TypeAliasMarker>,
}

#[salsa::interned]
pub struct LetLoc<'db> {
    #[returns(clone)]
    pub file: SourceFile,
    #[returns(clone)]
    pub id: LocalItemId<LetMarker>,
}

#[salsa::interned]
pub struct ImplLoc<'db> {
    #[returns(clone)]
    pub file: SourceFile,
    #[returns(clone)]
    pub id: LocalItemId<ImplMarker>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeclRef<L, E> {
    Source(L),
    External(E),
}

impl std::fmt::Debug for FunctionLoc<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "FunctionLoc(..)")
    }
}

impl std::fmt::Debug for ClassLoc<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ClassLoc(..)")
    }
}

impl std::fmt::Debug for EnumLoc<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "EnumLoc(..)")
    }
}

impl std::fmt::Debug for InterfaceLoc<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "InterfaceLoc(..)")
    }
}

impl std::fmt::Debug for TypeAliasLoc<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "TypeAliasLoc(..)")
    }
}

impl std::fmt::Debug for LetLoc<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "LetLoc(..)")
    }
}

impl std::fmt::Debug for ImplLoc<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ImplLoc(..)")
    }
}
