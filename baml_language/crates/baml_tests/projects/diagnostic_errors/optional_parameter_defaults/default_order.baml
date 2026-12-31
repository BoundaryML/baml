// A default runs only when its argument is omitted, so the next default may
// run without it: what a default does to the flow (a narrowing, a write, a
// divergence) does not hold in the ones after it.
function BadReadsWriteOfEarlierDefault(x: int?, b: int = { x = 5; 1 }, c: int = x) -> int {
  b + c
}

function BadReadsTestOfEarlierDefault(x: int?, b: int = { if (x == null) { throw "null"; }; 1 }, c: int = x) -> int {
  b + c
}

function OkEachDefaultDiverges(a: int = { throw "a"; }, b: int = { throw "b"; }) -> int {
  a + b
}
