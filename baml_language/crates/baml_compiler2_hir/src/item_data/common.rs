//! Item-data pieces shared by more than one item kind.

use baml_base::Name;
use baml_compiler2_ast::{AssociatedTypeBindingDef, GenericParam, Param};
use text_size::TextRange;

use crate::type_ref::{TypeRefBuilder, TypeRefId};

/// A generic parameter on a function, class, interface, interface method
/// signature, or out-of-body `implements` block, paired with its set of
/// `&`-separated bounds.
///
/// The bound set is a **conjunction**: an argument for this parameter must
/// satisfy every entry. Pairing the name with its bounds makes a length
/// mismatch between the two unrepresentable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenericParamData {
    pub name: Name,
    pub bounds: Vec<TypeRefId>,
}

/// Lower a declaration's generic parameters into `type_refs`. Bounds are
/// allocated in declaration order, so ids stay a pure function of the item's
/// shape.
pub(crate) fn lower_generic_params(
    params: &[GenericParam],
    type_refs: &mut TypeRefBuilder,
) -> Vec<GenericParamData> {
    params
        .iter()
        .map(|param| GenericParamData {
            name: param.name.clone(),
            bounds: param
                .bounds
                .iter()
                .map(|bound| type_refs.lower(bound))
                .collect(),
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionParamData {
    pub name: Name,
    pub type_ref: Option<TypeRefId>,
    /// Whether a default expression was supplied. The expression itself lives in
    /// `signature::function_parameter_defaults`.
    pub has_default: bool,
}

/// Lower a signature's parameters, in declaration order.
pub(crate) fn lower_params(
    params: &[Param],
    type_refs: &mut TypeRefBuilder,
) -> Vec<FunctionParamData> {
    params
        .iter()
        .map(|param| FunctionParamData {
            name: param.name.clone(),
            type_ref: param.type_expr.as_ref().map(|te| type_refs.lower(te)),
            has_default: param.default.is_some(),
        })
        .collect()
}

/// A class field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldData {
    pub name: Name,
    /// Always present. A field written without a type is reported by the parser and
    /// recovers as [`TypeRefKind::Error`](crate::type_ref::TypeRefKind::Error),
    /// which suppresses follow-on diagnostics while the rest of the declaration still
    /// type-checks. "No type" is not a kind of type, so it is not representable here —
    /// otherwise every consumer has to invent its own stand-in, and they disagree.
    pub type_ref: TypeRefId,
    pub docstring: Option<String>,
}

/// An interface field: a signature only — an interface is a contract, not a
/// data type, so its fields carry no attributes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceFieldData {
    pub name: Name,
    /// Always present, as for [`FieldData::type_ref`].
    pub type_ref: TypeRefId,
    pub docstring: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssociatedTypeBindingData {
    pub name: Name,
    pub type_ref: Option<TypeRefId>,
}

pub(crate) fn lower_type_bindings(
    bindings: &[AssociatedTypeBindingDef],
    type_refs: &mut TypeRefBuilder,
) -> Vec<AssociatedTypeBindingData> {
    bindings
        .iter()
        .map(|binding| AssociatedTypeBindingData {
            name: binding.name.clone(),
            type_ref: binding.type_expr.as_ref().map(|te| type_refs.lower(te)),
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssociatedTypeBindingSourceMap {
    pub span: TextRange,
    pub name_span: TextRange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceFieldLinkData {
    pub interface_field: Name,
    pub class_field: Name,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceFieldLinkSourceMap {
    pub span: TextRange,
    pub interface_field_span: TextRange,
    pub class_field_span: TextRange,
}
