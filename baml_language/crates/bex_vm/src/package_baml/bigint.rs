use std::sync::Arc;

pub(crate) use baml_type::MAX_BIGINT_BITS;
use bex_str::BexStr;
use num_bigint::{BigInt, BigUint, Sign};

use super::{BamlClassBigint, PackageBamlImpl};
use crate::{
    BexVm,
    errors::{VmBamlError, VmPanic, VmRustFnError},
};

impl BamlClassBigint for PackageBamlImpl {

    fn isqrt(bigint: Arc<BigInt>) -> Result<Arc<BigInt>, VmRustFnError> {
        if bigint.sign() == Sign::Minus {
            return Err(VmBamlError::InvalidArgument {
                message: format!(
                    "bigint.isqrt: negative input ({bigint}) has no integer square root"
                ),
            }
            .into());
        }
        Ok(Arc::new(bigint.sqrt()))
    }

    fn pow(
        _vm: &mut BexVm,
        bigint: Arc<BigInt>,
        exp: Arc<BigInt>,
    ) -> Result<Arc<BigInt>, VmRustFnError> {
        if exp.sign() == Sign::Minus {
            return Ok(Arc::new(BigInt::ZERO));
        }
        if bigint.as_ref() == &BigInt::ZERO {
            let is_zero_exp = exp.as_ref() == &BigInt::ZERO;
            return Ok(Arc::new(if is_zero_exp {
                BigInt::from(1)
            } else {
                BigInt::ZERO
            }));
        }
        if bigint.as_ref() == &BigInt::from(1) {
            return Ok(Arc::new(BigInt::from(1)));
        }
        if bigint.as_ref() == &BigInt::from(-1) {
            let is_even = exp.as_ref() % 2 == BigInt::ZERO;
            return Ok(Arc::new(if is_even {
                BigInt::from(1)
            } else {
                BigInt::from(-1)
            }));
        }
        let base_bits = bigint.bits();
        let exp_u32 = u32::try_from(exp.as_ref()).map_err(|_| {
            alloc_failure_panic(format!(
                "bigint.pow: exponent ({exp}) exceeds memory limits"
            ))
        })?;
        let estimated_bits = base_bits.saturating_mul(u64::from(exp_u32));
        if estimated_bits > MAX_BIGINT_BITS {
            return Err(alloc_failure_panic(format!(
                "bigint.pow: result of {bigint}^{exp} would require ~{estimated_bits} bits (limit: {MAX_BIGINT_BITS})"
            )));
        }
        Ok(Arc::new(bigint.pow(exp_u32)))
    }

    fn ilog(bigint: Arc<BigInt>, base: Arc<BigInt>) -> Result<Arc<BigInt>, VmRustFnError> {
        if bigint.sign() != Sign::Plus {
            return Err(VmBamlError::InvalidArgument {
                message: format!("bigint.ilog: input ({bigint}) must be positive"),
            }
            .into());
        }
        if *base < BigInt::from(2u32) {
            return Err(VmBamlError::InvalidArgument {
                message: format!("bigint.ilog: base ({base}) must be at least 2"),
            }
            .into());
        }
        if base.as_ref() == &BigInt::from(2u32) {
            return Ok(Arc::new(BigInt::from(bigint.bits() - 1)));
        }
        let denom = base.bits().saturating_sub(1).max(1);
        let k_max_u64 = (bigint.bits() / denom)
            .saturating_add(1)
            .min(u64::from(u32::MAX));
        let k_max = u32::try_from(k_max_u64).unwrap_or(u32::MAX);

        let mut lo: u32 = 0;
        let mut hi: u32 = k_max;
        while lo < hi {
            let mid = lo + (hi - lo).div_ceil(2);
            let candidate = base.pow(mid);
            if &candidate <= bigint.as_ref() {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        Ok(Arc::new(BigInt::from(lo)))
    }

    fn to_int(bigint: Arc<BigInt>) -> Result<i64, VmRustFnError> {
        i64::try_from(bigint.as_ref()).map_err(|_| {
            VmBamlError::InvalidArgument {
                message: format!(
                    "bigint.to_int: a {}-bit value is outside int's range \
                     (int is 64-bit signed)",
                    bigint.bits()
                ),
            }
            .into()
        })
    }

    fn parse(text: &BexStr) -> Result<Arc<BigInt>, VmRustFnError> {
        let text: &str = text;
        let (sign_str, digits) = if let Some(rest) = text.strip_prefix('-') {
            ("-", rest)
        } else if let Some(rest) = text.strip_prefix('+') {
            ("", rest)
        } else {
            ("", text)
        };

        if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
            return Err(VmBamlError::ParseError {
                message: format!("bigint.parse: cannot parse {text:?} as bigint"),
            }
            .into());
        }

        if digits.len() > baml_type::MAX_BIGINT_DECIMAL_DIGITS {
            return Err(VmPanic::AllocFailure {
                message: format!(
                    "bigint.parse: input has {} decimal digits, more than the \
                     {}-digit limit (bigint cap: {} bits)",
                    digits.len(),
                    baml_type::MAX_BIGINT_DECIMAL_DIGITS,
                    MAX_BIGINT_BITS
                ),
            }
            .into());
        }

        let full = format!("{sign_str}{digits}");
        BigInt::parse_bytes(full.as_bytes(), 10)
            .map(Arc::new)
            .ok_or_else(|| {
                VmBamlError::ParseError {
                    message: format!("bigint.parse: cannot parse {text:?} as bigint"),
                }
                .into()
            })
    }

    fn _random_byte_count(lower: Arc<BigInt>, upper: Arc<BigInt>) -> i64 {
        if lower >= upper {
            return 0;
        }
        i64::try_from(random_draw_bits(&lower, &upper).div_ceil(8)).unwrap_or_else(|_| {
            unreachable!("bigint._random_byte_count: a range that wide cannot be allocated")
        })
    }

    fn _random_in_range(draw: &[u8], lower: Arc<BigInt>, upper: Arc<BigInt>) -> Arc<BigInt> {
        if lower >= upper {
            return upper;
        }
        let bits = random_draw_bits(&lower, &upper);
        let width = usize::try_from(bits.div_ceil(8)).unwrap_or_else(|_| {
            unreachable!("bigint._random_in_range: a range that wide cannot be allocated")
        });
        if draw.len() < width {
            return upper;
        }

        let mut buf = draw[..width].to_vec();
        if let Some(top) = buf.first_mut() {
            let excess = width as u64 * 8 - bits;
            *top &= 0xFF_u8 >> excess;
        }

        let sample = BigUint::from_bytes_be(&buf);
        let range = random_range(&lower, &upper);
        if sample < range {
            Arc::new(BigInt::from(sample) + lower.as_ref())
        } else {
            upper
        }
    }
}

fn random_range(lower: &BigInt, upper: &BigInt) -> BigUint {
    debug_assert!(
        lower < upper,
        "bigint.random: empty range is the caller's to reject"
    );
    (upper - lower)
        .to_biguint()
        .unwrap_or_else(|| unreachable!("bigint.random: lower < upper makes the range positive"))
}

fn random_draw_bits(lower: &BigInt, upper: &BigInt) -> u64 {
    (random_range(lower, upper) - 1_u32).bits()
}

pub(crate) fn alloc_failure_panic(message: String) -> VmRustFnError {
    VmRustFnError::Panic(VmPanic::AllocFailure { message })
}
