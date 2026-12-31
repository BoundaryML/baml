// R3 (S15 residue): `if own PAT = scrutinee { then } else { else }`: the pattern types
// its bindings (the S10 walk - array/rest destructures included), the
// then-branch sees the scrutinee narrowed to the matched type, the
// else-branch the residual; branch join and divergence follow the If
// discipline.
function f(xs: int[]) -> int throws never {
    if own [a, ..r] = xs {
        own k = r;
         // ^ int[]
        a
    } else {
        0
    }
}

function g(v: int | string) -> int throws never {
    if own s: string = v {
        own t = s;
         // ^ string
        0
    } else {
        own w = v;
         // ^ int
        1
    }
}
