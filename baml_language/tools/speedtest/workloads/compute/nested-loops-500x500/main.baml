function main() -> int {
  own s = 0;
  for (own i = 0; i < 500; i += 1) {
    for (own j = 0; j < 500; j += 1) { s += i * j; };
  };
  return s;
}
