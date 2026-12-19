use baml_base::Name;
use baml_compiler2_ast::ast;
use text_size::TextRange;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeAlias {
    pub name: Name,
    pub generic_params: Vec<ast::GenericParam>,
    pub type_expr: Option<ast::TypeExpr>,
    pub span: TextRange,
    pub docstring: Option<String>,
}
