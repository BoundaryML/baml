use baml_base::Name;
use baml_compiler2_ast::ast;
use text_size::TextRange;

use crate::item_tree::{EnumAttrs, EnumVariantAttrs};

/// An enum variant stored in the `ItemTree`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumVariant {
    pub name: Name,
    /// The variant's lowered `@` attributes.
    pub attrs: EnumVariantAttrs,
    /// Raw `@` tags written on this variant (expressions live in [`Enum::tag_exprs`]).
    pub tags: Vec<ast::TagAttr>,
    /// Joined `///` doc-comment lines preceding this declaration.
    pub docstring: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Enum {
    pub name: Name,
    /// Variants of the enum, in declaration order.
    pub variants: Vec<EnumVariant>,
    /// The enum's lowered `@@` attributes.
    pub attrs: EnumAttrs,
    /// Raw `@@` tags written on this enum (expressions live in [`Self::tag_exprs`]).
    pub tags: Vec<ast::TagAttr>,
    /// Lowered argument expressions for all tags on this enum and its variants.
    pub tag_exprs: ast::TagExprs,
    /// Joined `///` doc-comment lines preceding this declaration.
    pub docstring: Option<String>,
    /// Full source span of the enum declaration.
    pub span: TextRange,
}
