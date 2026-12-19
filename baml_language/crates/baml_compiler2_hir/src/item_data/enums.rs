use baml_base::Name;
use text_size::TextRange;

use crate::{
    item_tree::{EnumAttrs, EnumVariantAttrs},
    loc::EnumLoc,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumData {
    pub name: Name,
    pub variants: Vec<EnumVariantData>,
    pub attrs: EnumAttrs,
    pub docstring: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumVariantData {
    pub name: Name,
    pub attrs: EnumVariantAttrs,
    pub docstring: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumSourceMap {
    pub span: TextRange,
    pub name_span: TextRange,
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
