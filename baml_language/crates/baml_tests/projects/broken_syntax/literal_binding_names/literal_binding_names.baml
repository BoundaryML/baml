// `true`, `false` and `null` are values: a `let` cannot bind one as a name,
// where it would read as a test of that value.

function if_let_true(b: bool) -> string {
    if let true = b {
        return "then";
    }
    "else"
}

function let_null_else(n: int?) -> string {
    let null = n else {
        return "else";
    };
    "then"
}

function let_false() -> int {
    let false = 1;
    0
}
