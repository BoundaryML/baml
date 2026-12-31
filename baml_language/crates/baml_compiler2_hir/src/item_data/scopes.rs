//! Item ↔ scope queries. The builder opens an item's scope in the same step
//! that records the item, so the link is stored rather than recovered by
//! comparing spans.

use crate::{
    Db,
    loc::{ClassLoc, EnumLoc, FunctionLoc, GlobalLoc, ImplLoc, InterfaceLoc, TypeAliasLoc},
    scope::ScopeId,
};

/// Whatever a scope can be opened for: an item of any kind, or the arguments of
/// a function's `@` tags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, salsa::SalsaValue)]
pub enum ScopeOwner<'db> {
    Function(FunctionLoc<'db>),
    /// A sibling of the function's own scope, so an argument does not see the
    /// parameters. Not an item: the item tree has no entry for it.
    FunctionTags(FunctionLoc<'db>),
    Class(ClassLoc<'db>),
    Enum(EnumLoc<'db>),
    Interface(InterfaceLoc<'db>),
    TypeAlias(TypeAliasLoc<'db>),
    Global(GlobalLoc<'db>),
    Impl(ImplLoc<'db>),
}

impl<'db> ScopeOwner<'db> {
    pub(crate) fn file(self, db: &'db dyn Db) -> baml_base::SourceFile {
        match self {
            Self::Function(loc) | Self::FunctionTags(loc) => loc.file(db),
            Self::Class(loc) => loc.file(db),
            Self::Enum(loc) => loc.file(db),
            Self::Interface(loc) => loc.file(db),
            Self::TypeAlias(loc) => loc.file(db),
            Self::Global(loc) => loc.file(db),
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
    Global(GlobalLoc),
    Impl(ImplLoc),
}

/// The scope opened for `item`: a function's body, a class's or interface's
/// members, an enum's variants, a `global`'s initializer. `None` for a required
/// interface method, which has no body, and for the tags of an untagged
/// function.
pub fn item_scope<'db>(db: &'db dyn Db, item: ScopeOwner<'db>) -> Option<ScopeId<'db>> {
    interned_item_scope(db, item, ())
}

/// The unit argument makes salsa intern the key: a tracked function of one
/// argument needs a salsa struct, which `ScopeOwner` is not.
#[salsa::tracked(returns(clone))]
fn interned_item_scope<'db>(
    db: &'db dyn Db,
    item: ScopeOwner<'db>,
    _unit: (),
) -> Option<ScopeId<'db>> {
    let index = crate::file_semantic_index(db, item.file(db));
    let scope = match item {
        ScopeOwner::FunctionTags(_) => index
            .scopes
            .iter()
            .position(|scope| scope.owner == Some(item))?,
        _ => item.entry(db).scope?.index() as usize,
    };
    Some(index.scope_ids[scope])
}

pub fn function_scope<'db>(db: &'db dyn Db, function: FunctionLoc<'db>) -> Option<ScopeId<'db>> {
    item_scope(db, function.into())
}

pub fn global_scope<'db>(db: &'db dyn Db, binding: GlobalLoc<'db>) -> Option<ScopeId<'db>> {
    item_scope(db, binding.into())
}
