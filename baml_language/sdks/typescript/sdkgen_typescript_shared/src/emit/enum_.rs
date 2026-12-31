use baml_sdkgen_types::Name;

pub(crate) struct TypeScriptEnum {
    pub(crate) name: String,
    pub(crate) source: Name,
    pub(crate) variants: Vec<TypeScriptEnumVariant>,
    pub(crate) docstring: Option<String>,
}

pub(crate) struct TypeScriptEnumVariant {
    pub(crate) ident: String,
    pub(crate) value: String,
    pub(crate) docstring: Option<String>,
}
