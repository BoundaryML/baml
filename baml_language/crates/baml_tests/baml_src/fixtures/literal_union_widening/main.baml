function arrayOfInts() -> int[] {
  own x = [1, 2, 3];
  return x;
}

function mapOfInts() -> map<string, int> {
  own m = {"a": 1, "b": 2};
  return m;
}

function nestedArray() -> int[][] {
  own x = [[1, 2], [3, 4]];
  return x;
}

function annotatedLiteralUnion() -> int {
  own x: 1 | 2 = 1;
  return x;
}
