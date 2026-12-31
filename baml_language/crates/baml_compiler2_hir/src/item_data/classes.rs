use baml_base::Name;
use baml_compiler2_ast::ast;
use text_size::TextRange;

use crate::{
    item_data::{
        ScopeOwner,
        common::{FieldData, GenericParamData, lower_generic_params},
    },
    loc::{ClassLoc, FunctionLoc},
    type_ref::{TypeRefBuilder, TypeRefSourceMap, TypeRefStore},
};

/// Raw `@` tags written on a class and its fields, plus their lowered
/// argument expressions. Kept separate from [`ClassData`] so tag spans and
/// argument expressions stay out of the span-free class signature firewall.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassTags {
    pub class_tags: Vec<ast::TagAttr>,
    pub field_tags: Vec<Vec<ast::TagAttr>>,
    pub exprs: ast::TagExprs,
}

#[salsa::tracked(returns(ref))]
pub fn class_tags<'db>(db: &'db dyn crate::Db, class: ClassLoc<'db>) -> ClassTags {
    let data = class.def(db);
    ClassTags {
        class_tags: data.attributes.clone(),
        field_tags: data.fields.iter().map(|f| f.attributes.clone()).collect(),
        exprs: data.tag_exprs.clone(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, salsa::SalsaValue)]
pub struct ClassData<'db> {
    pub name: Name,
    pub generic_params: Vec<GenericParamData>,
    pub rust_type: Option<baml_base::RustPayloadKind>,
    pub rust_crate: Option<Name>,
    /// Every type reference in this class's *signature* — bounds and field
    /// types. Scoped to the item, so edits to sibling items cannot renumber
    /// these ids.
    pub type_refs: TypeRefStore,
    pub fields: Vec<FieldData>,
    pub methods: Vec<FunctionLoc<'db>>,
    pub docstring: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassSourceMap {
    pub span: TextRange,
    pub name_span: TextRange,
    pub type_refs: TypeRefSourceMap,
    pub field_name_spans: Vec<TextRange>,
}

firewall_queries!("one class": ClassLoc => class_data -> ClassData<'db>, class_source_map -> ClassSourceMap);

/// Type refs are allocated in a fixed order (bounds, then fields) so that ids
/// are a pure function of the class's shape.
fn lower<'db>(db: &'db dyn crate::Db, class: ClassLoc<'db>) -> (ClassData<'db>, ClassSourceMap) {
    let data = class.def(db);

    let mut type_refs = TypeRefBuilder::new();

    let generic_params = lower_generic_params(&data.generic_params, &mut type_refs);

    let fields = data
        .fields
        .iter()
        .map(|field| FieldData {
            name: field.name.clone(),
            mutable: field.mutable,
            type_ref: type_refs.lower(&field.type_expr),
            docstring: field.docstring.clone(),
        })
        .collect();

    let (store, spans) = type_refs.finish();

    (
        ClassData {
            name: data.name.clone(),
            generic_params,
            rust_type: data
                .is_rust
                .then(|| rust_payload_kind(db, class.file(db), &data.name)),
            rust_crate: data.rust_crate.clone(),
            type_refs: store,
            fields,
            methods: ScopeOwner::from(class).entry(db).methods.clone(),
            docstring: data.docstring.clone(),
        },
        ClassSourceMap {
            span: data.span,
            name_span: data.name_span,
            type_refs: spans,
            field_name_spans: data.fields.iter().map(|field| field.name_span).collect(),
        },
    )
}

fn rust_payload_kind(
    db: &dyn crate::Db,
    file: baml_base::SourceFile,
    name: &Name,
) -> baml_base::RustPayloadKind {
    let package = crate::file_package::file_package(db, file);
    if package.root.kind(db) != baml_base::SourceRootKind::Stdlib {
        return baml_base::RustPayloadKind::Foreign;
    }
    let path = package
        .root
        .self_name(db)
        .into_iter()
        .chain(package.namespace_path)
        .chain(std::iter::once(name.clone()))
        .map(|segment| segment.as_str().to_owned())
        .collect::<Vec<_>>()
        .join(".");
    baml_base::RustPayloadKind::of_class(&path)
}
