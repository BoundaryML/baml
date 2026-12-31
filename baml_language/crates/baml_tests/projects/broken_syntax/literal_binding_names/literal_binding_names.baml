// `true`, `false` and `null` are values: an `own` cannot bind one as a name,
// where it would read as a test of that value.

function if_own_true(b: bool) -> string {
    if own true = b {
        return "then";
    }
    "else"
}

function own_null_else(n: int?) -> string {
    own null = n else {
        return "else";
    };
    "then"
}

function own_false() -> int {
    own false = 1;
    0
}
