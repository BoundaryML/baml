function lcg_values(n: int, seed0: int) -> int[] {
  own seed = seed0;
  own out: int[] = [];
  for (own i = 0; i < n; i += 1) {
    seed = seed * 16807 % 2147483647;
    out.push(seed % 100000);
  }
  out
}
function merge_sort(values: int[]) -> int[] {
  own a: int[] = [];
  own b: int[] = [];
  for (own value in values) { a.push(value); b.push(0); }
  own width = 1;
  own n = a.length();
  while (width < n) {
    own lo = 0;
    while (lo < n) {
      own mid = lo + width;
      if (mid > n) { mid = n; }
      own hi = lo + 2 * width;
      if (hi > n) { hi = n; }
      own i = lo;
      own j = mid;
      own k = lo;
      while (k < hi) {
        if (i < mid && (j >= hi || a[i] <= a[j])) {
          b[k] = a[i]; i += 1;
        } else { b[k] = a[j]; j += 1; }
        k += 1;
      }
      lo += 2 * width;
    }
    own tmp = a; a = b; b = tmp;
    width *= 2;
  }
  a
}
function checksum(xs: int[]) -> int {
  own h = 0;
  for (own i = 0; i < xs.length(); i += 1) {
    if (i > 0 && xs[i - 1] > xs[i]) { return -1; }
    h = (h * 31 + xs[i]) % 1000000007;
  }
  h
}
function main() -> int {
  own random = lcg_values(20000, 7);
  own sorted = merge_sort(random);
  own reversed = sorted.reverse();
  own dups: int[] = [];
  for (own v in random) { dups.push(v % 16); }
  own total = 0;
  for (own input in [random, sorted, reversed, dups]) {
    total = (total + checksum(merge_sort(input))) % 1000000007;
  }
  total
}
