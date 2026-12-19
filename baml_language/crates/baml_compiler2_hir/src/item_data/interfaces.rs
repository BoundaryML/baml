use baml_base::Name;
use text_size::TextRange;

use crate::{
    item_data::common::{
        FunctionParamData, GenericParamData, InterfaceFieldData, lower_generic_params,
    },
    loc::{FunctionLoc, InterfaceLoc},
    type_ref::{TypeRefBuilder, TypeRefId, TypeRefSourceMap, TypeRefStore},
};

#[derive(Debug, Clone, PartialEq, Eq, salsa::SalsaValue)]
pub struct InterfaceData<'db> {
    pub name: Name,
    pub generic_params: Vec<GenericParamData>,
    pub type_refs: TypeRefStore,
    pub requires: Vec<TypeRefId>,
    pub fields: Vec<InterfaceFieldData>,
    pub associated_types: Vec<AssociatedTypeData>,
    pub methods: Vec<FunctionLoc<'db>>,
    pub default_methods: Vec<FunctionLoc<'db>>,
    pub required_methods: Vec<InterfaceMethodSigData>,
    pub in_class_only: bool,
    pub docstring: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssociatedTypeData {
    pub name: Name,
    pub bound: Option<TypeRefId>,
    pub default: Option<TypeRefId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceMethodSigData {
    pub name: Name,
    pub generic_params: Vec<GenericParamData>,
    pub params: Vec<FunctionParamData>,
    pub return_type: Option<TypeRefId>,
    pub throws: Option<TypeRefId>,
    pub docstring: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceSourceMap {
    pub span: TextRange,
    pub name_span: TextRange,
    pub type_refs: TypeRefSourceMap,
    pub field_name_spans: Vec<TextRange>,
    pub associated_type_spans: Vec<AssociatedTypeSourceMap>,
    pub required_method_spans: Vec<InterfaceMethodSigSourceMap>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssociatedTypeSourceMap {
    pub span: TextRange,
    pub name_span: TextRange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceMethodSigSourceMap {
    pub span: TextRange,
    pub name_span: TextRange,
    pub param_spans: Vec<TextRange>,
}

firewall_queries!("one interface": InterfaceLoc => interface_data -> InterfaceData<'db>, interface_source_map -> InterfaceSourceMap);

fn lower<'db>(
    db: &'db dyn crate::Db,
    interface: InterfaceLoc<'db>,
) -> (InterfaceData<'db>, InterfaceSourceMap) {
    let file = interface.file(db);
    let item_tree = crate::file_item_tree(db, file);
    let item_source_map = crate::file_item_tree_source_map(db, file);
    let data = &item_tree[interface.id(db)];
    let field_name_spans = item_source_map
        .interface_field_spans
        .get(&interface.id(db))
        .cloned()
        .unwrap_or_default();
    let method_name_spans = item_source_map
        .interface_method_spans
        .get(&interface.id(db));

    let mut type_refs = TypeRefBuilder::new();

    let generic_params = lower_generic_params(&data.generic_params, &mut type_refs);

    let requires = data
        .requires
        .iter()
        .map(|target| type_refs.lower(target))
        .collect();

    let fields = data
        .fields
        .iter()
        .map(|field| InterfaceFieldData {
            name: field.name.clone(),
            type_ref: type_refs.lower(&field.type_expr),
            docstring: field.docstring.clone(),
        })
        .collect();

    let associated_types = data
        .associated_types
        .iter()
        .map(|assoc| AssociatedTypeData {
            name: assoc.name.clone(),
            bound: assoc.bound.as_ref().map(|te| type_refs.lower(te)),
            default: assoc.default.as_ref().map(|te| type_refs.lower(te)),
        })
        .collect();

    let required_items: Vec<_> = data
        .methods
        .iter()
        .filter(|&&method| item_tree[method].body.is_none())
        .map(|&method| &item_tree[method])
        .collect();
    let required_methods = required_items
        .iter()
        .map(|method| InterfaceMethodSigData {
            name: method.name.clone(),
            generic_params: lower_generic_params(&method.generic_params, &mut type_refs),
            params: method
                .params
                .iter()
                .map(|param| FunctionParamData {
                    name: param.name.clone(),
                    type_ref: param.type_expr.as_ref().map(|te| type_refs.lower(te)),
                    has_default: param.default.is_some(),
                })
                .collect(),
            return_type: method.return_type.as_ref().map(|te| type_refs.lower(te)),
            throws: method.throws.as_ref().map(|te| type_refs.lower(te)),
            docstring: method.docstring.clone(),
        })
        .collect();

    let (store, spans) = type_refs.finish();

    (
        InterfaceData {
            name: data.name.clone(),
            generic_params,
            type_refs: store,
            requires,
            fields,
            associated_types,
            methods: data
                .methods
                .iter()
                .map(|method| FunctionLoc::new(db, file, *method))
                .collect(),
            default_methods: data
                .methods
                .iter()
                .filter(|&&method| item_tree[method].body.is_some())
                .map(|&method| FunctionLoc::new(db, file, method))
                .collect(),
            required_methods,
            in_class_only: data.in_class_only,
            docstring: data.docstring.clone(),
        },
        InterfaceSourceMap {
            span: data.span,
            name_span: item_source_map
                .interface_name_spans
                .get(&interface.id(db))
                .copied()
                .unwrap_or_else(|| unreachable!("name span recorded at allocation")),
            type_refs: spans,
            field_name_spans,
            associated_type_spans: data
                .associated_types
                .iter()
                .map(|assoc| AssociatedTypeSourceMap {
                    span: assoc.span,
                    name_span: assoc.name_span,
                })
                .collect(),
            required_method_spans: required_items
                .iter()
                .enumerate()
                .map(|(i, method)| InterfaceMethodSigSourceMap {
                    span: method.span,
                    name_span: method_name_spans
                        .and_then(|spans| spans.get(i))
                        .copied()
                        .unwrap_or_default(),
                    param_spans: method.params.iter().map(|param| param.span).collect(),
                })
                .collect(),
        },
    )
}
