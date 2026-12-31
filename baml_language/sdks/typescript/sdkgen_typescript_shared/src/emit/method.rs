use baml_sdkgen_types::{FunctionArgumentDefault, Ty};

use crate::emit::function::SyncAsync;

pub(crate) struct TypeScriptMethodBinding {
    pub(crate) name: String,
    pub(crate) baml_fqn: String,
    pub(crate) mode: SyncAsync,
    pub(crate) kind: MethodKind,
    pub(crate) required_args: Vec<RequiredArg>,
    pub(crate) optional_args: Vec<OptionalArg>,
    pub(crate) return_ty: Ty,
    pub(crate) generic_params: Vec<String>,
    pub(crate) docstring: Option<String>,
    pub(crate) raises_names: Vec<String>,
}

#[derive(Clone)]
pub(crate) struct RequiredArg {
    pub(crate) name: String,
    pub(crate) ty: Ty,
}

#[derive(Clone)]
pub(crate) struct OptionalArg {
    pub(crate) name: String,
    pub(crate) ty: Ty,
    pub(crate) default: FunctionArgumentDefault,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MethodKind {
    Static,
    Instance,
}

impl TypeScriptMethodBinding {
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

    pub(crate) fn runtime_required_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        if matches!(self.kind, MethodKind::Instance) {
            names.push("self".to_string());
        }
        names.extend(self.required_names());
        names
    }
}
