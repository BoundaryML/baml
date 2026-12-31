// Array destructure in own … else: bare identifiers inside a pattern are
// TYPE patterns by default, so the binding names need explicit `own`
// markers. The whole pattern is refutable on `int[]` because the array
// could be shorter than two elements.
function FirstTwo(xs: int[]) -> int {
  own [a, b] = xs else { return -1; };
  a + b
}
