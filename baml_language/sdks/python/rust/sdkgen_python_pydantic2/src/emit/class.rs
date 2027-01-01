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
    pub(crate) constructible: bool,
    pub(crate) static_methods: Vec<PyMethodBinding>,
    pub(crate) instance_methods: Vec<PyMethodBinding>,
    pub(crate) views: Vec<PyView>,
}

impl PyClass {
    pub(crate) fn view_methods(&self) -> impl Iterator<Item = &PyMethodBinding> {
        self.views
            .iter()
            .flat_map(|v| v.static_methods.iter().chain(&v.instance_methods))
    }

    pub(crate) fn view_interface_tys(&self) -> impl Iterator<Item = Ty> + '_ {
        self.views
            .iter()
            .map(|v| Ty::Class(v.interface.clone(), Vec::new().into()))
    }

    pub(crate) fn view_field_tys(&self) -> impl Iterator<Item = &Ty> {
        self.views
            .iter()
            .flat_map(|v| v.fields.iter().map(|f| &f.ty))
    }
}

pub(crate) struct PyViewField {
    pub(crate) name: String,
    pub(crate) wire_name: String,
    pub(crate) iface_qn: String,
    pub(crate) ty: Ty,
}

pub(crate) struct PyView {
    pub(crate) py_name: String,
    pub(crate) interface: Name,
    pub(crate) interface_key: String,
    pub(crate) args: Vec<String>,
    pub(crate) interface_text: String,
    pub(crate) fields: Vec<PyViewField>,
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
