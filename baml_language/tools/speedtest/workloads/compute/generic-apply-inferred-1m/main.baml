function gapply<T>(f: (T) -> T, x: T) -> T { f(x) }
function main() -> int {
  own double = (x: int) -> int { x * 2 };
  own s = 0;
  for (own i = 0; i < 1000000; i += 1) { s += gapply(double, i); };
  return s;
}
