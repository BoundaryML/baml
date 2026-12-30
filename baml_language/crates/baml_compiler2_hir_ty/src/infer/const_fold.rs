//! Literal types of constant arithmetic.

use baml_compiler2_ast::BinaryOp;

use super::{Freshness, InferTy, Literal, Ty};

/// The literal type of a negated numeric literal. `None` for the literals
/// `-` does not apply to. An int wraps, as the VM's does: `-int.min_value()`
/// is `int.min_value()`.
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
/// result: literal types are closed under the builtin operators.
/// Freshness merges - one fresh operand makes a fresh result, so bindings
/// still widen (`let x = 1n + 2n` is `bigint`; only checked positions
/// see `3n`). `None` skips the fold: non-literal operands, mixed
/// bases, and any result the VM could not materialize (the bigint
/// allocation cap, division by zero, a negative shift count, non-finite
/// floats) - the unfolded dispatch result stands and the runtime raises the
/// same catchable error the through-a-variable path gets.
pub(super) fn const_fold_binary(op: BinaryOp, lhs: &Ty, rhs: &Ty) -> Option<Ty> {
    let (InferTy::Literal(a, a_fresh), InferTy::Literal(b, b_fresh)) = (lhs.kind(), rhs.kind())
    else {
        return None;
    };
    let freshness = match (a_fresh, b_fresh) {
        (Freshness::Regular, Freshness::Regular) => Freshness::Regular,
        _ => Freshness::Fresh,
    };
    let folded = fold_literals(op, a, b)?;
    Some(Ty::intern(InferTy::Literal(folded, freshness)))
}

fn fold_literals(op: BinaryOp, a: &Literal, b: &Literal) -> Option<Literal> {
    match (a, b) {
        (Literal::Int(a), Literal::Int(b)) => {
            let (a, b) = (*a, *b);
            Some(Literal::Int(match op {
                // Int arithmetic wraps, as the VM's does.
                BinaryOp::Add => a.wrapping_add(b),
                BinaryOp::Sub => a.wrapping_sub(b),
                BinaryOp::Mul => a.wrapping_mul(b),
                BinaryOp::Div if b != 0 => a.wrapping_div(b),
                BinaryOp::Mod if b != 0 => a.wrapping_rem(b),
                BinaryOp::BitAnd => a & b,
                BinaryOp::BitOr => a | b,
                BinaryOp::BitXor => a ^ b,
                BinaryOp::Shl => baml_type::int::shl(a, b).ok()?,
                BinaryOp::Shr => baml_type::int::shr(a, b).ok()?,
                _ => return fold_comparison(op, &a, &b),
            }))
        }
        (Literal::Bigint(a), Literal::Bigint(b)) => {
            use baml_type::MAX_BIGINT_BITS;
            use num_bigint::Sign;
            let value = match op {
                BinaryOp::Add => a + b,
                BinaryOp::Sub => a - b,
                // The runtime refuses a product by its operands' sizes, before
                // it multiplies.
                BinaryOp::Mul if a.bits().saturating_add(b.bits()) <= MAX_BIGINT_BITS => a * b,
                BinaryOp::Div if b.sign() != Sign::NoSign => a / b,
                BinaryOp::Mod if b.sign() != Sign::NoSign => a % b,
                BinaryOp::BitAnd => a & b,
                BinaryOp::BitOr => a | b,
                BinaryOp::BitXor => a ^ b,
                BinaryOp::Shl => {
                    // Past the cap the runtime reports the failed allocation.
                    let shift = u64::try_from(b).ok()?;
                    if a.bits().saturating_add(shift) > MAX_BIGINT_BITS {
                        return None;
                    }
                    a << shift
                }
                // Shifting out every bit leaves the sign (`0n` / `-1n`), and
                // so does any larger count.
                BinaryOp::Shr if b.sign() != Sign::Minus => {
                    a >> u64::try_from(b).unwrap_or(u64::MAX).min(a.bits())
                }
                _ => return fold_comparison(op, a, b),
            };
            (value.bits() <= MAX_BIGINT_BITS).then_some(Literal::Bigint(value))
        }
        (Literal::Float(a), Literal::Float(b)) => {
            let a: f64 = a.parse().ok()?;
            let b: f64 = b.parse().ok()?;
            let value = match op {
                BinaryOp::Add => a + b,
                BinaryOp::Sub => a - b,
                BinaryOp::Mul => a * b,
                BinaryOp::Div if b != 0.0 => a / b,
                BinaryOp::Mod if b != 0.0 => a % b,
                // Plain IEEE comparison, where the runtime uses BAML's total
                // float order. The two differ only on NaN, and a float
                // LITERAL is always finite: source has no NaN spelling and
                // `format_float` refuses to fold a non-finite result. A NaN
                // literal type would need the runtime's order here.
                _ => return fold_comparison(op, &a, &b),
            };
            format_float(value).map(Literal::Float)
        }
        (Literal::Bool(a), Literal::Bool(b)) => Some(Literal::Bool(match op {
            BinaryOp::And => *a && *b,
            BinaryOp::Or => *a || *b,
            BinaryOp::Eq => a == b,
            BinaryOp::Ne => a != b,
            _ => return None,
        })),
        (Literal::String(a), Literal::String(b)) => match op {
            BinaryOp::Add => Some(Literal::String(format!("{a}{b}"))),
            _ => fold_comparison(op, a, b),
        },
        _ => None,
    }
}

/// `a op b` for the comparison operators; `None` for any other.
fn fold_comparison<T: PartialOrd>(op: BinaryOp, a: &T, b: &T) -> Option<Literal> {
    Some(Literal::Bool(match op {
        BinaryOp::Eq => a == b,
        BinaryOp::Ne => a != b,
        BinaryOp::Lt => a < b,
        BinaryOp::Le => a <= b,
        BinaryOp::Gt => a > b,
        BinaryOp::Ge => a >= b,
        _ => return None,
    }))
}

/// A folded float formatted so it always reads back as a float (a
/// trailing `.0` when the value prints integral); non-finite results
/// refuse the fold.
fn format_float(value: f64) -> Option<String> {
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
