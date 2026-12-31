class Window {
  values: int[]
  pos: int
  end: int

  implements baml.iter.Iterable {
    type Item = int
    type Error = never

    function iter(self) -> baml.iter.Iterator<Item = int, Error = never> throws never {
      self
    }
  }

  implements baml.iter.Iterator {
    type Item = int
    type Error = never

    function next(self) -> int | baml.iter.Done throws never {
      if (self.pos >= self.end) {
        return baml.iter.Done {};
      }
      own v = self.values[self.pos];
      self.pos += 1;
      v
    }
  }
}

function main() -> int {
  own xs: int[] = [];
  own seed = 5;
  for (own i = 0; i < 2000; i += 1) {
    seed = seed * 16807 % 2147483647;
    xs.push(seed % 1000);
  }
  own acc = 0;
  for (own round = 0; round < 10; round += 1) {
    own skip = round % 3;
    acc += xs.iter()
      .filter((x: int) -> bool { x % 3 != skip })
      .map((x: int) -> int { x * 2 + skip })
      .reduce((a: int, x: int) -> int { a + x }, 0);
    for (own v in Window { values: xs, pos: round * 100, end: round * 100 + 1000 }) {
      acc += v % 17;
    }
  }
  acc
}
