use std::collections::BTreeMap;

use baml_sdkgen_types::{FunctionArgumentDefault, Ty};

use crate::emit::function::SyncAsync;

pub(crate) struct PyMethodBinding {
    pub(crate) py_name: String,
    pub(crate) baml_fqn: String,
    pub(crate) mode: SyncAsync,
    pub(crate) required_args: Vec<RequiredArg>,
    pub(crate) optional_args: Vec<OptionalArg>,
    pub(crate) kind: MethodKind,
    pub(crate) return_ty: Ty,
    pub(crate) generic_params: Vec<String>,
    pub(crate) wire_generic_params: Vec<String>,
    pub(crate) type_var_names: BTreeMap<String, String>,
    pub(crate) docstring: Option<String>,
    pub(crate) raises_names: Vec<String>,
}

#[derive(Clone)]
pub(crate) struct RequiredArg {
    pub(crate) name: String,
    pub(crate) wire_name: String,
    pub(crate) ty: Ty,
}

#[derive(Clone)]
pub(crate) struct OptionalArg {
    pub(crate) name: String,
    pub(crate) wire_name: String,
    pub(crate) ty: Ty,
    pub(crate) default: FunctionArgumentDefault,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MethodKind {
    Static,
    Instance,
}

impl PyMethodBinding {
    pub(crate) fn required_names(&self) -> Vec<String> {
        self.required_args
            .iter()
            .map(|arg| arg.name.clone())
            .collect()
    }

    pub(crate) fn optional_names(&self) -> Vec<String> {
        self.optional_args
            .iter()
            .map(|arg| arg.name.clone())
            .collect()
    }

    pub(crate) fn param_aliases(&self) -> Vec<(String, String)> {
        self.required_args
            .iter()
            .map(|arg| (&arg.name, &arg.wire_name))
            .chain(
                self.optional_args
                    .iter()
                    .map(|arg| (&arg.name, &arg.wire_name)),
            )
            .filter(|(host, wire)| host != wire)
            .map(|(host, wire)| (host.clone(), wire.clone()))
            .collect()
    }

    pub(crate) fn runtime_required_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        if matches!(self.kind, MethodKind::Instance) {
            names.push("self".to_string());
        }
        names.extend(self.required_names());
        names
    }
}
