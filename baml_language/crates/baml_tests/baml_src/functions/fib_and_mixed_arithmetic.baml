// Recursion depth, mixed-operator integer precedence, float arithmetic and an
// integer `match`, each fed through parameters so nothing folds at compile time.

function fma_fib(n: int) -> int {
    if (n <= 1) {
        n
    } else {
        fma_fib(n - 1) + fma_fib(n - 2)
    }
}

function fma_sum_to(n: int) -> int {
    let sum = 0;
    let i = 1;
    while (i <= n) {
        sum += i;
        i += 1;
    }
    sum
}

// Subtraction, multiplication, division, remainder, bitwise and shift in one
// expression: the precedence of each decides the result.
function fma_mixed(a: int, b: int, c: int, d: int) -> int {
    ((a - b) * 2) / 3 + (c % 5) + ((d & 3) | (1 << 3))
}

function fma_float(a: float, b: float) -> float {
    (a + b) * 2.0
}

function fma_classify(x: int) -> string {
    match (x) {
        0 => "zero",
        1 => "one",
        2 => "two",
        _ => "many",
    }
}

test "fib_of_twenty" { assert.equal(fma_fib(20), 6765) }
test "while_loop_sum" { assert.equal(fma_sum_to(10), 55) }
test "mixed_operator_precedence" { assert.equal(fma_mixed(100, 37, 17, 6), 54) }
test "float_sum_then_product" { assert.equal(fma_float(1.5, 2.25), 7.5) }
test "match_on_int_zero" { assert.equal(fma_classify(0), "zero") }
test "match_on_int_two" { assert.equal(fma_classify(2), "two") }
test "match_on_int_default_arm" { assert.equal(fma_classify(99), "many") }
