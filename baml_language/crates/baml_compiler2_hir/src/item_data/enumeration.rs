//! Enumeration queries — "which items does this file declare?"
//!
//! The other half of the firewall. Consumers get a list of `*Loc`s and then look
//! each one up with a `*_data` query; they never touch the `ItemTree`.
//!
//! Each list is sorted by the item's source position, so iteration order is
//! deterministic. Sorting by position is safe *here* — `Loc`s are
//! position-independent, so moving an item around in the file does not change
//! a list unless it actually reorders declarations.

use baml_base::SourceFile;

use crate::{
    item_data::ScopeOwner,
    loc::{ClassLoc, EnumLoc, FunctionLoc, ImplLoc, InterfaceLoc, LetLoc, TypeAliasLoc},
};

/// Declare an enumeration query: `file_<plural>(file) -> Vec<XLoc>`, ordered by
/// source position.
macro_rules! file_items {
    ($(#[$meta:meta])* $name:ident, $kind:ident, $loc:ident) => {
        $(#[$meta])*
        #[salsa::tracked(returns(ref))]
        pub fn $name(db: &dyn crate::Db, file: SourceFile) -> Vec<$loc<'_>> {
            let mut items: Vec<_> = crate::file_semantic_index(db, file)
                .item_tree
                .keys()
                .filter_map(|&item| match item {
                    ScopeOwner::$kind(loc) => Some(loc),
                    _ => None,
                })
                .collect();
            // Synthesized items share the offset 0, so the name and the id
            // break ties: neither depends on position.
            items.sort_by_cached_key(|&loc| {
                let def = loc.def(db);
                (def.span.start(), def.name.clone(), loc.id(db).as_u32())
            });
            items
        }
    };
}

file_items!(
    /// Every class in `file`, in source order.
    file_classes,
    Class,
    ClassLoc
);
file_items!(
    /// Every function in `file`, in source order. Includes methods.
    file_functions,
    Function,
    FunctionLoc
);
file_items!(
    /// Every enum declared in `file`, in source order.
    file_enums,
    Enum,
    EnumLoc
);
file_items!(
    /// Every interface declared in `file`, in source order.
    file_interfaces,
    Interface,
    InterfaceLoc
);
file_items!(
    /// Every type alias in `file`, in source order.
    file_type_aliases,
    TypeAlias,
    TypeAliasLoc
);
file_items!(
    /// Every top-level `let` declared in `file`, in source order.
    file_lets,
    Let,
    LetLoc
);

/// Every `implements` block in `file`, in source order — both in-body and
/// out-of-body.
///
/// Source order is load-bearing here: coherence needs a deterministic order to
/// pick a winner among overlapping impls.
#[salsa::tracked(returns(ref))]
pub fn file_impls(db: &dyn crate::Db, file: SourceFile) -> Vec<ImplLoc<'_>> {
    crate::file_semantic_index(db, file)
        .item_tree
        .keys()
        .filter_map(|&item| match item {
            ScopeOwner::Impl(block) => Some(block),
            _ => None,
        })
        .collect()
}

/// The `implements` blocks that are for `class` itself (see
/// [`impl_enclosing_class`]), in source order.
#[salsa::tracked(returns(ref))]
pub fn class_impls<'db>(db: &'db dyn crate::Db, class: ClassLoc<'db>) -> Vec<ImplLoc<'db>> {
    let blocks = file_impls(db, class.file(db)).iter().copied();
    blocks
        .filter(|&block| is_for_class(db, block, class))
        .collect()
}

/// The class `block` is for, when it is for a class of its own file: the one
/// whose body it is written in, or out-of-body the one it names bare (the
/// AST's rule, `impl_is_for_class`). Its declared fields satisfy the
/// interface's field obligations (E0126 keeps out-of-body impls field-less)
/// and its generics form the block's frame.
///
/// `None` for a free block, which has a for-type of its own and is found
/// through it.
#[salsa::tracked(returns(clone))]
pub fn impl_enclosing_class<'db>(
    db: &'db dyn crate::Db,
    block: ImplLoc<'db>,
) -> Option<ClassLoc<'db>> {
    let mut classes = file_classes(db, block.file(db)).iter().copied();
    classes.find(|&class| is_for_class(db, block, class))
}

fn is_for_class<'db>(db: &'db dyn crate::Db, block: ImplLoc<'db>, class: ClassLoc<'db>) -> bool {
    match ScopeOwner::from(block).entry(db).owner {
        Some(owner) => owner == ScopeOwner::Class(class),
        None => block.def(db).is_for_class(class.def(db)),
    }
}
