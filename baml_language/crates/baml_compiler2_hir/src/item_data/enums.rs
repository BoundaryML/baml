use baml_base::Name;
use baml_compiler2_ast::ast;
use text_size::TextRange;

use crate::loc::EnumLoc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumTags {
    pub enum_tags: Vec<ast::TagAttr>,
    pub variant_tags: Vec<Vec<ast::TagAttr>>,
    pub exprs: ast::TagExprs,
}

#[salsa::tracked(returns(ref))]
pub fn enum_tags<'db>(db: &'db dyn crate::Db, item: EnumLoc<'db>) -> EnumTags {
    let data = item.def(db);
    EnumTags {
        enum_tags: data.attributes.clone(),
        variant_tags: data.variants.iter().map(|v| v.attributes.clone()).collect(),
        exprs: data.tag_exprs.clone(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumData {
    pub name: Name,
    pub variants: Vec<EnumVariantData>,
    pub docstring: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumVariantData {
    pub name: Name,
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
    let data = item.def(db);

    (
        EnumData {
            name: data.name.clone(),
            variants: data
                .variants
                .iter()
                .map(|variant| EnumVariantData {
                    name: variant.name.clone(),
                    docstring: variant.docstring.clone(),
                })
                .collect(),
            docstring: data.docstring.clone(),
        },
        EnumSourceMap {
            span: data.span,
            name_span: data.name_span,
            variant_name_spans: data.variants.iter().map(|v| v.name_span).collect(),
        },
    )
}
