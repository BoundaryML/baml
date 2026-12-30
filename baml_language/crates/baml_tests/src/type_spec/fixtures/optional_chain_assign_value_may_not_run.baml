// `n?.f = v` evaluates `v` only where the chain reaches the place, as the
// right operand of `?.`: what `v` assigns holds on one path only, and its
// divergence is not the statement's.
class SkA {
    a: int
    xs: int[]
}

class SkB {
    b: string
}

function sk_write_joins(n: SkA?, s: string) -> void {
    let x: int | string = s;
    n?.a = { x = 1; 5 };
    let y = x;
     // ^ int | string
}

function sk_compound_write_joins(n: SkA?, s: string) -> void {
    let x: int | string = s;
    n?.a += { x = 1; 5 };
    let y = x;
     // ^ int | string
}

function sk_index_write_joins(n: SkA?, s: string) -> void {
    let x: int | string = s;
    n?.xs[0] = { x = 1; 5 };
    let y = x;
     // ^ int | string
}

function sk_divergence_is_scoped(n: SkA?, x: int?) -> int {
    if (x == null) {
        n?.a = { return 7; };
    }
    x ?? 0
//  ^ int | null
}

function sk_plain_write_holds(n: SkA, s: string) -> void {
    let x: int | string = s;
    n.a = { x = 1; 5 };
    let y = x;
     // ^ int
}
