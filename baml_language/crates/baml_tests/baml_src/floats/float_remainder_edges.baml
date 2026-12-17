// Float remainder against an infinite divisor, and a fractional remainder.
// Operands come from parameters so the compiler cannot fold them.

function fre_inf(zero: float) -> float throws never {
    1.0 / zero
}

function fre_finite_mod_inf(x: float, zero: float) -> float throws never {
    x % fre_inf(zero)
}

function fre_mod(a: float, b: float) -> float throws never {
    a % b
}

test "finite_remainder_of_positive_infinity_is_the_dividend" {
    assert.equal(fre_finite_mod_inf(1.5, 0.0), 1.5)
}

test "negative_finite_remainder_of_positive_infinity_is_the_dividend" {
    assert.equal(fre_finite_mod_inf(-1.5, 0.0), -1.5)
}

test "fractional_remainder_is_exact" {
    assert.equal(fre_mod(10.5, 3.0), 1.5)
}
