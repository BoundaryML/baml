class Inner {
  label: string
  n: int
}

class Outer {
  name: string
  inner: Inner
  tags: string[]
}

class Boom {
  code: int
  why: string
}

function AddOne(x: int) -> int {
  x + 1
}

function Greet(name: string) -> string {
  "hello " + name
}

function MakeOuter(name: string, n: int) -> Outer {
  Outer { name: name, inner: Inner { label: "in", n: n }, tags: ["a", name] }
}

function EchoOuter(o: Outer) -> Outer {
  o
}

function SumList(xs: int[]) -> int {
  let total = 0;
  for (let x in xs) {
    total = total + x;
  }
  total
}

function Doubles(m: map<string, int>) -> map<string, int> {
  let out: map<string, int> = {};
  for (let k in m.keys()) {
    out[k] = m[k] * 2;
  }
  out
}

function MaybeLen(s: string?) -> int? {
  if (s == null) { null } else { s.length() }
}

function Pick(v: int | string) -> int | string {
  v
}

function Thrower(n: int) -> int throws Boom {
  throw Boom { code: n, why: "bad" }
}

function Panicker(n: int) -> int {
  let xs = [1, 2];
  n / 0
}

function Sleeper(ms: int) -> int {
  baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
  ms
}

function CallBack(f: (int) -> int, x: int) -> int {
  f(x) + 1
}
