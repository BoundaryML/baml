// Lambdas written with `=>` parse identically to `->`.
// The formatter normalizes `=>` to `->`.

// Fully annotated with fat arrow.
function test_annotated() -> int {
    own double = (x: int) => int { x * 2 }
    double(21)
}

// Zero-param fat arrow.
function test_zero_param() -> int {
    own constant = () => int { 42 }
    constant()
}

// Inferred return type with fat arrow.
function test_inferred() -> int {
    own double = (x: int) => { x * 2 }
    double(21)
}

// Multi-param fat arrow.
function test_multi_param() -> int {
    own add = (a: int, b: int) => int { a + b }
    add(20, 22)
}

// Fat arrow inside match arm — fat arrow of match vs fat arrow of lambda.
function test_in_match(x: int) -> int {
    match (x) {
        0 => {
            own inc = (y: int) => int { y + 1 }
            inc(10)
        }
        _ => 0
    }
}

// Mixed arrows in the same program.
function test_mixed() -> int {
    own a = (x: int) -> int { x + 1 }
    own b = (x: int) => int { x + 2 }
    a(0) + b(0)
}

// The same unambiguous JS/TS spelling is accepted in a top-level signature;
// the formatter repairs it to the canonical thin arrow.
function test_top_level_fat_arrow(x: int) => int {
    x + 1
}
