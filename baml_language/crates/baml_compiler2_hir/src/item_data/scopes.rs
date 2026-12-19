use crate::{
    loc::{ClassLoc, EnumLoc, FunctionLoc, ImplLoc, InterfaceLoc, LetLoc, TypeAliasLoc},
    scope::{ItemScopeOwner, ScopeId},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, salsa::SalsaValue)]
pub enum ScopeOwner<'db> {
    Function(FunctionLoc<'db>),
    Class(ClassLoc<'db>),
    Enum(EnumLoc<'db>),
    Interface(InterfaceLoc<'db>),
    TypeAlias(TypeAliasLoc<'db>),
    Let(LetLoc<'db>),
    Impl(ImplLoc<'db>),
}

#[salsa::tracked(returns(clone))]
pub fn scope_owner<'db>(db: &'db dyn crate::Db, scope: ScopeId<'db>) -> Option<ScopeOwner<'db>> {
    let file = scope.file(db);
    let index = crate::file_semantic_index(db, file);
    let owner = index.scope_owner(scope.file_scope_id(db))?;

    Some(match owner {
        ItemScopeOwner::Function(id) => ScopeOwner::Function(FunctionLoc::new(db, file, id)),
        ItemScopeOwner::Class(id) => ScopeOwner::Class(ClassLoc::new(db, file, id)),
        ItemScopeOwner::Enum(id) => ScopeOwner::Enum(EnumLoc::new(db, file, id)),
        ItemScopeOwner::Interface(id) => ScopeOwner::Interface(InterfaceLoc::new(db, file, id)),
        ItemScopeOwner::TypeAlias(id) => ScopeOwner::TypeAlias(TypeAliasLoc::new(db, file, id)),
        ItemScopeOwner::Let(id) => ScopeOwner::Let(LetLoc::new(db, file, id)),
        ItemScopeOwner::Impl(id) => ScopeOwner::Impl(ImplLoc::new(db, file, id)),
    })
}

macro_rules! item_scope {
    ($(#[$meta:meta])* $name:ident, $loc:ident, $owner:ident) => {
        $(#[$meta])*
        #[salsa::tracked(returns(clone))]
        pub fn $name<'db>(db: &'db dyn crate::Db, item: $loc<'db>) -> Option<ScopeId<'db>> {
            let file = item.file(db);
            let index = crate::file_semantic_index(db, file);
            let scope = index.item_scope(ItemScopeOwner::$owner(item.id(db)))?;
            Some(index.scope_ids[scope.index() as usize])
        }
    };
}

item_scope!(
    function_scope,
    FunctionLoc,
    Function
);
item_scope!(
    class_scope,
    ClassLoc,
    Class
);
item_scope!(
    interface_scope,
    InterfaceLoc,
    Interface
);
item_scope!(
    type_alias_scope,
    TypeAliasLoc,
    TypeAlias
);
item_scope!(
    let_scope,
    LetLoc,
    Let
);
item_scope!(
    impl_scope,
    ImplLoc,
    Impl
);
