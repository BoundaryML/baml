// ── Only `global` declares a global ──────────────────────────────────────────
// `own` and `let` still declare it, so its readers resolve: one error each, no
// cascade.
own WITH_OWN = 13;
let WITH_LET = 14;

function reads_both() -> int {
    WITH_OWN + WITH_LET
}

// ── A variable in a body starts with `own` ──────────────────────────────────
// `let` and `global` still declare it: one error each.
function in_a_body(pair: (int, int)) -> int {
    let a = 1;
    global b = 2;
    let (c, d) = pair;
    for (let i = 0; i < 3; i += 1) {
        a += i;
    }
    match (a) {
        let e: int => b + c + d + e,
    }
}
