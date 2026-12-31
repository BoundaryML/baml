// `own` in front of a pattern covers every name in it, so an `own` inside is an
// error. The name is declared all the same: nothing is reported where it is used.

class CdPoint {
    x: int,
    y: (int, int),
}

function own_in_a_tuple(pair: (int, int)) -> int {
    own (own a, b) = pair;
    a + b
}

function own_in_a_nested_tuple(nested: (int, (int, int))) -> int {
    own (a, (own b, c)) = nested;
    a + b + c
}

function own_in_a_list(xs: int[]) -> int {
    own [first, own second, ..own rest] = xs else { return 0; };
    first + second + rest.length()
}

function own_in_a_class(p: CdPoint) -> int {
    own CdPoint { x: own px, y: (a, b) } = p;
    px + a + b
}

function own_in_a_for_header(pairs: (int, int)[]) -> int {
    own total = 0;
    for (own (own a, b) in pairs) {
        total += a + b;
    }
    total
}

function own_in_a_match_arm(pair: (int, int)) -> int {
    match (pair) {
        own (own a, 1) => a,
        own (a, own b) => a + b,
    }
}

// Without one in front, each name says it.
function own_on_each_name(pair: (int, int)) -> int {
    match (pair) {
        (own a, 1) => a,
        (own a, own b) => a + b,
    }
}

// After a colon stands a type, so the name inside it needs its own.
function own_after_a_colon(nested: (int, (int, int))) -> int {
    own (a, inner: (own b, own c)) = nested;
    a + b + c + inner.0
}

// A bare word is a type check here, and `y` is a new variable that lacks its `own`.
function own_is_missing(p: CdPoint) -> int {
    match (p) {
        CdPoint { x: int, y } => y.0,
    }
}
