use super::{BamlClassFloat, PackageBamlImpl};
use crate::errors::{VmBamlError, VmRustFnError};

impl BamlClassFloat for PackageBamlImpl {

    fn signum(float: f64) -> f64 {
        if float.is_nan() { 1.0 } else { float.signum() }
    }

    fn round(float: f64) -> f64 {
        float.round()
    }

    fn pow(float: f64, exp: f64) -> f64 {
        float.powf(exp)
    }

    fn log(float: f64, base: f64) -> f64 {
        float.log(base)
    }

    fn log10(float: f64) -> f64 {
        float.log10()
    }

    fn cbrt(float: f64) -> f64 {
        float.cbrt()
    }

    fn hypot(float: f64, other: f64) -> f64 {
        float.hypot(other)
    }

    fn sin(float: f64) -> f64 {
        float.sin()
    }

    fn cos(float: f64) -> f64 {
        float.cos()
    }

    fn tan(float: f64) -> f64 {
        float.tan()
    }

    fn asin(float: f64) -> f64 {
        float.asin()
    }

    fn acos(float: f64) -> f64 {
        float.acos()
    }

    fn atan(float: f64) -> f64 {
        float.atan()
    }

    fn atan2(float: f64, other: f64) -> f64 {
        float.atan2(other)
    }

    fn sinh(float: f64) -> f64 {
        float.sinh()
    }

    fn cosh(float: f64) -> f64 {
        float.cosh()
    }

    fn tanh(float: f64) -> f64 {
        float.tanh()
    }

    fn asinh(float: f64) -> f64 {
        float.asinh()
    }

    fn acosh(float: f64) -> f64 {
        float.acosh()
    }

    fn atanh(float: f64) -> f64 {
        float.atanh()
    }

    fn parse(text: &bex_str::BexStr) -> Result<f64, VmRustFnError> {
        let s = text.as_str();
        s.parse::<f64>().map_err(|e| {
            VmBamlError::ParseError {
                message: format!("float.parse: cannot parse {s:?} as float: {e}"),
            }
            .into()
        })
    }
}
