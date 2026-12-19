use baml_base::Name;
use baml_compiler2_ast::ast;
use text_size::TextRange;

use crate::{
    ids::{FunctionMarker, LocalItemId},
    item_tree::{ClassAttrs, ClassFieldAttrs, GenericParam},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassField {
    pub name: Name,
    pub type_expr: ast::TypeExpr,
    pub attrs: ClassFieldAttrs,
    pub docstring: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Class {
    pub name: Name,
    pub generic_params: Vec<GenericParam>,
    pub is_rust: bool,
    pub rust_crate: Option<Name>,
    pub fields: Vec<ClassField>,
    pub methods: Vec<LocalItemId<FunctionMarker>>,
    pub attrs: ClassAttrs,
    pub docstring: Option<String>,
    pub span: TextRange,
}
