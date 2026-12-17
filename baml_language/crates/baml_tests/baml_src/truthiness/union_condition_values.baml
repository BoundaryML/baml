// Truthiness of values reaching a condition through a `float | string | null`
// parameter, including string slices, which are a distinct representation
// from literal strings.

function tuc_is_truthy(v: float | string | null) -> int throws never {
    if (v) { 1 } else { 0 }
}

function tuc_zero(zero: float) -> int throws never {
    tuc_is_truthy(zero)
}

function tuc_neg_zero(zero: float) -> int throws never {
    tuc_is_truthy(-zero)
}

function tuc_slice(from: int, to: int) -> int throws never {
    tuc_is_truthy("abc".slice(from, to))
}

test "union_float_zero_is_falsy" { assert.equal(tuc_zero(0.0), 0) }
test "union_float_negative_zero_is_falsy" { assert.equal(tuc_neg_zero(0.0), 0) }
test "union_float_nonzero_is_truthy" { assert.equal(tuc_is_truthy(1.5), 1) }
test "union_empty_string_is_falsy" { assert.equal(tuc_is_truthy(""), 0) }
test "union_nonempty_string_is_truthy" { assert.equal(tuc_is_truthy("hi"), 1) }
test "union_empty_string_slice_is_falsy" { assert.equal(tuc_slice(1, 1), 0) }
test "union_nonempty_string_slice_is_truthy" { assert.equal(tuc_slice(1, 2), 1) }
test "union_null_is_falsy" { assert.equal(tuc_is_truthy(null), 0) }
