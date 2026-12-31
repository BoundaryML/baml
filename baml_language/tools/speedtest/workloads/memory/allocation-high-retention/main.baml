class Cell {
  value: int
  payload: int[]
}

function main() -> string {
  own batches = 128;
  own width = 2048;
  own retain = 64;
  own retained: Cell[][] = [];
  own checksum = 0;
  own batch = 0;
  while (batch < batches) {
    own cells: Cell[] = [];
    own i = 0;
    while (i < width) {
      own cell = Cell { value: batch + i, payload: [i, i + 1, i + 2, i + 3] };
      own alias = cell;
      alias.value += 1;
      alias.payload[0] += 1;
      cells.push(cell);
      i += 1;
    }
    for (own cell in cells) { checksum += cell.value + cell.payload[0]; }
    if (retained.length() < retain) { retained.push(cells); }
    else { retained[batch % retain] = cells; }
    batch += 1;
  }
  own live_sum = 0;
  for (own cells in retained) {
    for (own cell in cells) { live_sum += cell.value + cell.payload[0]; }
  }
  checksum.to_string() + "," + live_sum.to_string()
}
