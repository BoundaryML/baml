use baml_base::Name;

use crate::Ty;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaDefs {
    pub classes: Vec<ClassDef>,
    pub enums: Vec<EnumDef>,
    pub functions: Vec<FunctionDef>,
    pub type_aliases: Vec<TypeAliasDef>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassDef {
    pub name: Name,
    pub fields: Vec<FieldDef>,
    pub description: Option<String>,
    pub alias: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldDef {
    pub name: Name,
    pub ty: Ty,
    pub description: Option<String>,
    pub alias: Option<String>,
    pub skip: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumDef {
    pub name: Name,
    pub variants: Vec<EnumVariantDef>,
    pub description: Option<String>,
    pub alias: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumVariantDef {
    pub name: Name,
    pub description: Option<String>,
    pub alias: Option<String>,
    pub skip: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionDef {
    pub name: Name,
    pub params: Vec<ParamDef>,
    pub return_type: Ty,
    pub body_kind: FunctionBodyKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamDef {
    pub name: Name,
    pub ty: Ty,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FunctionBodyKind {
    Llm { client: String },
    Expr,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeAliasDef {
    pub name: Name,
    pub resolves_to: Ty,
}
