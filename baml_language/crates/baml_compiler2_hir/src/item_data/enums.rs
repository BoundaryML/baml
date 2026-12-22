use baml_base::Name;
use baml_compiler2_ast::ast;
use text_size::TextRange;

use crate::{
    item_tree::{EnumAttrs, EnumVariantAttrs},
    loc::EnumLoc,
};

/// Raw `@` / `@@` tags written on an enum and its variants, plus their lowered
/// argument expressions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumTags {
    pub enum_tags: Vec<ast::TagAttr>,
    /// One tag list per variant, parallel to [`EnumData::variants`].
    pub variant_tags: Vec<Vec<ast::TagAttr>>,
    pub exprs: ast::TagExprs,
}

/// Raw `@` / `@@` tags and argument expressions for one enum.
#[salsa::tracked(returns(ref))]
pub fn enum_tags<'db>(db: &'db dyn crate::Db, item: EnumLoc<'db>) -> EnumTags {
    let file = item.file(db);
    let item_tree = crate::file_item_tree(db, file);
    let data = &item_tree[item.id(db)];
    EnumTags {
        enum_tags: data.tags.clone(),
        variant_tags: data.variants.iter().map(|v| v.tags.clone()).collect(),
        exprs: data.tag_exprs.clone(),
    }
}

/// Span-free semantic data for an `enum` declaration.
///
/// Enums carry no type expressions, so there is no `TypeRefStore` here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumData {
    pub name: Name,
    pub variants: Vec<EnumVariantData>,
    /// The enum's lowered `@@` attributes.
    pub attrs: EnumAttrs,
    pub docstring: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumVariantData {
    pub name: Name,
    /// The variant's lowered `@` attributes.
    pub attrs: EnumVariantAttrs,
    pub docstring: Option<String>,
}

/// Spans for an `Enum`, parallel to [`EnumData`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumSourceMap {
    /// Full source span of the declaration.
    pub span: TextRange,
    /// Span of the enum's name token.
    pub name_span: TextRange,
    /// Name span per variant, parallel to [`EnumData::variants`].
    pub variant_name_spans: Vec<TextRange>,
}

firewall_queries!("one enum": EnumLoc => enum_data -> EnumData, enum_source_map -> EnumSourceMap);

fn lower<'db>(db: &'db dyn crate::Db, item: EnumLoc<'db>) -> (EnumData, EnumSourceMap) {
    let file = item.file(db);
    let item_tree = crate::file_item_tree(db, file);
    let item_source_map = crate::file_item_tree_source_map(db, file);
    let data = &item_tree[item.id(db)];

    (
        EnumData {
            name: data.name.clone(),
            variants: data
                .variants
                .iter()
                .map(|variant| EnumVariantData {
                    name: variant.name.clone(),
                    attrs: variant.attrs.clone(),
                    docstring: variant.docstring.clone(),
                })
                .collect(),
            attrs: data.attrs.clone(),
            docstring: data.docstring.clone(),
        },
        EnumSourceMap {
            span: data.span,
            name_span: item_source_map
                .enum_name_spans
                .get(&item.id(db))
                .copied()
                .unwrap_or_else(|| unreachable!("name span recorded at allocation")),
            variant_name_spans: item_source_map
                .enum_variant_spans
                .get(&item.id(db))
                .cloned()
                .unwrap_or_default(),
        },
    )
}
