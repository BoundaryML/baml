use std::{collections::BTreeMap, rc::Rc};

use baml_sdkgen_types::{FunctionArgumentDefault, Ty};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SyncAsync {
    Sync,
    Async,
}

pub(crate) struct TypeScriptFunction {
    pub(crate) name: String,
    pub(crate) baml_fqn: String,
    pub(crate) mode: SyncAsync,
    pub(crate) param_names: Vec<String>,
    pub(crate) arg_tys: Vec<Ty>,
    pub(crate) arg_defaults: Vec<Option<FunctionArgumentDefault>>,
    pub(crate) return_ty: Ty,
    pub(crate) generic_params: Vec<String>,
    pub(crate) docstring: Option<String>,
    pub(crate) raises_names: Vec<String>,
    pub(crate) projection: Option<Rc<TsProjection>>,
}

#[derive(Debug)]
pub(crate) struct TsProjection {
    pub(crate) arg_tys: Vec<Ty>,
    pub(crate) return_ty: Ty,
    pub(crate) branches: BTreeMap<(String, String), Vec<TsProjectionBranch>>,
}

#[derive(Debug)]
pub(crate) struct TsProjectionBranch {
    pub(crate) pattern: Ty,
    pub(crate) params: Vec<String>,
    pub(crate) binding: Ty,
}
