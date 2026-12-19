use baml_base::Name;
use baml_compiler2_ast::ast;
use text_size::TextRange;

use crate::{
    ids::{ClassMarker, FunctionMarker, LocalItemId},
    item_tree::GenericParam,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceField {
    pub name: Name,
    pub type_expr: ast::TypeExpr,
    pub docstring: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interface {
    pub name: Name,
    pub generic_params: Vec<GenericParam>,
    pub requires: Vec<ast::TypeExpr>,
    pub fields: Vec<InterfaceField>,
    pub associated_types: Vec<ast::AssociatedTypeDef>,
    pub methods: Vec<LocalItemId<FunctionMarker>>,
    pub in_class_only: bool,
    pub docstring: Option<String>,
    pub span: TextRange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImplBlock {
    pub for_target: ast::TypeExpr,
    pub generics: Vec<GenericParam>,
    pub origin: ast::ImplOrigin,
    pub owner: Option<LocalItemId<ClassMarker>>,
    pub interface_target: ast::TypeExpr,
    pub field_links: Vec<InterfaceFieldLink>,
    pub associated_type_bindings: Vec<ast::AssociatedTypeBindingDef>,
    pub methods: Vec<LocalItemId<FunctionMarker>>,
    pub span: TextRange,
    pub docstring: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceFieldLink {
    pub interface_field: Name,
    pub class_field: Name,
    pub span: TextRange,
    pub interface_field_span: TextRange,
    pub class_field_span: TextRange,
}

impl InterfaceFieldLink {
    pub(crate) fn from_ast(link: &ast::InterfaceFieldLinkDef) -> Self {
        Self {
            interface_field: link.interface_field.clone(),
            class_field: link.class_field.clone(),
            span: link.span,
            interface_field_span: link.interface_field_span,
            class_field_span: link.class_field_span,
        }
    }
}
