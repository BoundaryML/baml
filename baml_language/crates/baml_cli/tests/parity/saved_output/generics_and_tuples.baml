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

function make<A, B, C, D>(own a: A, own b: B, own c: C, own d: D) -> Quad<A, B, C, D> {
  Quad { a: own a, b: own b, c: own c, d: own d }
}

function rotate<A extends baml.Clone, B extends baml.Clone, C extends baml.Clone, D extends baml.Clone>(q: Quad<A, B, C, D>) -> Quad<B, C, D, A> {
  Quad { a: q.b.clone(), b: q.c.clone(), c: q.d.clone(), d: q.a.clone() }
}

function type_names<A, B, C, D>(q: Quad<A, B, C, D>) -> string {
  `${reflect.Type.of<A>()}|${reflect.Type.of<B>()}|${reflect.Type.of<C>()}|${reflect.Type.of<D>()}|${reflect.Type.of_value(q)}`
}

function first_or<T extends baml.Clone>(xs: T[], d: T) -> T {
  if (xs.length() > 0) { xs[0].clone() } else { d.clone() }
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
  for (borrow d in ds) { out = out + d.describe() + ";"; }
  out = out + "\n";
  out = out + classify(1) + classify("s") + classify(Tagged { value: 1, tag: "" }) + classify(Tagged { value: "x", tag: "" }) + classify(Tagged { value: 1.5, tag: "" }) + "\n";
  out
}
