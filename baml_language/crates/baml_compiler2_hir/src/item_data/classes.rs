use baml_base::Name;
use text_size::TextRange;

use crate::{
    item_data::common::{FieldData, GenericParamData, lower_generic_params},
    item_tree::ClassAttrs,
    loc::{ClassLoc, FunctionLoc},
    type_ref::{TypeRefBuilder, TypeRefSourceMap, TypeRefStore},
};

#[derive(Debug, Clone, PartialEq, Eq, salsa::SalsaValue)]
pub struct ClassData<'db> {
    pub name: Name,
    pub generic_params: Vec<GenericParamData>,
    pub rust_type: Option<baml_base::RustPayloadKind>,
    pub rust_crate: Option<Name>,
    pub type_refs: TypeRefStore,
    pub fields: Vec<FieldData>,
    pub methods: Vec<FunctionLoc<'db>>,
    pub attrs: ClassAttrs,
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
