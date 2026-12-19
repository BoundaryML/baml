use baml_base::SourceFile;

use crate::{
    ids::{ClassMarker, LocalItemId},
    loc::{ClassLoc, EnumLoc, FunctionLoc, ImplLoc, InterfaceLoc, LetLoc, TypeAliasLoc},
};

macro_rules! file_items {
    ($(#[$meta:meta])* $name:ident, $map:ident, $loc:ident) => {
        $(#[$meta])*
        #[salsa::tracked(returns(ref))]
        pub fn $name(db: &dyn crate::Db, file: SourceFile) -> Vec<$loc<'_>> {
            let item_tree = crate::file_item_tree(db, file);
            let mut items: Vec<_> = item_tree.$map.iter().collect();
            items.sort_by(|(left_id, left), (right_id, right)| {
                left.span
                    .start()
                    .cmp(&right.span.start())
                    .then_with(|| left.name.cmp(&right.name))
                    .then_with(|| left_id.as_u32().cmp(&right_id.as_u32()))
            });
            items
                .into_iter()
                .map(|(id, _)| $loc::new(db, file, *id))
                .collect()
        }
    };
}

file_items!(
    file_classes,
    classes,
    ClassLoc
);
file_items!(
    file_functions,
    functions,
    FunctionLoc
);
file_items!(
    file_enums,
    enums,
    EnumLoc
);
file_items!(
    file_interfaces,
    interfaces,
    InterfaceLoc
);
file_items!(
    file_type_aliases,
    type_aliases,
    TypeAliasLoc
);
file_items!(
    file_lets,
    lets,
    LetLoc
);

#[salsa::tracked(returns(ref))]
pub fn file_impls(db: &dyn crate::Db, file: SourceFile) -> Vec<ImplLoc<'_>> {
    let item_tree = crate::file_item_tree(db, file);
    item_tree
        .impl_order
        .iter()
        .map(|id| ImplLoc::new(db, file, *id))
        .collect()
}

fn impl_is_for_class(
    block: &crate::item_tree::ImplBlock,
    class_id: LocalItemId<ClassMarker>,
    class: &crate::item_tree::Class,
) -> bool {
    match block.origin {
        baml_compiler2_ast::ImplOrigin::InBody => block.owner == Some(class_id),
        baml_compiler2_ast::ImplOrigin::OutOfBody => baml_compiler2_ast::ast::impl_is_for_class(
            block.origin,
            block.generics.is_empty(),
            &block.for_target,
            &class.name,
        ),
    }
}

#[salsa::tracked(returns(ref))]
pub fn class_impls<'db>(db: &'db dyn crate::Db, class: ClassLoc<'db>) -> Vec<ImplLoc<'db>> {
    let file = class.file(db);
    let item_tree = crate::file_item_tree(db, file);
    let class_data = &item_tree[class.id(db)];
    item_tree
        .impl_order
        .iter()
        .filter(|id| impl_is_for_class(&item_tree.impls[id], class.id(db), class_data))
        .map(|id| ImplLoc::new(db, file, *id))
        .collect()
}

pub fn impl_class<'db>(db: &'db dyn crate::Db, block: ImplLoc<'db>) -> Option<ClassLoc<'db>> {
    let file = block.file(db);
    let item_tree = crate::file_item_tree(db, file);
    let data = &item_tree.impls[&block.id(db)];
    super::file_classes(db, file)
        .iter()
        .copied()
        .find(|class| impl_is_for_class(data, class.id(db), &item_tree[class.id(db)]))
}
