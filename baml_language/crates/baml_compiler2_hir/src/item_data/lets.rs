use baml_base::Name;
use baml_compiler2_ast as ast;
use text_size::TextRange;

use crate::{
    loc::LetLoc,
    type_ref::{TypeRefBuilder, TypeRefId, TypeRefSourceMap, TypeRefStore},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LetData {
    pub name: Name,
    pub origin: ast::LetOrigin,
    pub type_refs: TypeRefStore,
    pub annotation: Option<TypeRefId>,
    pub docstring: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LetSourceMap {
    pub span: TextRange,
    pub name_span: TextRange,
    pub type_refs: TypeRefSourceMap,
}

firewall_queries!("one `let` binding": LetLoc => let_data -> LetData, let_source_map -> LetSourceMap);

fn lower<'db>(db: &'db dyn crate::Db, binding: LetLoc<'db>) -> (LetData, LetSourceMap) {
    let item_tree = crate::file_item_tree(db, binding.file(db));
    let data = &item_tree[binding.id(db)];

    let mut type_refs = TypeRefBuilder::new();
    let annotation = data
        .type_annotation
        .as_ref()
        .map(|annotation| type_refs.lower(annotation));
    let (store, spans) = type_refs.finish();

    (
        LetData {
            name: data.name.clone(),
            origin: data.origin,
            type_refs: store,
            annotation,
            docstring: data.docstring.clone(),
        },
        LetSourceMap {
            span: data.span,
            name_span: data.name_span,
            type_refs: spans,
        },
    )
}
