class P {
  x: int,
  y: int,
  implements baml.ops.Equals {
    function eq(self, other: Self) -> bool throws never { self.x == other.x }
    function hash(self, state: baml.hash.Hasher) -> void throws never { self.x.hash(state); }
  }
  implements baml.ToString {
    function to_string(self) -> string throws never { `P<${self.x}|${self.y}>` }
  }
  implements baml.Clone {}
}

class Box<T> {
  item: T,
  items: T[],
  label: string?,
}

class Wrapper {
  inner: Box<Box<int>>,
  tags: map<string, float>,
}

function runtime_hooks() -> string {
  let out = "";
  let m: map<P, string> = {};
  let i = 0;
  while (i < 20) {
    m[P { x: i % 7, y: i }] = `v${i}`;
    i += 1;
  }
  out = out + `${m.length()} ${m.keys().collect()} ${m[P { x: 3, y: -1 }]}\n`;
  let ps = [P { x: 1, y: 2 }, P { x: 3, y: 4 }];
  out = out + ps.join(", ") + ` ${ps} ${P { x: 1, y: 9 } == P { x: 1, y: 0 }} ${ps.includes(P { x: 3, y: 0 })} ${ps.index_of(P { x: 3, y: 100 }) ?? -9}\n`;
  let w = Wrapper { inner: Box { item: Box { item: 1, items: [2, 3], label: null }, items: [], label: "l" }, tags: { "a": 1.5, "b": -0.0, "c": 1e21 } };
  let js = baml.json.stringify(w);
  out = out + js + "\n";
  let back = baml.json.to<Wrapper>(baml.json.parse(js));
  out = out + `${back.inner.item.items} ${back.tags} ${back.inner.label ?? "-"}\n`;
  let parsed = baml.json.to<Box<int>>(baml.json.parse("{\"item\": 5, \"items\": [1,2,3]}")) catch_all (e) { _ => Box { item: -1, items: [], label: "err" } };
  out = out + `${parsed.item} ${parsed.items} ${parsed.label ?? "-"}\n`;
  let bad = baml.json.to<Box<int>>(baml.json.parse("{\"item\": \"x\", \"items\": []}")) catch_all (e) { _ => Box { item: -1, items: [], label: "err" } };
  out = out + `${bad.label ?? "-"}\n`;
  let fl: float[] = baml.json.to<float[]>(baml.json.parse("[1, 1.0, 1e400, -0.0, 0.1, 123456789012345678901234567890]")) catch_all (e) { _ => [] };
  out = out + `${fl}\n`;
  let ints: int[] = baml.json.to<int[]>(baml.json.parse("[1, -9223372036854775808, 9223372036854775807]")) catch_all (e) { _ => [] };
  out = out + `${ints}\n`;
  let big = baml.json.to<int[]>(baml.json.parse("[9223372036854775808]")) catch_all (e) { _ => [-1] };
  out = out + `${big}\n`;
  out
}
