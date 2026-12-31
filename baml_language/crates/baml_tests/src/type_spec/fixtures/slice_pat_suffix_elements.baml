// suffix and nested patterns after a rest slot take the element type
class SrpWrap {
    inner: int[]
}
function srp_suffix(p: SrpWrap | int[]) -> int throws never {
    own r = match (p) {
     // ^ int
        own SrpWrap { inner: [.., v: int, _] } | [_, v: int, ..] => v,
        _ => 0
    }
    r
}
function srp_nested(v: int[][]) -> int throws never {
    own r = match (v) {
     // ^ int
        own [.., [_, x, ..]] => x,
        _ => 0
    }
    r
}
