function setup() -> int[][] {
  own seed = 7;
  own random: int[] = [];
  own dups: int[] = [];
  for (own i = 0; i < 1024; i += 1) {
    seed = seed * 16807 % 2147483647;
    random.push(seed % 100000);
    dups.push(seed % 16);
  }
  own sorted: int[] = [];
  own reversed: int[] = [];
  for (own i = 0; i < 1024; i += 1) {
    sorted.push(i * 3);
    reversed.push((1023 - i) * 3);
  }
  [random, sorted, reversed, dups]
}

function quick_sort(values: int[]) -> int[] {
  own a: int[] = [];
  for (own v in values) { a.push(v); }
  own lows: int[] = [0];
  own highs: int[] = [a.length() - 1];
  own top = 1;
  while (top > 0) {
    top -= 1;
    own lo = lows[top];
    own hi = highs[top];
    if (lo < hi) {
      own pivot = a[lo + (hi - lo) / 2];
      own lt = lo;
      own i = lo;
      own gt = hi;
      while (i <= gt) {
        if (a[i] < pivot) {
          own v = a[lt]; a[lt] = a[i]; a[i] = v; lt += 1; i += 1;
        } else if (a[i] > pivot) {
          own v = a[gt]; a[gt] = a[i]; a[i] = v; gt -= 1;
        } else {
          i += 1;
        }
      }
      if (top == lows.length()) { lows.push(lo); highs.push(lt - 1); }
      else { lows[top] = lo; highs[top] = lt - 1; }
      top += 1;
      if (top == lows.length()) { lows.push(gt + 1); highs.push(hi); }
      else { lows[top] = gt + 1; highs[top] = hi; }
      top += 1;
    }
  }
  a
}

function run(inputs: int[][]) -> int {
  own check = 0;
  for (own input in inputs) {
    own out = baml.json.stringify(quick_sort(input));
    own h = 0;
    for (own c in out.to_code_points()) { h = (h * 31 + c) % 1000000007; }
    check = (check + h + out.length()) % 1000000007;
  }
  check
}

function main() -> int {
  run(setup())
}
