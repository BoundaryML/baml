use baml_sdkgen_types::{Name, Ty};

pub(crate) struct PyTypeAlias {
    pub(crate) py_name: String,
    pub(crate) source: Name,
    pub(crate) resolves_to: Ty,
    /// If true, render via `typing_extensions.TypeAliasType` so
    /// recursive self-references resolve through Pydantic's
    /// definitions / `$ref` machinery instead of inlining.
    pub(crate) recursive: bool,
}
