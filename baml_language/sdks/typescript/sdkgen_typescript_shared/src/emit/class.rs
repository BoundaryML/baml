use baml_sdkgen_types::{ClassCrossing, Name, Ty};

use crate::emit::method::TypeScriptMethodBinding;

pub(crate) struct TypeScriptClass {
    pub(crate) name: String,
    pub(crate) source: Name,
    pub(crate) generic_params: Vec<String>,
    pub(crate) docstring: Option<String>,
    pub(crate) crossing: ClassCrossing,
    pub(crate) properties: Vec<TypeScriptClassProperty>,
    pub(crate) static_methods: Vec<TypeScriptMethodBinding>,
    pub(crate) instance_methods: Vec<TypeScriptMethodBinding>,
}

pub(crate) struct TypeScriptClassProperty {
    pub(crate) name: String,
    pub(crate) ty: Ty,
    pub(crate) nullable: bool,
    pub(crate) docstring: Option<String>,
}
