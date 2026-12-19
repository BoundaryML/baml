pub use ast::GenericParam;
use baml_compiler2_ast::ast;

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct SchemaAttrs {
    pub description: Option<String>,
    pub alias: Option<String>,
}

#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one independent flag per attribute the source can write; no combination is invalid"
)]
pub struct ClassFieldAttrs {
    pub schema: SchemaAttrs,
    pub skip: bool,
    pub stream_done: bool,
    pub must_exist: bool,
    pub json_rename: Option<String>,
    pub json_flatten: bool,
    pub json_fallback: bool,
    pub redact: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct EnumVariantAttrs {
    pub schema: SchemaAttrs,
    pub skip: bool,
    pub json_rename: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct ClassAttrs {
    pub schema: SchemaAttrs,
    pub stream_done: bool,
    pub json_omit_nulls: bool,
    pub redact: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct EnumAttrs {
    pub schema: SchemaAttrs,
}
