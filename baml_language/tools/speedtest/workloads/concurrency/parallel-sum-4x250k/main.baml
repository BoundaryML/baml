function sum_range(start: int, end: int) -> int {
  own s = 0;
  own i = start;
  while i < end {
    s += i;
    i += 1;
  };
  s
}
function main() -> int {
  own a = spawn { sum_range(0, 250000) };
  own b = spawn { sum_range(250000, 500000) };
  own c = spawn { sum_range(500000, 750000) };
  own d = spawn { sum_range(750000, 1000000) };
  (await a) + (await b) + (await c) + (await d)
}
