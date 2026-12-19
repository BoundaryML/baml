use baml_base::Name;
use text_size::TextRange;

use crate::item_tree::{EnumAttrs, EnumVariantAttrs};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumVariant {
    pub name: Name,
    pub attrs: EnumVariantAttrs,
    pub docstring: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Enum {
    pub name: Name,
    pub variants: Vec<EnumVariant>,
    pub attrs: EnumAttrs,
    pub docstring: Option<String>,
    pub span: TextRange,
}
