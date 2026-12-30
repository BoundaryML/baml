//! A function's default expressions. The rest of its signature is
//! [`function_data`](crate::item_data::function_data).

use baml_compiler2_ast::{DefaultExprId, FunctionDefaults};

use crate::loc::FunctionLoc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionParameterDefaults {
    /// One default-expression reference per parameter, parallel to
    /// [`FunctionData::params`](crate::item_data::FunctionData::params).
    pub params: Vec<Option<DefaultExprId>>,
    /// The definition-local default expression arena and source map.
    pub defaults: FunctionDefaults,
}

impl FunctionParameterDefaults {
    pub fn param_default(&self, index: usize) -> Option<DefaultExprId> {
        self.params.get(index).copied().flatten()
    }
}

/// A function's default expressions. Kept apart from its signature so that
/// changing one does not invalidate consumers that only need callable shape or
/// optionality.
#[salsa::tracked(returns(ref))]
pub fn function_parameter_defaults<'db>(
    db: &'db dyn crate::Db,
    function: FunctionLoc<'db>,
) -> FunctionParameterDefaults {
    let data = function.def(db);
    FunctionParameterDefaults {
        params: data.params.iter().map(|param| param.default).collect(),
        defaults: data.defaults.clone(),
    }
}
