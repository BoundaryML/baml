use std::collections::BTreeMap;

use baml_sdkgen_types::{FunctionArgumentDefault, Ty};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SyncAsync {
    Sync,
    Async,
}

pub(crate) struct PyFunction {
    pub(crate) py_name: String,
    pub(crate) baml_fqn: String,
    pub(crate) mode: SyncAsync,
    pub(crate) param_names: Vec<String>,
    pub(crate) wire_param_names: Vec<String>,
    pub(crate) arg_defaults: Vec<Option<FunctionArgumentDefault>>,
    pub(crate) arg_tys: Vec<Ty>,
    pub(crate) return_ty: Ty,
    pub(crate) generic_params: Vec<String>,
    pub(crate) wire_generic_params: Vec<String>,
    pub(crate) type_var_names: BTreeMap<String, String>,
    pub(crate) docstring: Option<String>,
    pub(crate) raises_names: Vec<String>,
    pub(crate) overloads: Vec<PyOverload>,
}

impl PyFunction {
    pub(crate) fn signature_tys(&self) -> impl Iterator<Item = &Ty> {
        self.arg_tys
            .iter()
            .chain(std::iter::once(&self.return_ty))
            .chain(
                self.overloads
                    .iter()
                    .flat_map(|o| o.arg_tys.iter().chain(std::iter::once(&o.return_ty))),
            )
    }
}

#[derive(Clone, Debug)]
pub(crate) struct PyOverload {
    pub(crate) arg_tys: Vec<Ty>,
    pub(crate) return_ty: Ty,
    pub(crate) generic_params: Vec<String>,
    pub(crate) type_var_names: BTreeMap<String, String>,
}
