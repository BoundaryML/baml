use baml_base::Name;
use text_size::TextRange;

use crate::{
    item_data::common::{GenericParamData, lower_generic_params},
    loc::TypeAliasLoc,
    type_ref::{TypeRefBuilder, TypeRefId, TypeRefSourceMap, TypeRefStore},
};

/// Span-free semantic data for a `type X<...> = ...` declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeAliasData {
    pub name: Name,
    /// Generic type parameters, each with its conjunction of bounds.
    pub generic_params: Vec<GenericParamData>,
    /// The type-reference arena owned by this alias. Scoped to the item, so
    /// edits to sibling items cannot renumber these ids.
    pub type_refs: TypeRefStore,
    /// Root of the aliased type. `None` when the RHS was omitted or unparseable.
    pub value: Option<TypeRefId>,
    pub docstring: Option<String>,
}

/// Spans for a `TypeAlias`, parallel to [`TypeAliasData`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeAliasSourceMap {
    /// Full source span of the declaration.
    pub span: TextRange,
    /// Span of the alias's name token.
    pub name_span: TextRange,
    /// Spans for every node in [`TypeAliasData::type_refs`].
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
