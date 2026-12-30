// A demand on an operator's result does not decide it
//
// While an operand is still open, the result is a variable, and the demand on
// it can solve that variable first. The operator's real result must still fit
// the demand: `id(1.5) + 1` is a `float` whatever is asked of it.
function id<T>(x: T) -> T throws never {
    x
}

function float_as_int() -> int throws never {
    id(1.5) + 1
//  ^^^^^^^^^^^ mismatch: expected int, got float
}

function int_as_string() -> string throws never {
    let s: string = id(1) + 1;
                 // ^^^^^^^^^ mismatch: expected string, got int
    s
}

function int_into_a_wider_type() -> int | string throws never {
    let n: int | string = id(1) + 1;
     // ^ int | string
    n
}

// A literal type seen first does not decide a variable that an operator's
// result also reaches.
function three() -> 3 throws never {
    3
}

type Bit = 0 | 1

function literal_seed(z: Bit) -> int throws never {
    let a = [1, 2].reduce((a, b) -> { a + b }, three());
     // ^ int
    let b = [1, 2].reduce((a, b) -> { a + b }, z);
     // ^ int
    a + b
}

// Without an operator on its way, a literal type stays what it is.
type Status = "ok" | "bad"

function pick<T>(a: T, b: T) -> T throws never {
    a
}

function literal_type_kept(x: Status) -> int throws never {
    match (pick(x, id(x))) {
        "ok" => 1,
        "bad" => 2,
    }
}
