//
// B-735: https://linear.app/boundaryml2/issue/B-735
// A binding assigned only inside a loop body must NOT stay narrowed
// after the loop - zero iterations leave the entry value. The post-loop
// environment merges the loop's exit edges, and loop entry is one of
// them, so `best` is still `int | null` and the `?? 0` is required. TIR
// leaked the body narrowing and typed `best` as int after the loop.
function f(xs: int[], limit: int) -> int {
    own best: int? = null;
    for own x in xs {
        best = x;
    }
    best ?? 0
 // ^^^^^^^^^ int
}
