//! Item ↔ scope queries. The builder opens an item's scope in the same step
//! that records the item, so the link is stored rather than recovered by
//! comparing spans.

use crate::{
    Db,
    loc::{ClassLoc, EnumLoc, FunctionLoc, ImplLoc, InterfaceLoc, LetLoc, TypeAliasLoc},
    scope::ScopeId,
};

/// An item of any kind: whatever a scope can be opened for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, salsa::Supertype, salsa::SalsaValue)]
pub enum ScopeOwner<'db> {
    Function(FunctionLoc<'db>),
    Class(ClassLoc<'db>),
    Enum(EnumLoc<'db>),
    Interface(InterfaceLoc<'db>),
    TypeAlias(TypeAliasLoc<'db>),
    Let(LetLoc<'db>),
    Impl(ImplLoc<'db>),
}

impl<'db> ScopeOwner<'db> {
    pub(crate) fn file(self, db: &'db dyn Db) -> baml_base::SourceFile {
        match self {
            Self::Function(loc) => loc.file(db),
            Self::Class(loc) => loc.file(db),
            Self::Enum(loc) => loc.file(db),
            Self::Interface(loc) => loc.file(db),
            Self::TypeAlias(loc) => loc.file(db),
            Self::Let(loc) => loc.file(db),
            Self::Impl(loc) => loc.file(db),
        }
    }
}

macro_rules! from_loc {
    ($($kind:ident($loc:ident),)*) => {$(
        impl<'db> From<$loc<'db>> for ScopeOwner<'db> {
            fn from(loc: $loc<'db>) -> Self {
                Self::$kind(loc)
            }
        }
    )*};
}

from_loc! {
    Function(FunctionLoc),
    Class(ClassLoc),
    Enum(EnumLoc),
    Interface(InterfaceLoc),
    TypeAlias(TypeAliasLoc),
    Let(LetLoc),
    Impl(ImplLoc),
}

/// The item `scope` was opened for, or `None` for structural and expression
/// scopes (Project/Package/Namespace/File, Block/Lambda/MatchArm/…).
#[salsa::tracked(returns(clone))]
pub fn scope_owner<'db>(db: &'db dyn Db, scope: ScopeId<'db>) -> Option<ScopeOwner<'db>> {
    let index = crate::file_semantic_index(db, scope.file(db));
    index.scopes[scope.file_scope_id(db).index() as usize].owner
}

/// The scope opened for `item`: a function's body, a class's or interface's
/// members, an enum's variants, a `let`'s initializer. `None` for a required
/// interface method, which has no body.
#[salsa::tracked(returns(clone))]
pub fn item_scope<'db>(db: &'db dyn Db, item: ScopeOwner<'db>) -> Option<ScopeId<'db>> {
    let index = crate::file_semantic_index(db, item.file(db));
    let scope = item.entry(db).scope?;
    Some(index.scope_ids[scope.index() as usize])
}

pub fn function_scope<'db>(db: &'db dyn Db, function: FunctionLoc<'db>) -> Option<ScopeId<'db>> {
    item_scope(db, function.into())
}

pub fn let_scope<'db>(db: &'db dyn Db, binding: LetLoc<'db>) -> Option<ScopeId<'db>> {
    item_scope(db, binding.into())
}
