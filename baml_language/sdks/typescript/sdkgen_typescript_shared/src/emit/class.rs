use baml_sdkgen_types::{ClassCrossing, Name, Ty};

use crate::emit::method::TypeScriptMethodBinding;

pub(crate) struct TypeScriptClass {
    pub(crate) name: String,
    /// Source pool key. The native back end looks the class up by it, and it
    /// marks the five runtime-owned stdlib types (media + stream).
    pub(crate) source: Name,
    pub(crate) generic_params: Vec<String>,
    pub(crate) docstring: Option<String>,
    pub(crate) crossing: ClassCrossing,
    pub(crate) constructible: bool,
    pub(crate) properties: Vec<TypeScriptClassProperty>,
    pub(crate) static_methods: Vec<TypeScriptMethodBinding>,
    pub(crate) instance_methods: Vec<TypeScriptMethodBinding>,
    pub(crate) views: Vec<TsView>,
}

pub(crate) struct TsViewField {
    pub(crate) name: String,
    pub(crate) iface_qn: String,
    pub(crate) ty: Ty,
}

pub(crate) struct TsView {
    pub(crate) interface: Name,
    pub(crate) interface_key: String,
    pub(crate) args: Vec<String>,
    pub(crate) interface_text: String,
    pub(crate) fields: Vec<TsViewField>,
    pub(crate) instance_methods: Vec<TypeScriptMethodBinding>,
}

pub(crate) struct TypeScriptClassProperty {
    pub(crate) name: String,
    pub(crate) wire_name: String,
    pub(crate) ty: Ty,
    pub(crate) nullable: bool,
    pub(crate) docstring: Option<String>,
}
