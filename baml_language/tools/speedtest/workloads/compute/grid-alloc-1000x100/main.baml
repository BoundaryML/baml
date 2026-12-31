function main() -> int {
  own grid: int[][] = [];
  for (own i = 0; i < 1000; i += 1) {
    own row: int[] = [];
    for (own j = 0; j < 100; j += 1) { row.push(i * 100 + j); };
    grid.push(row);
  };
  own s = 0;
  for (own row in grid) {
    for (own val in row) { s += val; };
  };
  return s;
}
