function main() -> int {
  own s = "                              the quick brown fox jumps over the lazy dog and runs through the meadow with great enthusiasm                              ";
  own total = 0;
  for (own i = 0; i < 100000; i += 1) {
    own t = s.trim();
    total += t.length();
  };
  return total;
}
