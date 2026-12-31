use baml_base::Name;
use text_size::TextRange;

use crate::{
    item_data::{
        ScopeOwner,
        common::{FieldData, GenericParamData, lower_generic_params},
    },
    loc::{FunctionLoc, InterfaceLoc},
    type_ref::{TypeRefBuilder, TypeRefId, TypeRefSourceMap, TypeRefStore},
};

#[derive(Debug, Clone, PartialEq, Eq, salsa::SalsaValue)]
pub struct InterfaceData<'db> {
    pub name: Name,
    pub generic_params: Vec<GenericParamData>,
    /// Every type reference in this interface's signature — bounds, `requires`
    /// targets, field types, and associated-type bounds and defaults. Scoped to
    /// the item.
    pub type_refs: TypeRefStore,
    pub requires: Vec<TypeRefId>,
    pub fields: Vec<FieldData>,
    pub associated_types: Vec<AssociatedTypeData>,
    /// Every method as a function item, default methods first. A required one
    /// has no body, which is the only difference.
    pub methods: Vec<FunctionLoc<'db>>,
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
pub struct InterfaceSourceMap {
    pub span: TextRange,
    pub name_span: TextRange,
    pub type_refs: TypeRefSourceMap,
    pub field_name_spans: Vec<TextRange>,
    pub associated_type_spans: Vec<AssociatedTypeSourceMap>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssociatedTypeSourceMap {
    pub span: TextRange,
    pub name_span: TextRange,
}

firewall_queries!("one interface": InterfaceLoc => interface_data -> InterfaceData<'db>, interface_source_map -> InterfaceSourceMap);

/// Type refs are allocated in a fixed order (bounds, requires, fields, then
/// associated types) so that ids are a pure function of the interface's shape.
fn lower<'db>(
    db: &'db dyn crate::Db,
    interface: InterfaceLoc<'db>,
) -> (InterfaceData<'db>, InterfaceSourceMap) {
    let data = interface.def(db);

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
        .map(|field| FieldData {
            name: field.name.clone(),
            mutable: field.mutable,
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
    let (store, spans) = type_refs.finish();

    (
        InterfaceData {
            name: data.name.clone(),
            generic_params,
            type_refs: store,
            requires,
            fields,
            associated_types,
            methods: ScopeOwner::from(interface).entry(db).methods.clone(),
            in_class_only: data.in_class_only,
            docstring: data.docstring.clone(),
        },
        InterfaceSourceMap {
            span: data.span,
            name_span: data.name_span,
            type_refs: spans,
            field_name_spans: data.fields.iter().map(|field| field.name_span).collect(),
            associated_type_spans: data
                .associated_types
                .iter()
                .map(|assoc| AssociatedTypeSourceMap {
                    span: assoc.span,
                    name_span: assoc.name_span,
                })
                .collect(),
        },
    )
}
