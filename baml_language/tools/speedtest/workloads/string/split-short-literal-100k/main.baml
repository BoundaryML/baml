function main() -> int {
  own s = "hello world foo bar baz qux";
  own delim = " ";
  own count = 0;
  for (own i = 0; i < 100000; i += 1) {
    own parts = s.split(delim);
    count += parts.length();
  };
  return count;
}
