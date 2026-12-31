function f(v: int | string, a: int) -> int {
    own r = match (v) {
        own n: int => n,
                   // ^ int
        _ => a,
    };
    r
 // ^ int
}
