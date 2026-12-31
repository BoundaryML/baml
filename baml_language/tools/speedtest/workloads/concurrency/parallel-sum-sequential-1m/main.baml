function main() -> int {
  own s = 0;
  own i = 0;
  while i < 1000000 {
    s += i;
    i += 1;
  };
  s
}
