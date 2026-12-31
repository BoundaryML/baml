class Vec {
  x: int
  y: int
  function norm2(self) -> int {
    return self.x * self.x + self.y * self.y
  }
}
function main() -> int {
  own acc = 0;
  for (own i = 0; i < 100000; i += 1) {
    own v = Vec { x: i, y: i + 1 };
    acc += v.norm2();
  };
  return acc;
}
