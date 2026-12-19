use std::cmp::Ordering;

use crate::bytecode::CmpOp;

#[inline]
#[must_use]
pub fn cmp(a: f64, b: f64) -> Ordering {
    a.partial_cmp(&b)
        .unwrap_or_else(|| a.is_nan().cmp(&b.is_nan()))
}

#[inline]
#[must_use]
pub fn eq(a: f64, b: f64) -> bool {
    a == b || (a.is_nan() && b.is_nan())
}

#[inline]
#[must_use]
pub fn apply(op: CmpOp, a: f64, b: f64) -> bool {
    match op {
        CmpOp::Eq => eq(a, b),
        CmpOp::NotEq => !eq(a, b),
        CmpOp::Lt => cmp(a, b).is_lt(),
        CmpOp::LtEq => cmp(a, b).is_le(),
        CmpOp::Gt => cmp(a, b).is_gt(),
        CmpOp::GtEq => cmp(a, b).is_ge(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn odd_nan() -> f64 {
        f64::from_bits(0xFFF8_0000_DEAD_BEEF)
    }

    #[test]
    fn equality_is_reflexive() {
        for x in [
            0.0,
            -0.0,
            1.5,
            -1.5,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NAN,
            odd_nan(),
        ] {
            assert!(eq(x, x), "{x} should equal itself");
            assert_eq!(cmp(x, x), Ordering::Equal, "{x} should compare equal");
        }
    }

    #[test]
    fn every_nan_is_one_value() {
        assert!(eq(f64::NAN, odd_nan()));
        assert!(eq(odd_nan(), -f64::NAN));
        assert_eq!(cmp(f64::NAN, odd_nan()), Ordering::Equal);
    }

    #[test]
    fn nan_is_the_greatest_float() {
        for x in [0.0, -0.0, 1.5, -1.5, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(cmp(f64::NAN, x), Ordering::Greater);
            assert_eq!(cmp(x, f64::NAN), Ordering::Less);
            assert!(!eq(f64::NAN, x));
        }
    }

    #[test]
    fn signed_zeros_are_one_value() {
        assert!(eq(-0.0, 0.0));
        assert_eq!(cmp(-0.0, 0.0), Ordering::Equal);
    }

    #[test]
    fn numbers_order_as_ieee() {
        assert_eq!(cmp(1.0, 2.0), Ordering::Less);
        assert_eq!(cmp(2.0, 1.0), Ordering::Greater);
        assert_eq!(cmp(f64::NEG_INFINITY, -1e308), Ordering::Less);
        assert_eq!(cmp(1e308, f64::INFINITY), Ordering::Less);
    }

    #[test]
    fn order_is_total() {
        let domain = [
            f64::NEG_INFINITY,
            -1.5,
            -0.0,
            0.0,
            1.5,
            f64::INFINITY,
            f64::NAN,
            odd_nan(),
        ];
        for &a in &domain {
            for &b in &domain {
                assert_eq!(cmp(a, b), cmp(b, a).reverse(), "antisymmetry: {a} vs {b}");
                for &c in &domain {
                    if cmp(a, b).is_le() && cmp(b, c).is_le() {
                        assert!(cmp(a, c).is_le(), "transitivity: {a} <= {b} <= {c}");
                    }
                }
            }
        }
    }

    #[test]
    fn operators_agree_with_the_order() {
        let domain = [
            f64::NEG_INFINITY,
            -1.5,
            -0.0,
            0.0,
            1.5,
            f64::INFINITY,
            f64::NAN,
        ];
        for &a in &domain {
            for &b in &domain {
                assert_eq!(apply(CmpOp::Eq, a, b), cmp(a, b).is_eq());
                assert_eq!(apply(CmpOp::NotEq, a, b), !cmp(a, b).is_eq());
                assert_eq!(apply(CmpOp::Lt, a, b), cmp(a, b).is_lt());
                assert_eq!(apply(CmpOp::LtEq, a, b), cmp(a, b).is_le());
                assert_eq!(apply(CmpOp::Gt, a, b), cmp(a, b).is_gt());
                assert_eq!(apply(CmpOp::GtEq, a, b), cmp(a, b).is_ge());
            }
        }
    }
}
