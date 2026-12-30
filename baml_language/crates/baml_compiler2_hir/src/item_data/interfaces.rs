use baml_base::Name;
use text_size::TextRange;

use crate::{
    item_data::{
        ScopeOwner,
        common::{
            FunctionParamData, GenericParamData, InterfaceFieldData, lower_generic_params,
            lower_params,
        },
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
    /// targets, field types, associated-type bounds and defaults, and required
    /// method signatures. Scoped to the item.
    pub type_refs: TypeRefStore,
    /// Targets of `requires I1, I2, …`.
    pub requires: Vec<TypeRefId>,
    /// Field signatures. Interface fields cannot have default values.
    pub fields: Vec<InterfaceFieldData>,
    pub associated_types: Vec<AssociatedTypeData>,
    /// Every method as a function item, default and required alike. A
    /// required one has no body, which is the only difference.
    pub methods: Vec<FunctionLoc<'db>>,
    /// The subset of `methods` that has a body.
    pub default_methods: Vec<FunctionLoc<'db>>,
    /// The signatures of the bodyless `methods`, with their types in this
    /// interface's own store.
    pub required_methods: Vec<InterfaceMethodSigData>,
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

/// A required (no-body) method signature on an interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceMethodSigData {
    pub name: Name,
    /// Generic type parameters local to this method, each with its bounds.
    pub generic_params: Vec<GenericParamData>,
    pub params: Vec<FunctionParamData>,
    pub return_type: Option<TypeRefId>,
    pub throws: Option<TypeRefId>,
    pub docstring: Option<String>,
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
    /// Parallel to [`InterfaceData::required_methods`].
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
    /// Span of just the method's name.
    pub name_span: TextRange,
    /// One span per parameter, parallel to `InterfaceMethodSigData::params`.
    pub param_spans: Vec<TextRange>,
}

firewall_queries!("one interface": InterfaceLoc => interface_data -> InterfaceData<'db>, interface_source_map -> InterfaceSourceMap);

/// Type refs are allocated in a fixed order (bounds, requires, fields,
/// associated types, then required methods) so that ids are a pure function of
/// the interface's shape.
fn lower<'db>(
    db: &'db dyn crate::Db,
    interface: InterfaceLoc<'db>,
) -> (InterfaceData<'db>, InterfaceSourceMap) {
    let data = interface.def(db);
    let methods = &ScopeOwner::from(interface).entry(db).methods;
    let (default_methods, required): (Vec<FunctionLoc>, Vec<FunctionLoc>) = methods
        .iter()
        .partition(|method| method.def(db).body.is_some());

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
    let required: Vec<_> = required.iter().map(|method| method.def(db)).collect();
    let required_methods = required
        .iter()
        .map(|method| InterfaceMethodSigData {
            name: method.name.clone(),
            generic_params: lower_generic_params(&method.generic_params, &mut type_refs),
            params: lower_params(&method.params, &mut type_refs),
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
            methods: methods.clone(),
            default_methods,
            required_methods,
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
            required_method_spans: required
                .iter()
                .map(|method| InterfaceMethodSigSourceMap {
                    span: method.span,
                    name_span: method.name_span,
                    param_spans: method.params.iter().map(|param| param.span).collect(),
                })
                .collect(),
        },
    )
}
