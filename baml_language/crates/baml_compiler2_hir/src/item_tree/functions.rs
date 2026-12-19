use baml_base::Name;
use baml_compiler2_ast::ast;
use text_size::TextRange;

use crate::{
    ids::{FunctionMarker, LocalItemId},
    item_tree::GenericParam,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Function {
    pub name: Name,
    pub generic_params: Vec<GenericParam>,
    pub params: Vec<FunctionParam>,
    pub defaults: ast::FunctionDefaults,
    pub return_type: Option<ast::TypeExpr>,
    pub throws: Option<ast::TypeExpr>,
    pub body: Option<ast::FunctionBodyDef>,
    pub declarative_meta: Option<ast::DeclarativeMeta>,
    pub metadata: ast::FunctionMetadata,
    pub docstring: Option<String>,
    pub header_title: Option<String>,
    pub is_tagged_template_tag: bool,
    pub effects: Option<ast::EffectTags>,
    pub directives: ast::RustDirectives,
    pub dispatches: Option<ast::DispatchMethods>,
    pub trust_me_bro: Option<ast::TrustMeBroKind>,
    pub rust_crate: Option<Name>,
    pub trace_hook: Option<ast::TraceHookDirective>,
    pub span: TextRange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MethodOwner {
    Class(LocalItemId<crate::ids::ClassMarker>),
    Interface(LocalItemId<crate::ids::InterfaceMarker>),
    Impl(LocalItemId<crate::ids::ImplMarker>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionParam {
    pub name: Name,
    pub type_expr: Option<ast::TypeExpr>,
    pub default: Option<DefaultExprRef>,
    pub span: TextRange,
    pub name_span: TextRange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefaultExprRef {
    pub function: LocalItemId<FunctionMarker>,
    pub expr: ast::DefaultExprId,
}
