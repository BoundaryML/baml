use super::{BamlClassFloat, PackageBamlImpl};
use crate::errors::{VmBamlError, VmRustFnError};

impl BamlClassFloat for PackageBamlImpl {
    // Note: `is_nan`, `is_infinite`, `is_finite`, `fract`, `ifloor`, `iceil`,
    // `iround`, `itrunc`, `exp`, `ln`, `log2`, `to_radians`, `to_degrees`, and
    // the float constants are implemented directly in `float.baml`.

    // ── Magnitude ─────────────────────────────────────────────────────────────

    fn abs(float: f64) -> f64 {
        float.abs()
    }

    // No `min` / `max` / `clamp` here: `float` gets them from
    // `baml.ops.Compare`, whose defaults are driven by the total float order
    // (`bex_vm_types::float_order`). See the note in `float.baml`.

    fn signum(float: f64) -> f64 {
        // Native because BAML cannot observe the sign of a zero: the total
        // order treats `-0.0` and `0.0` as one value (`==` says equal, and
        // `-0.0 < 0.0` is false), and `1.0 / 0.0` throws rather than yielding
        // a signed infinity. `f64::signum` already gives ±1.0 for ±0.0; only
        // the NaN case is overridden, to +1.0, so signum is total and never
        // returns NaN — matching the order, which ranks NaN above every
        // number.
        if float.is_nan() { 1.0 } else { float.signum() }
    }

    // ── Rounding (returns float) ──────────────────────────────────────────────

    fn floor(float: f64) -> f64 {
        float.floor()
    }

    fn ceil(float: f64) -> f64 {
        float.ceil()
    }

    fn round(float: f64) -> f64 {
        float.round()
    }

    fn trunc(float: f64) -> f64 {
        float.trunc()
    }

    // ── Power / logarithm ─────────────────────────────────────────────────────

    fn sqrt(float: f64) -> f64 {
        float.sqrt()
    }

    fn pow(float: f64, exp: f64) -> f64 {
        float.powf(exp)
    }

    fn log(float: f64, base: f64) -> f64 {
        float.log(base)
    }

    // Note: `exp`, `ln` and `log2` are implemented directly in `float.baml`.
    // `log10` is native because the `.baml`-level `self.log(10.0)` is a ratio
    // of logarithms and loses the last bits at clean inputs (`1000.0` gives
    // `2.9999999999999996`). Rust bounds the precision of neither, so this
    // buys a measured improvement on the cases tested, not a guarantee.

    fn log10(float: f64) -> f64 {
        float.log10()
    }

    fn cbrt(float: f64) -> f64 {
        // Native because `pow(1.0 / 3.0)` is NaN for every negative base (a
        // non-integer exponent) and misses perfect cubes (`1000.0` ->
        // `9.999999999999998`). The NaN half is definitional; the accuracy
        // half is measured.
        float.cbrt()
    }

    fn hypot(float: f64, other: f64) -> f64 {
        float.hypot(other)
    }

    // ── Trigonometry ──────────────────────────────────────────────────────────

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

    // Note: `to_radians` and `to_degrees` are implemented directly in
    // `float.baml` — no Rust trampoline needed.

    // ── Parsing / randomness ──────────────────────────────────────────────────

    fn parse(text: &bex_str::BexStr) -> Result<f64, VmRustFnError> {
        let s = text.as_str();
        s.parse::<f64>().map_err(|e| {
            VmBamlError::ParseError {
                message: format!("float.parse: cannot parse {s:?} as float: {e}"),
            }
            .into()
        })
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "bits <= 2^53 - 1 fits f64's mantissa exactly"
    )]
    fn _unit_from_draw(draw: i64) -> f64 {
        // A `random_int` draw is 64 uniform bits; use the top 53.
        let bits = draw.cast_unsigned() >> 11; // <= 2^53 - 1
        bits as f64 * (1.0 / (1u64 << 53) as f64)
    }
}
