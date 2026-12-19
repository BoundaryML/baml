use std::collections::BTreeMap;

use baml_sdkgen_types::{Name, Ty};

use crate::emit::method::PyMethodBinding;

pub(crate) struct PyClass {
    pub(crate) py_name: String,
    #[allow(dead_code)]
    pub(crate) source: Name,
    pub(crate) generic_params: Vec<String>,
    pub(crate) wire_generic_params: Vec<String>,
    pub(crate) type_var_names: BTreeMap<String, String>,
    pub(crate) docstring: Option<String>,
    pub(crate) body: PyClassBody,
    pub(crate) static_methods: Vec<PyMethodBinding>,
    pub(crate) instance_methods: Vec<PyMethodBinding>,
}

pub(crate) enum PyClassBody {
    Fields(Vec<PyClassProperty>),
    Opaque,
}

impl PyClass {
    pub(crate) fn properties(&self) -> &[PyClassProperty] {
        match &self.body {
            PyClassBody::Fields(properties) => properties,
            PyClassBody::Opaque => &[],
        }
    }
}

pub(crate) struct PyClassProperty {
    pub(crate) name: String,
    pub(crate) wire_name: String,
    pub(crate) ty: Ty,
    pub(crate) nullable: bool,
    pub(crate) docstring: Option<String>,
}
