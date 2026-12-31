use baml_base::Name;
use baml_compiler2_ast as ast;
use text_size::TextRange;

use crate::{
    loc::GlobalLoc,
    type_ref::{TypeRefBuilder, TypeRefId, TypeRefSourceMap, TypeRefStore},
};

/// Span-free semantic data for a top-level `global` binding.
///
/// The initializer is deliberately absent: it has its own query
/// (`body::global_body`), so editing an initializer cannot invalidate anything that
/// only depends on the binding itself — in particular, an annotated global's
/// type, which every reader takes from here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalData {
    pub name: Name,
    pub origin: ast::GlobalOrigin,
    /// The type-reference arena owned by this binding. Scoped to the item, so
    /// edits to sibling items cannot renumber these ids.
    pub type_refs: TypeRefStore,
    pub annotation: Option<TypeRefId>,
    pub docstring: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalSourceMap {
    pub span: TextRange,
    pub name_span: TextRange,
    pub type_refs: TypeRefSourceMap,
}

firewall_queries!("one global variable": GlobalLoc => global_data -> GlobalData, global_source_map -> GlobalSourceMap);

fn lower<'db>(db: &'db dyn crate::Db, binding: GlobalLoc<'db>) -> (GlobalData, GlobalSourceMap) {
    let data = binding.def(db);

    let mut type_refs = TypeRefBuilder::new();
    let annotation = data
        .type_annotation
        .as_ref()
        .map(|annotation| type_refs.lower(annotation));
    let (store, spans) = type_refs.finish();

    (
        GlobalData {
            name: data.name.clone(),
            origin: data.origin,
            type_refs: store,
            annotation,
            docstring: data.docstring.clone(),
        },
        GlobalSourceMap {
            span: data.span,
            name_span: data.name_span,
            type_refs: spans,
        },
    )
}
