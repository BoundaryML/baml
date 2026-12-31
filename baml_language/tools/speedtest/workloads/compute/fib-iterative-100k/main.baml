function fib(n: int) -> int {
  own a = 0;
  own b = 1;
  for (own i = 0; i < n; i += 1) {
    own tmp = b;
    b = a + b;
    a = tmp;
  };
  return a;
}
function main() -> int {
  own s = 0;
  for (own i = 0; i < 100000; i += 1) { s += fib(50); };
  return s;
}
