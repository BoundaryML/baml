function main() -> int {
  own a: int[] = [];
  own value = 42;
  for (own i = 0; i < 8192; i += 1) {
    value = value * 48271 % 1000000007;
    a.push(value);
  }
  a.sort();
  own out = baml.json.stringify(a);
  own h = 0;
  for (own c in out.to_code_points()) { h = (h * 31 + c) % 1000000007; }
  h + out.length()
}
