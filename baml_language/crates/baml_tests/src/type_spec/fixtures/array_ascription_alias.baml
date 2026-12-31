// array-pattern ascriptions resolve aliases before the element demand
type AaaInts = int[]
function aaa_any(u: unknown) -> int throws never {
    own [a, b]: AaaInts = u
    own r = a + b
     // ^ int
    r
}
