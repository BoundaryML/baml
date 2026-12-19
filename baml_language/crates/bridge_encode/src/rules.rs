use num_bigint::BigInt;
use num_traits::{FromPrimitive, ToPrimitive};

use crate::host::Scalar;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rules {
    Python,
    JavaScript,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScalarSlot {
    Int,
    Bigint,
    Float,
    Bool,
    String,
    Bytes,
    Open,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Answer<T> {
    AsIs(T),
    Converted(T),
    No,
}

impl Rules {
    pub(crate) fn fit(self, scalar: &Scalar, slot: ScalarSlot) -> Answer<Scalar> {
        match self {
            Rules::Python => python(scalar, slot),
            Rules::JavaScript => javascript(scalar, slot),
        }
    }

    pub(crate) fn lists_are_not_tuples(self) -> bool {
        match self {
            Rules::Python => true,
            Rules::JavaScript => false,
        }
    }
}

fn only(scalar: &Scalar, kind: ScalarSlot, slot: ScalarSlot) -> Answer<Scalar> {
    if slot == kind || slot == ScalarSlot::Open {
        Answer::AsIs(scalar.clone())
    } else {
        Answer::No
    }
}

fn python(scalar: &Scalar, slot: ScalarSlot) -> Answer<Scalar> {
    match (scalar, slot) {
        (Scalar::Bool(_), _) => only(scalar, ScalarSlot::Bool, slot),
        (Scalar::Int(_), ScalarSlot::Int | ScalarSlot::Open) => Answer::AsIs(scalar.clone()),
        (Scalar::Int(int), ScalarSlot::Float) => match exact_float(*int) {
            Some(float) => Answer::Converted(Scalar::Float(float)),
            None => Answer::No,
        },
        (Scalar::Int(int), ScalarSlot::Bigint) => {
            Answer::Converted(Scalar::BigInt(BigInt::from(*int)))
        }
        (Scalar::Int(_), ScalarSlot::Bool | ScalarSlot::String | ScalarSlot::Bytes) => Answer::No,
        (Scalar::BigInt(_), ScalarSlot::Bigint | ScalarSlot::Open) => Answer::AsIs(scalar.clone()),
        (Scalar::BigInt(big), ScalarSlot::Float) => match exact_float_big(big) {
            Some(float) => Answer::Converted(Scalar::Float(float)),
            None => Answer::No,
        },
        (
            Scalar::BigInt(_),
            ScalarSlot::Int | ScalarSlot::Bool | ScalarSlot::String | ScalarSlot::Bytes,
        ) => Answer::No,
        (Scalar::Float(_), _) => only(scalar, ScalarSlot::Float, slot),
        (Scalar::String, _) => only(scalar, ScalarSlot::String, slot),
        (Scalar::Bytes, _) => only(scalar, ScalarSlot::Bytes, slot),
    }
}

fn javascript(scalar: &Scalar, slot: ScalarSlot) -> Answer<Scalar> {
    match (scalar, slot) {
        (Scalar::Bool(_), _) => only(scalar, ScalarSlot::Bool, slot),
        (Scalar::Float(value), ScalarSlot::Int) => match integral(*value) {
            Some(int) => Answer::AsIs(Scalar::Int(int)),
            None => Answer::No,
        },
        (Scalar::Float(value), ScalarSlot::Float) => {
            if integral(*value).is_some() {
                Answer::Converted(scalar.clone())
            } else {
                Answer::AsIs(scalar.clone())
            }
        }
        (Scalar::Float(value), ScalarSlot::Open) => match integral(*value) {
            Some(int) => Answer::AsIs(Scalar::Int(int)),
            None => Answer::AsIs(scalar.clone()),
        },
        (
            Scalar::Float(_),
            ScalarSlot::Bigint | ScalarSlot::Bool | ScalarSlot::String | ScalarSlot::Bytes,
        ) => Answer::No,
        (Scalar::Int(_), ScalarSlot::Int | ScalarSlot::Open) => Answer::AsIs(scalar.clone()),
        (Scalar::Int(int), ScalarSlot::Float) => match exact_float(*int) {
            Some(float) => Answer::Converted(Scalar::Float(float)),
            None => Answer::No,
        },
        (
            Scalar::Int(_),
            ScalarSlot::Bigint | ScalarSlot::Bool | ScalarSlot::String | ScalarSlot::Bytes,
        ) => Answer::No,
        (Scalar::BigInt(_), ScalarSlot::Bigint | ScalarSlot::Open) => Answer::AsIs(scalar.clone()),
        (Scalar::BigInt(big), ScalarSlot::Int) => match big.to_i64() {
            Some(int) => Answer::Converted(Scalar::Int(int)),
            None => Answer::No,
        },
        (
            Scalar::BigInt(_),
            ScalarSlot::Float | ScalarSlot::Bool | ScalarSlot::String | ScalarSlot::Bytes,
        ) => Answer::No,
        (Scalar::String, _) => only(scalar, ScalarSlot::String, slot),
        (Scalar::Bytes, _) => only(scalar, ScalarSlot::Bytes, slot),
    }
}

#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "the round trip checks the cast was exact"
)]
fn exact_float(int: i64) -> Option<f64> {
    const LIMIT: f64 = 9_223_372_036_854_775_808.0;
    let float = int as f64;
    ((-LIMIT..LIMIT).contains(&float) && float as i64 == int).then_some(float)
}

