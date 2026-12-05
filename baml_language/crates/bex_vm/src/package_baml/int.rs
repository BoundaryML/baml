use super::{BamlClassInt, PackageBamlImpl};
use crate::errors::{VmBamlError, VmRustFnError};

impl BamlClassInt for PackageBamlImpl {
    // Note: `abs`, `isqrt`, `pow`, `ilog`, `leading_zeros`, `leading_ones`,
    // `trailing_zeros`, `trailing_ones`, `count_zeros`, `count_ones`,
    // `random`, `max_value`, and `min_value` are implemented directly in
    // `int.baml`.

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
