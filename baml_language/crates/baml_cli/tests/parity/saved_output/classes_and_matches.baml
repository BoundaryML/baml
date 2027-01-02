interface Shape {
  function area(self) -> float throws never
  function name(self) -> string throws never
}

class Sq {
  s: float,
  implements Shape {
    function area(self) -> float { self.s * self.s }
    function name(self) -> string { "sq" }
  }
}

class Circ {
  r: float,
  tag: string?,
  implements Shape {
    function area(self) -> float { 3.0 * self.r * self.r }
    function name(self) -> string { "circ:" + (self.tag ?? "none") }
  }
}

class Key {
  a: int,
  b: string,
  implements baml.ToString {
    function to_string(self) -> string throws never { `K(${self.a},${self.b})` }
  }
}

class Pair<A, B> {
  first: A,
  second: B,
}

class Node {
  val: int,
  kids: Node[],
}

enum Color {
  Red
  Green
  Blue
  Cyan
  Magenta
  Yellow
  Black
  White
}

function pick<T extends baml.Clone>(xs: T[], i: int, fallback: T) -> T {
  match (xs.at(i)) {
    null => fallback.clone(),
    borrow x => x.clone(),
  }
}

function swap<A, B>(own p: Pair<A, B>) -> Pair<B, A> {
  Pair { first: own p.second, second: own p.first }
}

function color_num(c: Color) -> int {
  match (c) {
    Color.Red => 1,
    Color.Green => 2,
    Color.Blue => 3,
    Color.Cyan => 5,
    Color.Magenta => 8,
    Color.Yellow => 13,
    _ => 0,
  }
}

function sparse(n: int) -> string {
  match (n) {
    0 => "zero",
    1 => "one",
    7 => "seven",
    100 => "hundred",
    1000000 => "million",
    -5 => "minus five",
    9223372036854775807 => "max",
    _ => "other",
  }
}

function dense(n: int) -> int {
  match (n) {
    0 => 10, 1 => 11, 2 => 12, 3 => 13, 4 => 14, 5 => 15, 6 => 16, 7 => 17,
    8 => 18, 9 => 19, 10 => 20, 11 => 21, 12 => 22, 13 => 23, 14 => 24, 15 => 25,
    _ => -1,
  }
}

function classify(v: int | string | float | bool | null | Sq | int[]) -> string {
  match (v) {
    null => "null",
    int => "int",
    string => "string",
    float => "float",
    bool => "bool",
    Sq => "sq",
    int[] => "list",
  }
}

function build(depth: int) -> Node {
  let kids: Node[] = [];
  if (depth > 0) {
    let i = 0;
    while (i < 3) { kids.push(build(depth - 1)); i += 1; }
  }
  Node { val: depth, kids: kids }
}

function total(n: Node) -> int {
  let t = n.val;
  for (borrow k in n.kids) { t += total(k); }
  t
}

function classes_and_matches() -> string {
  let out = "";
  let shapes: Shape[] = [Sq { s: 2.0 }, Circ { r: 1.5, tag: null }, Circ { r: 0.5, tag: "t" }];
  for (borrow s in shapes) {
    borrow f = s.name;
    out = out + `${s.name()}=${s.area()} ${f()};`;
  }
  out = out + "\n";
  let k1 = Key { a: 1, b: "x" };
  out = out + `${k1} ${string.from(k1)} ${[k1, Key { a: 2, b: "y" }]} ${baml.json.stringify(k1)}\n`;
  let p = Pair { first: 1, second: "two" };
  let q = swap(own p);
  out = out + `${q.first}${q.second} ${pick([1, 2, 3], 5, 9)} ${pick(["a"], 0, "z")} ${baml.json.stringify(swap(Pair { first: [1.5], second: { "k": null } }))}\n`;
  for (let c in [Color.Red, Color.Green, Color.Blue, Color.Cyan, Color.Magenta, Color.Yellow, Color.Black, Color.White]) {
    out = out + `${c}:${color_num(c)} `;
  }
  out = out + "\n";
  for (let n in [0, 1, 2, 7, 100, 1000000, -5, 9223372036854775807, -9223372036854775807 - 1, 15, 16, -1]) {
    out = out + `${sparse(n)}/${dense(n)} `;
  }
  out = out + "\n";
  let vs: (int | string | float | bool | null | Sq | int[])[] = [1, "s", 1.5, true, null, Sq { s: 1.0 }, [1]];
  for (borrow v in vs) { out = out + classify(v) + " "; }
  out = out + "\n";
  let tree = build(6);
  out = out + `${total(tree)} ${tree.kids.length()} ${tree.kids[2].kids[1].val}\n`;
  borrow maybe: Node? = tree.kids[0].kids[0];
  out = out + `${maybe?.kids[0].val ?? -1} ${maybe?.val ?? -1}\n`;
  let none: Node? = null;
  out = out + `${none?.val ?? -2} ${none?.kids.length() ?? -3}\n`;
  out
}
