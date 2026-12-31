class Point {
  x: int
  y: int

  function origin() -> Point {
    Point { x: 0, y: 0 }
  }

  function norm1(self) -> int {
    self.x + self.y
  }
}

function Shift(p: Point, dx: int) -> Point {
  Point { x: p.x + dx, y: p.y }
}
