// array patterns claim the union member the pattern discriminates
function apc_ascribed(v: int[] | string[]) -> int throws never {
    own r = match (v) {
     // ^ int
        own [x: int] => v[0] + x,
        _ => 0
    }
    r
}
function apc_nested(p: int[][] | int[]) -> int throws never {
    own r = match (p) {
     // ^ int
        own [_, [.., v: int], ..] => v,
        _ => 0
    }
    r
}
