use super::{BamlClassInt, PackageBamlImpl};
use crate::errors::{VmBamlError, VmRustFnError};

impl BamlClassInt for PackageBamlImpl {

    fn parse(text: &bex_str::BexStr) -> Result<i64, VmRustFnError> {
        let s = text.as_str();
        s.parse::<i64>().map_err(|e| -> VmRustFnError {
            VmBamlError::ParseError {
                message: format!("int.parse: cannot parse {s:?} as int: {e}"),
            }
            .into()
        })
    }
}
