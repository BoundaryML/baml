use baml_base::Name;
use text_size::TextRange;

use crate::{
    item_data::common::{GenericParamData, lower_generic_params},
    loc::TypeAliasLoc,
    type_ref::{TypeRefBuilder, TypeRefId, TypeRefSourceMap, TypeRefStore},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeAliasData {
    pub name: Name,
    pub generic_params: Vec<GenericParamData>,
    pub type_refs: TypeRefStore,
    pub value: Option<TypeRefId>,
    pub docstring: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeAliasSourceMap {
    pub span: TextRange,
    pub name_span: TextRange,
    pub type_refs: TypeRefSourceMap,
}

firewall_queries!("one type alias": TypeAliasLoc => type_alias_data -> TypeAliasData, type_alias_source_map -> TypeAliasSourceMap);

fn lower<'db>(
    db: &'db dyn crate::Db,
    alias: TypeAliasLoc<'db>,
) -> (TypeAliasData, TypeAliasSourceMap) {
    let file = alias.file(db);
    let item_tree = crate::file_item_tree(db, file);
    let item_source_map = crate::file_item_tree_source_map(db, file);
    let data = &item_tree[alias.id(db)];

    let mut type_refs = TypeRefBuilder::new();
    let generic_params = lower_generic_params(&data.generic_params, &mut type_refs);
    let value = data.type_expr.as_ref().map(|te| type_refs.lower(te));
    let (store, spans) = type_refs.finish();

    (
        TypeAliasData {
            name: data.name.clone(),
            generic_params,
            type_refs: store,
            value,
            docstring: data.docstring.clone(),
        },
        TypeAliasSourceMap {
            span: data.span,
            name_span: item_source_map
                .type_alias_name_spans
                .get(&alias.id(db))
                .copied()
                .unwrap_or_else(|| unreachable!("name span recorded at allocation")),
            type_refs: spans,
        },
    )
}
