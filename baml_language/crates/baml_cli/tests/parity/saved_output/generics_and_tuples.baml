class Quad<A, B, C, D> {
  a: A,
  b: B,
  c: C,
  d: D,
}

interface Describe {
  function describe(self) -> string throws never
}

class Tagged<T> {
  value: T,
  tag: string,
  implements Describe {
    function describe(self) -> string { `${self.tag}=${reflect.Type.of_value(self.value)}` }
  }
}

function make<A, B, C, D>(a: A, b: B, c: C, d: D) -> Quad<A, B, C, D> {
  Quad { a: a, b: b, c: c, d: d }
}

function rotate<A, B, C, D>(q: Quad<A, B, C, D>) -> Quad<B, C, D, A> {
  Quad { a: q.b, b: q.c, c: q.d, d: q.a }
}

function type_names<A, B, C, D>(q: Quad<A, B, C, D>) -> string {
  `${reflect.Type.of<A>()}|${reflect.Type.of<B>()}|${reflect.Type.of<C>()}|${reflect.Type.of<D>()}|${reflect.Type.of_value(q)}`
}

function first_or<T>(xs: T[], d: T) -> T {
  if (xs.length() > 0) { xs[0] } else { d }
}

function apply_twice<T>(f: (T) -> T throws never, x: T) -> T {
  f(f(x))
}

function opt_params(a: int, b: int? = null, c: string = "c", d: float = 2.5) -> string {
  `${a}/${b ?? -1}/${c}/${d}`
}

function tuple_play(t: (int, string, (float, bool))) -> (bool, float, string, int) {
  (t.2.1, t.2.0, t.1, t.0)
}

function classify<T>(x: T) -> string {
  match (x) {
    int => "int",
    string => "string",
    Tagged<int> => "tagged-int",
    Tagged<string> => "tagged-string",
    _ => "other",
  }
}

function generics_and_tuples() -> string {
  let out = "";
  let q = make(1, "two", 3.0, [4]);
  let r = rotate(rotate(q));
  out = out + type_names(q) + "\n" + type_names(r) + "\n";
  out = out + `${r.a} ${r.b} ${r.c} ${r.d}\n`;
  out = out + `${first_or<int>([], 9)} ${first_or(["x"], "y")} ${apply_twice((s: string) -> string { s + s }, "ab")} ${apply_twice((n: int) -> int { n * 3 }, 7)}\n`;
  out = out + opt_params(1) + " " + opt_params(1, b = 2) + " " + opt_params(1, d = 0.5, c = "z") + "\n";
  let t = tuple_play((1, "s", (1.5, true)));
  out = out + `${t.0} ${t.1} ${t.2} ${t.3} ${t}\n`;
  let ds: Describe[] = [Tagged { value: 1, tag: "i" }, Tagged { value: "s", tag: "s" }, Tagged { value: [1.5], tag: "l" }];
  for (let d in ds) { out = out + d.describe() + ";"; }
  out = out + "\n";
  out = out + classify(1) + classify("s") + classify(Tagged { value: 1, tag: "" }) + classify(Tagged { value: "x", tag: "" }) + classify(Tagged { value: 1.5, tag: "" }) + "\n";
  out
}
