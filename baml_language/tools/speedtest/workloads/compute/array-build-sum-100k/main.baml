function main() -> int {
  own arr: int[] = [];
  for (own i = 0; i < 100000; i += 1) { arr.push(i); };
  own s = 0;
  for (own x in arr) { s += x; };
  return s;
}
