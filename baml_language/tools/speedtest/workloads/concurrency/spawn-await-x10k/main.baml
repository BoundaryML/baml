function main() -> int {
  own s = 0;
  for (own i = 0; i < 10000; i += 1) {
    s += await spawn { 1 };
  };
  s
}
