// Generic functions and generic classes called from Go through the native
// library (baml_lib_instantiate). The Go tests are in ../go/generics_test.go.

class GBox<T> {
  value: T
}

class GPair<A, B> {
  first: A
  second: B
}

class GShapes<T> {
  item: T
  items: T[]
  by_key: map<string, T>
  maybe: T?
  mixed: T | string
}

class GStack<T> {
  items: T[]

  function peek(self) -> T? {
    if (self.items.length() == 0) { null } else { self.items[self.items.length() - 1] }
  }

  function size(self) -> int {
    self.items.length()
  }

  function of<V>(x: V) -> GStack<V> {
    GStack<V> { items: [x] }
  }
}

function g_identity<T>(x: T) -> T {
  x
}

function g_first<T>(items: T[]) -> T? {
  if (items.length() > 0) { items[0] } else { null }
}

function g_values<T>(m: map<string, T>) -> T[] {
  m.values().collect()
}

function g_maybe<T>(x: T?) -> T? {
  x
}

function g_tag<T>(x: T | string) -> string {
  match (x) {
    let s: string => "string " + s,
    _ => "member",
  }
}

function g_wrap<T>(x: T) -> GBox<T> {
  GBox<T> { value: x }
}

function g_unwrap<T>(b: GBox<T>) -> T {
  b.value
}

function g_make_pair<A, B>(a: A, b: B) -> GPair<A, B> {
  GPair<A, B> { first: a, second: b }
}

function g_swap<A, B>(p: GPair<A, B>) -> GPair<B, A> {
  GPair<B, A> { first: p.second, second: p.first }
}

function g_shapes_items<T>(s: GShapes<T>) -> T[] {
  s.items
}

// The type parameter only in the result: Go names it at the call.
function g_none<T>() -> T? {
  null
}

// Waits, so it runs as an async call.
function g_slow<T>(x: T, ms: int) -> T {
  baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
  x
}

// Not generic, but its values are instances of a generic class.
function g_int_box() -> GBox<int> {
  GBox<int> { value: 7 }
}

function g_read_box(b: GBox<string>) -> string {
  b.value
}

// A Go function whose parameter and result types are type parameters.
function g_map<T, U>(xs: T[], f: (T) -> U) -> U[] {
  let out: U[] = [];
  for (let i = 0; i < xs.length(); i += 1) {
    out.push(f(xs[i]));
  }
  out
}

function g_apply_twice<T>(x: T, f: (T) -> T) -> T {
  f(f(x))
}

// The member a `T | string` holds, as the library reads it, with T a union
// (`int | bool`), an optional union or `unknown`. The Go tests are
// TestGenericUnionArm* in ../go/generics_test.go.
function g_tag_kind<T>(x: T | string) -> string {
  match (x) {
    let s: string => "string",
    let i: int => "int",
    let b: bool => "bool",
    _ => "other",
  }
}

// Its `T | string` argument back: the library's member numbers on the way out.
function g_tag_echo<T>(x: T | string) -> T | string {
  x
}

function g_int_or_bool(x: int | bool) -> int | bool {
  x
}
