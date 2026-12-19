use baml_base::Name;
use baml_compiler2_ast::ast;
use text_size::TextRange;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Let {
    pub name: Name,
    pub type_annotation: Option<ast::TypeExpr>,
    pub initializer: Option<(ast::ExprBody, ast::AstSourceMap)>,
    pub origin: ast::LetOrigin,
    pub docstring: Option<String>,
    pub span: TextRange,
    pub name_span: TextRange,
}
