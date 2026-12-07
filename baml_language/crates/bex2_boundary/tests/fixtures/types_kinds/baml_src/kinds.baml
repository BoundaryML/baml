// Every kind `describe` writes (phase 1 track A, tests/types_e2e.rs).

/// A person.
class Person {
  name string
  age int
  nick string?
  tags string[]
}

class Secret {
  _token string
  label string
}

class Box<T> {
  value T
  others T[]
}

enum Mood {
  Happy
  Sad
  Meh
}

class Boom {
  code int
}

interface Shape {
  function area(self) -> int throws never
}

class Sq {
  s int,
  implements Shape {
    function area(self) -> int {
      self.s * self.s
    }
  }
}

class Counter {
  n int

  function zero() -> Counter {
    Counter { n: 0 }
  }

  function bump(self, by: int) -> int {
    self.n + by
  }
}

/// Scalars and literals.
function Scalars(a: int, b: float, c: bool, d: string, e: bigint, f: uint8array) -> null {
  null
}

function Literals(a: "x", b: 3, c: true, d: 5n, e: -7n) -> "x" | "y" | 3 {
  "x"
}

function Containers(a: int[], b: map<string, Person>, c: (int, string, bool), d: int[][]) -> map<string, int[]> {
  {}
}

function Optionals(a: int?, b: (int | string)? | bool, c: int | string | null) -> Person? {
  null
}

function Unions(a: int | string, b: Person | Mood | int) -> (int | string) | (bool | int) {
  1
}

function Classes(p: Person, s: Secret, m: Mood) -> Person {
  p
}

function Thrower(n: int) -> int throws Boom {
  throw Boom { code: n }
}

function ThrowsUnion(n: int) -> int throws Boom | string {
  if (n > 0) { throw Boom { code: n } }
  throw "no"
}

function Callback(f: (int, string) -> bool throws Boom, g: (Person) -> int, x: int) -> bool {
  f(x, "a")
}

function MakeAdder(n: int) -> (int) -> int throws never {
  (x: int) -> int { x + n }
}

function NestedFn(fs: ((int) -> int throws never)[]) -> int {
  0
}

function MakeFuture(n: int) -> baml.future.Future<int, never> {
  spawn { n + 1 }
}

function Handles(d: baml.time.Duration) -> baml.spawn.CancelToken {
  baml.spawn.CancelToken.new()
}

function HostValues(v: baml.host.Value) -> baml.host.Value[] {
  [v]
}

function Area(s: Shape) -> int {
  s.area()
}

function Echo(x: unknown) -> unknown {
  x
}

function EchoJson(j: json) -> json {
  j
}

function WithDefault(a: int, b: string = "hi") -> string {
  b
}

function Id<T>(x: T) -> T {
  x
}

function FirstOr<T>(xs: T[], d: T) -> T | null {
  d
}

function BoxIt(n: int) -> Box<int> {
  Box { value: n, others: [] }
}

function Unbox<T>(b: Box<T>) -> T {
  b.value
}

function SumList(xs: int[]) -> int {
  let total = 0;
  for (let x in xs) {
    total = total + x;
  }
  total
}

function SumMap(m: map<string, int>) -> int {
  let total = 0;
  for (let e in m) {
    total = total + e.1;
  }
  total
}

function Sleeper(ms: int) -> int {
  baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
  ms
}

function Llm(question: string) -> string {
  client: "openai/gpt-4o-mini"
  prompt: `
    Reply with one word. ${question}
  `
}
