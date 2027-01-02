function idxs() -> int[] {
  [0, 1, -1, 2, -2, 5, -5, 6, 4294967296, 4294967297, -4294967296, 9223372036854775807, -9223372036854775807 - 1, 2147483648, -2147483648]
}

function probe(xs: int[], i: int) -> string {
  `${xs[i]}` catch_all_panics (e) { _ => "P" }
}

function probe_set(mut xs: int[], i: int) -> string {
  { xs[i] = 77; `${xs}` } catch_all_panics (e) { _ => "P" }
}

function collections() -> string {
  let out = "";
  let xs: int[] = [];
  let n = 0;
  while (n < 40) {
    xs.push(n * n);
    out = out + `${xs.length()}:${xs[xs.length() - 1]}:${xs.at(-1) ?? -9}:${xs.at(-41) ?? -9} `;
    n += 1;
  }
  out = out + "\n";
  let small = [10, 20, 30, 40, 50, 60];
  for (let i in idxs()) {
    let tmp = [1, 2, 3, 4, 5, 6];
    out = out + `${i}=>${probe(small, i)}|${small.at(i) ?? -9}|${probe_set(mut tmp, i)} `;
  }
  out = out + "\n";
  for (let i in idxs()) {
    for (let j in idxs()) {
      out = out + `${small.slice(i, j)}`;
    }
  }
  out = out + "\n";
  for (let i in idxs()) {
    out = out + ("abcdef".slice(i, 4) + "," + "abcdef".slice(-3, i) + ";");
  }
  out = out + "\n";
  // pop/shift/unshift/insert/remove_at/splice
  let a = [1, 2, 3, 4, 5, 6, 7, 8, 9];
  out = out + `${a.pop() ?? -9} ${a.shift() ?? -9} ${a}\n`;
  a.unshift(0);
  a.insert(99, 3);
  out = out + `${a} ${a.remove_at(2) ?? -9} ${a}\n`;
  let empty: int[] = [];
  out = out + `${empty.pop() ?? -9} ${empty.shift() ?? -9} ${empty.length()}\n`;
  // mutation during iteration
  let grow = [1, 2, 3];
  let seen = 0;
  while (seen < grow.length()) {
    let g = grow[seen];
    if (grow.length() < 10) { grow.push(g * 10); }
    seen += 1;
  }
  out = out + `seen=${seen} grow=${grow}\n`;
  // maps: insertion order, delete, reinsert, int keys, growth
  let m: map<int, string> = {};
  let k = 0;
  while (k < 100) {
    m[k * 7919 % 101] = `v${k}`;
    k += 1;
  }
  let d = 0;
  while (d < 100) {
    if (d % 3 == 0) { m.delete(d); }
    d += 1;
  }
  m[0] = "zero-again";
  m[3] = "three-again";
  out = out + `len=${m.length()} keys=${m.keys().collect()}\n`;
  out = out + `vals=${m.values().collect()}\n`;
  let ms: map<string, int[]> = {"b": [1], "a": [2], "c": [3]};
  ms["a"].push(5);
  out = out + `${ms} ${baml.json.stringify(ms)}\n`;
  let mutated = 0;
  for (let e in m.entries()) {
    if (mutated < 3) { m.set(e.0 + 1000, "new"); mutated += 1; }
  }
  out = out + `after=${m.length()}\n`;
  // sorting and searching
  let words = ["pear", "Apple", "fig", "apple", "Äpfel", "banana", "", "😀"];
  out = out + `${words.sort_by((x: string, y: string) -> baml.ops.Ordering { if (x < y) { baml.ops.Ordering.Less } else { if (x == y) { baml.ops.Ordering.Equal } else { baml.ops.Ordering.Greater } } })}\n`;
  out = out + `${words.sort_by_key((x: string) -> int { x.length() })}\n`;
  out = out + `${[3, 1, 2].reverse()} ${words.index_of("fig") ?? -9} ${words.includes("Äpfel")} ${[1, 2, 3].join("-")}\n`;
  let nested: int[][] = [[], [1], [1, 2]];
  nested[0].push(9);
  out = out + `${nested} ${nested.flat_map((x: int[]) -> int[] { x.clone() })}\n`;
  let filled: int[] = baml.Array.filled(33, 7);
  out = out + `${filled.length()} ${filled.reduce((acc: int, x: int) -> int { acc + x }, 0)}\n`;
  out
}
