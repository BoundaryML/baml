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

/// Span-free semantic data for an `interface` declaration.
#[derive(Debug, Clone, PartialEq, Eq, salsa::SalsaValue)]
pub struct InterfaceData<'db> {
    pub name: Name,
    /// Generic type parameters, each with its conjunction of bounds.
    pub generic_params: Vec<GenericParamData>,
    /// Every type reference in this interface's signature — bounds, `requires`
    /// targets, field types, and associated-type bounds and defaults. Scoped to
    /// the item.
    pub type_refs: TypeRefStore,
    /// Targets of `requires I1, I2, …`.
    pub requires: Vec<TypeRefId>,
    /// Field signatures. Interface fields cannot have default values.
    pub fields: Vec<FieldData>,
    pub associated_types: Vec<AssociatedTypeData>,
    /// Every method as a function item, default methods first. A required one
    /// has no body, which is the only difference.
    pub methods: Vec<FunctionLoc<'db>>,
    /// True when this interface carries `//baml:in_class_only`.
    pub in_class_only: bool,
    pub docstring: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssociatedTypeData {
    pub name: Name,
    pub bound: Option<TypeRefId>,
    pub default: Option<TypeRefId>,
}

/// Spans for an `Interface`, parallel to [`InterfaceData`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceSourceMap {
    /// Full source span of the declaration.
    pub span: TextRange,
    /// Span of the interface's name token.
    pub name_span: TextRange,
    /// Spans for every node in [`InterfaceData::type_refs`].
    pub type_refs: TypeRefSourceMap,
    /// Name span per field, parallel to [`InterfaceData::fields`].
    pub field_name_spans: Vec<TextRange>,
    /// Parallel to [`InterfaceData::associated_types`].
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
