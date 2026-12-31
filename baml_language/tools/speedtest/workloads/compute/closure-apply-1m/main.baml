function apply(f: (int) -> int, x: int) -> int { f(x) }
function main() -> int {
  own double = (x: int) -> int { x * 2 };
  own s = 0;
  for (own i = 0; i < 1000000; i += 1) { s += apply(double, i); };
  return s;
}
