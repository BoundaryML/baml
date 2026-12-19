use baml_sdkgen_types::{Name, Ty};

pub(crate) struct TypeScriptTypeAlias {
    pub(crate) name: String,
    pub(crate) source: Name,
    pub(crate) resolves_to: Ty,
    pub(crate) recursive: bool,
}
