function main() -> int {
  own count = 0;
  for (own i = 0; i < 100000; i += 1) {
    own s = "hello world foo bar baz qux";
    own parts = s.split(" ");
    count += parts.length();
  };
  return count;
}
