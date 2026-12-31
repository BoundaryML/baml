function dna(n: int) -> string {
  own seed = 42;
  own out: string[] = [];
  for (own i = 0; i < n; i += 1) {
    seed = (seed * 3877 + 29573) % 139968;
    if (seed < 42000) { out.push("a"); }
    else if (seed < 70000) { out.push("c"); }
    else if (seed < 98000) { out.push("g"); }
    else { out.push("t"); }
  }
  out.join("")
}
function count(seq: string, k: int) -> map<string, int> {
  own counts: map<string, int> = {};
  own last = seq.length() - k;
  for (own i = 0; i <= last; i += 1) {
    own key = seq.slice(i, i + k);
    counts[key] = (counts.get(key) ?? 0) + 1;
  }
  counts
}
function main() -> int {
  own seq = dna(25000);
  own check = 0;
  for (own k in [1, 2, 3, 4, 6, 12, 18]) {
    own counts = count(seq, k);
    own most = 0;
    for (own v in counts.values()) {
      if (v > most) { most = v; }
    }
    check = check * 31 + counts.length() * 1000 + most;
    check = check % 1000000007;
  }
  own probe = count(seq, 3);
  check + (probe.get("ggt") ?? 0) + (count(seq, 6).get("ggtatt") ?? 0)
}
