use baml_base::Name;
use text_size::TextRange;

use crate::{
    item_tree::{ClassFieldAttrs, GenericParam},
    type_ref::{TypeRefBuilder, TypeRefId},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenericParamData {
    pub name: Name,
    pub bounds: Vec<TypeRefId>,
}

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
    pub has_default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldData {
    pub name: Name,
    pub type_ref: TypeRefId,
    pub attrs: ClassFieldAttrs,
    pub docstring: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceFieldData {
    pub name: Name,
    pub type_ref: TypeRefId,
    pub docstring: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssociatedTypeBindingData {
    pub name: Name,
    pub type_ref: Option<TypeRefId>,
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
