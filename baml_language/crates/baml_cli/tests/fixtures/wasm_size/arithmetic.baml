// The program of `e2e_arithmetic_loops_recursion_floats_strings_switch` in
// crates/baml_tests/tests/cranelift_e2e.rs (entry point `main_test`).
function fib(n: int) -> int throws never {
    if (n <= 1) {
        n
    } else {
        fib(n - 1) + fib(n - 2)
    }
}

function classify(x: int) -> string throws never {
    match (x) {
        0 => "zero",
        1 => "one",
        2 => "two",
        _ => "many",
    }
}

function main_test() -> string throws never {
    let f20 = fib(20);
    let sum = 0;
    let i = 1;
    while (i <= 10) {
        sum += i;
        i += 1;
    }
    let math = ((100 - 37) * 2) / 3 + (17 % 5) + ((6 & 3) | (1 << 3));
    let fl = (1.5 + 2.25) * 2.0;
    let sw = classify(0) + "," + classify(2) + "," + classify(99);
    `${f20}|${sum}|${math}|${fl}|${sw}`
}
