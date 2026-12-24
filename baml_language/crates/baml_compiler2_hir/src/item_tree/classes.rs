use baml_base::Name;
use baml_compiler2_ast::ast;
use text_size::TextRange;

use crate::{
    ids::{FunctionMarker, LocalItemId},
    item_tree::{ClassAttrs, ClassFieldAttrs, GenericParam},
};

/// A class field stored in the `ItemTree`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassField {
    pub name: Name,
    /// Always present — see [`ast::FieldDef::type_expr`]. A field written without a
    /// type recovers as `TypeExprKind::Error`, not as an absent type.
    pub type_expr: ast::TypeExpr,
    /// The field's lowered `@` attributes.
    pub attrs: ClassFieldAttrs,
    /// Raw `@` tags written on this field (expressions live in [`Class::tag_exprs`]).
    pub tags: Vec<ast::TagAttr>,
    /// Joined `///` doc-comment lines preceding this declaration.
    pub docstring: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Class {
    pub name: Name,
    /// Generic type parameters (e.g., `["T"]` for `Array<T>`), each with its
    /// bounds. Empty for non-generic classes.
    pub generic_params: Vec<GenericParam>,
    /// Declared `rust class`: its state is a Rust value, it declares no
    /// fields, and only its own functions create an instance.
    pub is_rust: bool,
    /// Optional crate name from `rust "<crate>" class ...`. `None` for bare
    /// `rust class` (default crate) and plain classes.
    pub rust_crate: Option<Name>,
    /// Fields of the class, in declaration order.
    pub fields: Vec<ClassField>,
    /// Methods defined at the class level, referencing their `Function`
    /// entries in the same `ItemTree`. A method inside an `implements I { … }`
    /// block is the impl's (`ImplBlock::methods`), not the class's.
    pub methods: Vec<LocalItemId<FunctionMarker>>,
    /// The class's lowered `@@` attributes.
    pub attrs: ClassAttrs,
    /// Raw `@@` tags written on this class (expressions live in [`Self::tag_exprs`]).
    pub tags: Vec<ast::TagAttr>,
    /// Lowered argument expressions for all tags on this class and its fields.
    pub tag_exprs: ast::TagExprs,
    /// Joined `///` doc-comment lines preceding this declaration.
    pub docstring: Option<String>,
    /// Full source span of the class declaration.
    pub span: TextRange,
}
