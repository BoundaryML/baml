//! Literal types of constant arithmetic.

use super::*;

pub(super) fn negate_literal(lit: &Literal, freshness: Freshness) -> Option<Ty> {
    let negated = match lit {
        Literal::Int(n) => Literal::Int(n.wrapping_neg()),
        Literal::Bigint(n) => Literal::Bigint(-n.clone()),
        // The float's WRITTEN digits are preserved exactly: negation is a
        // sign-prefix toggle, never a parse/format round trip.
        Literal::Float(text) => Literal::Float(match text.strip_prefix('-') {
            Some(rest) => rest.to_owned(),
            None => format!("-{text}"),
        }),
        Literal::String(_) | Literal::Bool(_) => return None,
    };
    Some(Ty::intern(InferTy::Literal(negated, freshness)))
}

/// Fold a binary operator over two literal TYPES into the literal
/// result - literal types are closed under the builtin operators
/// (RULING 2026-08-07; TIR's `try_fold_binary` lifted to the interned
/// layer; a deliberate divergence from TS, which never folds).
/// Freshness merges - fresh operands make a fresh result, so bindings
/// still widen (`let x = 1n + 2n` is `bigint`; only checked positions
/// see `3n`). `None` skips the fold: non-literal operands, mixed
/// bases, and any result the VM could not materialize (the bigint
/// allocation cap, division by zero, non-finite floats) -
/// the unfolded dispatch result stands and the runtime raises the
/// same catchable error the through-a-variable path gets.
pub(super) fn const_fold_binary(
    op: baml_compiler2_ast::BinaryOp,
    lhs: &Ty,
    rhs: &Ty,
) -> Option<Ty> {
    use baml_compiler2_ast::BinaryOp;
    let (InferTy::Literal(a, a_fresh), InferTy::Literal(b, b_fresh)) = (lhs.kind(), rhs.kind())
    else {
        return None;
    };
    let freshness = match (a_fresh, b_fresh) {
        (Freshness::Regular, Freshness::Regular) => Freshness::Regular,
        _ => Freshness::Fresh,
    };
    let lit = |value: Literal| Ty::intern(InferTy::Literal(value, freshness));
    let boolean = |value: bool| Some(lit(Literal::Bool(value)));
    let int = |value: i64| Some(lit(Literal::Int(value)));
    match (a, b) {
        (Literal::Int(a), Literal::Int(b)) => {
            let (a, b) = (*a, *b);
            match op {
                // Int arithmetic wraps, as the VM's does.
                BinaryOp::Add => int(a.wrapping_add(b)),
                BinaryOp::Sub => int(a.wrapping_sub(b)),
                BinaryOp::Mul => int(a.wrapping_mul(b)),
                BinaryOp::Div if b != 0 => int(a.wrapping_div(b)),
                BinaryOp::Mod if b != 0 => int(a.wrapping_rem(b)),
                BinaryOp::BitAnd => Some(lit(Literal::Int(a & b))),
                BinaryOp::BitOr => Some(lit(Literal::Int(a | b))),
                BinaryOp::BitXor => Some(lit(Literal::Int(a ^ b))),
                // The same semantic value used by the VM defines folding.
                // Negative counts remain unfolded so runtime dispatch raises
                // the typed `NegativeBitShift` panic.
                BinaryOp::Shl => int(baml_type::int::shl(a, b).ok()?),
                BinaryOp::Shr => int(baml_type::int::shr(a, b).ok()?),
                BinaryOp::Eq => boolean(a == b),
                BinaryOp::Ne => boolean(a != b),
                BinaryOp::Lt => boolean(a < b),
                BinaryOp::Le => boolean(a <= b),
                BinaryOp::Gt => boolean(a > b),
                BinaryOp::Ge => boolean(a >= b),
                _ => None,
            }
        }
        (Literal::Bigint(a), Literal::Bigint(b)) => {
            use num_bigint::{BigInt, Sign};
            let capped = |value: BigInt| {
                (value.bits() <= baml_type::MAX_BIGINT_BITS).then(|| lit(Literal::Bigint(value)))
            };
            match op {
                BinaryOp::Add => capped(a + b),
                BinaryOp::Sub => capped(a - b),
                BinaryOp::Mul => {
                    // Pre-flight matching `Instruction::MulBigint`.
                    if a.bits().saturating_add(b.bits()) > baml_type::MAX_BIGINT_BITS {
                        return None;
                    }
                    capped(a * b)
                }
                BinaryOp::Div if b.sign() != Sign::NoSign => capped(a / b),
                BinaryOp::Mod if b.sign() != Sign::NoSign => capped(a % b),
                BinaryOp::BitAnd => capped(a & b),
                BinaryOp::BitOr => capped(a | b),
                BinaryOp::BitXor => capped(a ^ b),
                // Shl growth is bounded by the allocation cap; a count
                // past `usize` (or past the cap) defers to the runtime
                // AllocFailure. Shr cannot grow: huge counts saturate
                // to `0n` / `-1n`, mirroring `Instruction::ShrBigint`.
                BinaryOp::Shl if b.sign() != Sign::Minus => {
                    let shift = usize::try_from(b).ok()?;
                    if a.bits().saturating_add(u64::try_from(shift).ok()?)
                        > baml_type::MAX_BIGINT_BITS
                    {
                        return None;
                    }
                    capped(a << shift)
                }
                BinaryOp::Shr if b.sign() != Sign::Minus => match usize::try_from(b) {
                    Ok(shift) => capped(a >> shift),
                    Err(_) => capped(if a.sign() == Sign::Minus {
                        BigInt::from(-1)
                    } else {
                        BigInt::ZERO
                    }),
                },
                BinaryOp::Eq => boolean(a == b),
                BinaryOp::Ne => boolean(a != b),
                BinaryOp::Lt => boolean(a < b),
                BinaryOp::Le => boolean(a <= b),
                BinaryOp::Gt => boolean(a > b),
                BinaryOp::Ge => boolean(a >= b),
                _ => None,
            }
        }
        (Literal::Float(a_text), Literal::Float(b_text)) => {
            let a: f64 = a_text.parse().ok()?;
            let b: f64 = b_text.parse().ok()?;
            let float = |value: f64| Some(lit(Literal::Float(format_float(value)?)));
            // The comparisons below are plain IEEE, not BAML's total float
            // order (`bex_vm_types::float_order`, which the runtime opcodes
            // use). The two agree on every finite value — they differ only on
            // NaN — and a float LITERAL is always finite: source has no NaN
            // spelling and `format_float` refuses to fold a non-finite result.
            // A NaN-valued literal type would break that, so it would have to
            // route these six through the total order instead.
            match op {
                BinaryOp::Add => float(a + b),
                BinaryOp::Sub => float(a - b),
                BinaryOp::Mul => float(a * b),
                BinaryOp::Div if b != 0.0 => float(a / b),
                BinaryOp::Mod if b != 0.0 => float(a % b),
                #[allow(clippy::float_cmp)] // Intentional: literal float equality.
                BinaryOp::Eq => boolean(a == b),
                #[allow(clippy::float_cmp)] // Intentional: literal float inequality.
                BinaryOp::Ne => boolean(a != b),
                BinaryOp::Lt => boolean(a < b),
                BinaryOp::Le => boolean(a <= b),
                BinaryOp::Gt => boolean(a > b),
                BinaryOp::Ge => boolean(a >= b),
                _ => None,
            }
        }
        (Literal::Bool(a), Literal::Bool(b)) => match op {
            BinaryOp::And => boolean(*a && *b),
            BinaryOp::Or => boolean(*a || *b),
            BinaryOp::Eq => boolean(a == b),
            BinaryOp::Ne => boolean(a != b),
            _ => None,
        },
        (Literal::String(a), Literal::String(b)) => match op {
            BinaryOp::Add => Some(lit(Literal::String(format!("{a}{b}")))),
            BinaryOp::Eq => boolean(a == b),
            BinaryOp::Ne => boolean(a != b),
            BinaryOp::Lt => boolean(a < b),
            BinaryOp::Le => boolean(a <= b),
            BinaryOp::Gt => boolean(a > b),
            BinaryOp::Ge => boolean(a >= b),
            _ => None,
        },
        _ => None,
    }
}

/// A folded float formatted so it always reads back as a float (a
/// trailing `.0` when the value prints integral); non-finite results
/// refuse the fold.
pub(super) fn format_float(value: f64) -> Option<String> {
    if !value.is_finite() {
        return None;
    }
    let text = format!("{value}");
    if text.contains('.') {
        Some(text)
    } else {
        Some(format!("{text}.0"))
    }
}
