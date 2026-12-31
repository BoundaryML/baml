class Point {
  x: int
  y: int
}
function main() -> int {
  own s = 0;
  for (own i = 0; i < 100000; i += 1) {
    own p = Point { x: i, y: i * 2 };
    s += p.x + p.y;
  };
  return s;
}
