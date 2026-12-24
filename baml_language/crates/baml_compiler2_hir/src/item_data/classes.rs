use baml_base::Name;
use baml_compiler2_ast::ast;
use text_size::TextRange;

use crate::{
    item_data::common::{FieldData, GenericParamData, lower_generic_params},
    item_tree::ClassAttrs,
    loc::{ClassLoc, FunctionLoc},
    type_ref::{TypeRefBuilder, TypeRefSourceMap, TypeRefStore},
};

/// Raw `@` / `@@` tags written on a class and its fields, plus their lowered
/// argument expressions. Kept separate from [`ClassData`] so tag spans and
/// argument expressions stay out of the span-free class signature firewall.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassTags {
    pub class_tags: Vec<ast::TagAttr>,
    /// One tag list per field, parallel to [`ClassData::fields`].
    pub field_tags: Vec<Vec<ast::TagAttr>>,
    pub exprs: ast::TagExprs,
}

/// Raw `@` / `@@` tags and argument expressions for one class.
#[salsa::tracked(returns(ref))]
pub fn class_tags<'db>(db: &'db dyn crate::Db, class: ClassLoc<'db>) -> ClassTags {
    let file = class.file(db);
    let item_tree = crate::file_item_tree(db, file);
    let data = &item_tree[class.id(db)];
    ClassTags {
        class_tags: data.tags.clone(),
        field_tags: data.fields.iter().map(|f| f.tags.clone()).collect(),
        exprs: data.tag_exprs.clone(),
    }
}

/// Span-free semantic data for a `class` declaration.
///
/// `methods` holds `FunctionLoc`s, not `LocalItemId`s: a `Loc` already carries
/// its file, so a consumer can go straight to `function_data` without knowing
/// which file the class came from.
#[derive(Debug, Clone, PartialEq, Eq, salsa::SalsaValue)]
pub struct ClassData<'db> {
    pub name: Name,
    /// Generic type parameters, each with its conjunction of bounds.
    pub generic_params: Vec<GenericParamData>,
    /// `Some` for a `rust class`, with the kind of its Rust state: it
    /// declares no fields, and only its own functions create an instance.
    pub rust_type: Option<baml_base::RustPayloadKind>,
    /// Optional crate name from `rust "<crate>" class ...`. `None` for bare
    /// `rust class` (default crate) and plain classes.
    pub rust_crate: Option<Name>,
    /// Every type reference in this class's *signature* — bounds and field
    /// types. Scoped to the item, so edits to sibling items cannot renumber
    /// these ids.
    pub type_refs: TypeRefStore,
    pub fields: Vec<FieldData>,
    pub methods: Vec<FunctionLoc<'db>>,
    /// The class's lowered `@@` attributes.
    pub attrs: ClassAttrs,
    pub docstring: Option<String>,
}

/// Spans for a `Class`, parallel to [`ClassData`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassSourceMap {
    /// Full source span of the declaration.
    pub span: TextRange,
    /// Span of the class's name token.
    pub name_span: TextRange,
    /// Spans for every node in [`ClassData::type_refs`].
    pub type_refs: TypeRefSourceMap,
    /// Name span per field, parallel to [`ClassData::fields`].
    pub field_name_spans: Vec<TextRange>,
}

firewall_queries!("one class": ClassLoc => class_data -> ClassData<'db>, class_source_map -> ClassSourceMap);

/// Type refs are allocated in a fixed order (bounds, then fields) so that ids
/// are a pure function of the class's shape.
fn lower<'db>(db: &'db dyn crate::Db, class: ClassLoc<'db>) -> (ClassData<'db>, ClassSourceMap) {
    let file = class.file(db);
    let item_tree = crate::file_item_tree(db, file);
    let item_source_map = crate::file_item_tree_source_map(db, file);
    let data = &item_tree[class.id(db)];

    let mut type_refs = TypeRefBuilder::new();

    let generic_params = lower_generic_params(&data.generic_params, &mut type_refs);

    let fields = data
        .fields
        .iter()
        .map(|field| FieldData {
            name: field.name.clone(),
            type_ref: type_refs.lower(&field.type_expr),
            attrs: field.attrs.clone(),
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
                .then(|| rust_payload_kind(db, file, &data.name)),
            rust_crate: data.rust_crate.clone(),
            type_refs: store,
            fields,
            methods: data
                .methods
                .iter()
                .map(|method| FunctionLoc::new(db, file, *method))
                .collect(),
            attrs: data.attrs.clone(),
            docstring: data.docstring.clone(),
        },
        ClassSourceMap {
            span: data.span,
            name_span: item_source_map
                .class_name_spans
                .get(&class.id(db))
                .copied()
                .unwrap_or_else(|| unreachable!("name span recorded at allocation")),
            type_refs: spans,
            field_name_spans: item_source_map
                .class_field_spans
                .get(&class.id(db))
                .cloned()
                .unwrap_or_default(),
        },
    )
}

/// The kind of Rust state of the `rust class` named `name` in `file`, looked
/// up by the class's path (`baml.regex.Regex`). Non-stdlib `rust class`es
/// always use [`baml_base::RustPayloadKind::Foreign`].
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
