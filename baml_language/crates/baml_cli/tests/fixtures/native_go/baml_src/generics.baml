// Generic functions and generic classes called from Go through the native
// library (baml_lib_instantiate). The Go tests are in ../go/generics_test.go.

@baml.bridge.Export
class GBox<T> {
  value: T
}

@baml.bridge.Export
class GPair<A, B> {
  first: A
  second: B
}

@baml.bridge.Export
class GShapes<T> {
  item: T
  items: T[]
  by_key: map<string, T>
  maybe: T?
  mixed: T | string
}

@baml.bridge.Export
class GStack<T> {
  items: T[]

  @baml.bridge.Export
  function peek(self) -> T? {
    if (self.items.length() == 0) { null } else { self.items[self.items.length() - 1] }
  }

  @baml.bridge.Export
  function size(self) -> int {
    self.items.length()
  }

  @baml.bridge.Export
  function of<V>(x: V) -> GStack<V> {
    GStack<V> { items: [x] }
  }
}

@baml.bridge.Export
function g_identity<T>(x: T) -> T {
  x
}

@baml.bridge.Export
function g_first<T>(items: T[]) -> T? {
  if (items.length() > 0) { items[0] } else { null }
}

@baml.bridge.Export
function g_values<T>(m: map<string, T>) -> T[] {
  m.values().collect()
}

@baml.bridge.Export
function g_maybe<T>(x: T?) -> T? {
  x
}

@baml.bridge.Export
function g_tag<T>(x: T | string) -> string {
  match (x) {
    let s: string => "string " + s,
    _ => "member",
  }
}

@baml.bridge.Export
function g_wrap<T>(x: T) -> GBox<T> {
  GBox<T> { value: x }
}

@baml.bridge.Export
function g_unwrap<T>(b: GBox<T>) -> T {
  b.value
}

@baml.bridge.Export
function g_make_pair<A, B>(a: A, b: B) -> GPair<A, B> {
  GPair<A, B> { first: a, second: b }
}

@baml.bridge.Export
function g_swap<A, B>(p: GPair<A, B>) -> GPair<B, A> {
  GPair<B, A> { first: p.second, second: p.first }
}

@baml.bridge.Export
function g_shapes_items<T>(s: GShapes<T>) -> T[] {
  s.items
}

// The type parameter only in the result: Go names it at the call.
@baml.bridge.Export
function g_none<T>() -> T? {
  null
}

// Waits, so it runs as an async call.
@baml.bridge.Export
function g_slow<T>(x: T, ms: int) -> T {
  baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
  x
}

// Not generic, but its values are instances of a generic class.
@baml.bridge.Export
function g_int_box() -> GBox<int> {
  GBox<int> { value: 7 }
}

@baml.bridge.Export
function g_read_box(b: GBox<string>) -> string {
  b.value
}

// A Go function whose parameter and result types are type parameters.
@baml.bridge.Export
function g_map<T, U>(xs: T[], f: (T) -> U) -> U[] {
  let out: U[] = [];
  for (let i = 0; i < xs.length(); i += 1) {
    out.push(f(xs[i]));
  }
  out
}

@baml.bridge.Export
function g_apply_twice<T>(x: T, f: (T) -> T) -> T {
  f(f(x))
}

// The member a `T | string` holds, as the library reads it, with T a union
// (`int | bool`), an optional union or `unknown`. The Go tests are
// TestGenericUnionArm* in ../go/generics_test.go.
@baml.bridge.Export
function g_tag_kind<T>(x: T | string) -> string {
  match (x) {
    let s: string => "string",
    let i: int => "int",
    let b: bool => "bool",
    _ => "other",
  }
}

// Its `T | string` argument back: the library's member numbers on the way out.
@baml.bridge.Export
function g_tag_echo<T>(x: T | string) -> T | string {
  x
}

@baml.bridge.Export
function g_int_or_bool(x: int | bool) -> int | bool {
  x
}