fn exact_float_big(big: &BigInt) -> Option<f64> {
    let float = big.to_f64()?;
    (float.is_finite() && BigInt::from_f64(float).as_ref() == Some(big)).then_some(float)
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "the bounds make the cast exact"
)]
fn integral(value: f64) -> Option<i64> {
    const LIMIT: f64 = 9_223_372_036_854_775_808.0;
    (value.fract() == 0.0 && (-LIMIT..LIMIT).contains(&value)).then_some(value as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn int(value: i64) -> Scalar {
        Scalar::Int(value)
    }

    #[test]
    fn python_ints_convert_exactly_or_not_at_all() {
        assert_eq!(
            Rules::Python.fit(&int(3), ScalarSlot::Float),
            Answer::Converted(Scalar::Float(3.0))
        );
        assert_eq!(
            Rules::Python.fit(&int(1 << 53), ScalarSlot::Float),
            Answer::Converted(Scalar::Float(9_007_199_254_740_992.0))
        );
        assert_eq!(
            Rules::Python.fit(&int((1 << 53) + 1), ScalarSlot::Float),
            Answer::No
        );
        assert_eq!(
            Rules::Python.fit(&int(i64::MAX), ScalarSlot::Float),
            Answer::No
        );
        assert_eq!(
            Rules::Python.fit(&int(i64::MIN), ScalarSlot::Float),
            Answer::Converted(Scalar::Float(-9_223_372_036_854_775_808.0))
        );
        let big: BigInt = BigInt::from(1u64) << 63;
        assert_eq!(
            Rules::Python.fit(&Scalar::BigInt(big.clone()), ScalarSlot::Float),
            Answer::Converted(Scalar::Float(9_223_372_036_854_775_808.0))
        );
        assert_eq!(
            Rules::Python.fit(&Scalar::BigInt(big), ScalarSlot::Int),
            Answer::No
        );
        assert_eq!(
            Rules::Python.fit(&Scalar::Bool(true), ScalarSlot::Int),
            Answer::No
        );
        assert_eq!(
            Rules::Python.fit(&Scalar::Float(1.0), ScalarSlot::Int),
            Answer::No
        );
    }

    #[test]
    fn javascript_numbers_are_ints_when_integral() {
        assert_eq!(
            Rules::JavaScript.fit(&Scalar::Float(3.0), ScalarSlot::Int),
            Answer::AsIs(int(3))
        );
        assert_eq!(
            Rules::JavaScript.fit(&Scalar::Float(3.0), ScalarSlot::Float),
            Answer::Converted(Scalar::Float(3.0))
        );
        assert_eq!(
            Rules::JavaScript.fit(&Scalar::Float(2.5), ScalarSlot::Float),
            Answer::AsIs(Scalar::Float(2.5))
        );
        assert_eq!(
            Rules::JavaScript.fit(&Scalar::Float(2.5), ScalarSlot::Int),
            Answer::No
        );
        assert_eq!(
            Rules::JavaScript.fit(&Scalar::Float(3.0), ScalarSlot::Open),
            Answer::AsIs(int(3))
        );
        assert_eq!(
            Rules::JavaScript.fit(&Scalar::Float(3.0), ScalarSlot::Bigint),
            Answer::No
        );
        assert_eq!(
            Rules::JavaScript.fit(&Scalar::BigInt(BigInt::from(5)), ScalarSlot::Int),
            Answer::Converted(int(5))
        );
        assert_eq!(
            Rules::JavaScript.fit(&Scalar::BigInt(BigInt::from(1u64) << 63), ScalarSlot::Int),
            Answer::No
        );
        assert_eq!(
            Rules::JavaScript.fit(&Scalar::Float(9_223_372_036_854_775_808.0), ScalarSlot::Int),
            Answer::No
        );
        assert_eq!(
            Rules::JavaScript.fit(
                &Scalar::Float(-9_223_372_036_854_775_808.0),
                ScalarSlot::Int
            ),
            Answer::AsIs(int(i64::MIN))
        );
    }
}
