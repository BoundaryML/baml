use baml_sdkgen_types::Name;

pub(crate) struct PyEnum {
    pub(crate) py_name: String,
    #[allow(dead_code)]
    pub(crate) source: Name,
    pub(crate) variants: Vec<PyEnumVariant>,
    pub(crate) docstring: Option<String>,
}

pub(crate) struct PyEnumVariant {
    pub(crate) ident: String,
    pub(crate) value: String,
    pub(crate) docstring: Option<String>,
}
