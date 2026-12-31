function main() -> int {
  own names = ["apple", "pear", "plum", "fig", "kiwi"];
  own families = ["FR", "VG", "DY"];
  own seed = 7;
  own total = 0;
  for (own i = 0; i < 10000; i += 1) {
    seed = seed * 16807 % 2147483647;
    own a = names[seed % 5];
    own b = families[i % 3];
    own s = `${a}/${b}`;
    total += s.length();
  }
  total
}
