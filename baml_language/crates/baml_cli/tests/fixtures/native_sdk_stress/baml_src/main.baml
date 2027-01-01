// Stress project for the native back ends: names that collide with what the
// generated code uses and with host built-ins, primitive-only functions,
// standard-library and private-field classes, and every nesting of alias,
// optional and union. Each function returns its argument.

type AB = int | string
type ABN = int | string | null
type OAB = AB?
// A nullable union inside a union: the library lifts the null to the top.
type OU = (int | string)? | bool

@baml.bridge.Export
class Holder {
  a: AB | bool
  b: ABN | bool
  c: (int | string)? | bool
  d: OAB[]
  e: map<string, ABN>
}

// A field named `constructor` breaks TypeScript classes on both back ends
// (a known limit of the TypeScript generator), so it is left out here.
@baml.bridge.Export
class Named {
  toString: string?
  hasOwnProperty: int?
  valueOf: string
}

@baml.bridge.Export
class Secret {
  name: string
  _token: string
}

@baml.bridge.Export
enum Color {
  Red
  Green
}

// Unions, optionals and aliases, nested every way.
@baml.bridge.Export
function u_alias(x: AB | bool) -> AB | bool { x }
@baml.bridge.Export
function u_alias_null(x: ABN | bool) -> ABN | bool { x }
@baml.bridge.Export
function u_opt_union(x: (int | string)? | bool) -> (int | string)? | bool { x }
@baml.bridge.Export
function u_opt_alias(x: AB?) -> AB? { x }
@baml.bridge.Export
function u_alias_of_opt(x: OAB | float) -> OAB | float { x }
@baml.bridge.Export
function u_opt_outer(x: (AB | bool)?) -> (AB | bool)? { x }
@baml.bridge.Export
function u_two_aliases(x: AB | ABN) -> AB | ABN { x }
@baml.bridge.Export
function u_two_opts(x: int? | string?) -> int? | string? { x }
@baml.bridge.Export
function u_list(x: (AB | bool)[]) -> (AB | bool)[] { x }
@baml.bridge.Export
function u_map(x: map<string, ABN>) -> map<string, ABN> { x }
@baml.bridge.Export
function u_holder(h: Holder) -> Holder { h }
@baml.bridge.Export
function u_list_or_scalar(x: AB | AB[]) -> AB | AB[] { x }
@baml.bridge.Export
function u_list_opt_union(x: ((int | string)? | bool)[]) -> ((int | string)? | bool)[] { x }
@baml.bridge.Export
function u_alias_opt_union(x: OU | float) -> OU | float { x }
@baml.bridge.Export
function u_tuples(x: (int, string) | (int, string, bool)) -> (int, string) | (int, string, bool) { x }
@baml.bridge.Export
function u_lit(x: "red" | "green") -> "red" | "green" { x }
@baml.bridge.Export
function u_one_lit(x: "only") -> "only" { x }
@baml.bridge.Export
function u_enum_or_null(x: Color?) -> Color? { x }

// Results are fine, but the library refuses every argument of these.
@baml.bridge.Export
function refused_lists(x: string[] | int[]) -> int { 1 }
@baml.bridge.Export
function refused_maps(x: map<string, int> | map<string, string>) -> int { 1 }
@baml.bridge.Export
function refused_tuples(x: (int, string) | (string, int)) -> int { 1 }
// The same unions reached from an argument through a class field, an
// optional, a wider union, a list and a map.
@baml.bridge.Export
class HoldsLists {
  v: string[] | int[]
}
@baml.bridge.Export
function refused_field(x: HoldsLists) -> int { 1 }
@baml.bridge.Export
function refused_optional(x: (map<string, int> | map<string, string>)?) -> int { 1 }
@baml.bridge.Export
function refused_wider(x: (int, int) | (string, string) | bool) -> int { 1 }
@baml.bridge.Export
function refused_in_list(x: (string[] | int[])[]) -> int { 1 }
@baml.bridge.Export
function refused_in_map(x: map<string, string[] | int[]>) -> int { 1 }
// The same unions given back: a host that names the member (tag 16) sends
// them, and the result shows the member it named.
@baml.bridge.Export
function pick_lists(x: string[] | int[]) -> string[] | int[] { x }
@baml.bridge.Export
function pick_maps(x: map<string, int> | map<string, string>) -> map<string, int> | map<string, string> { x }
@baml.bridge.Export
function pick_tuples(x: (int, string) | (string, int)) -> (int, string) | (string, int) { x }
@baml.bridge.Export
function pick_field(x: HoldsLists) -> HoldsLists { x }
@baml.bridge.Export
function pick_in_list(x: (string[] | int[])[]) -> (string[] | int[])[] { x }
// Only returned: kept, since a result carries its member index.
@baml.bridge.Export
function returns_lists(b: bool) -> string[] | int[] {
  if (b) { ["a"] } else { [1] }
}
@baml.bridge.Export
function returns_maps(b: bool) -> map<string, int> | map<string, string> {
  if (b) { {"k": 1} } else { {"k": "v"} }
}
@baml.bridge.Export
function returns_tuples(b: bool) -> (int, int) | (string, string) {
  if (b) { (1, 2) } else { ("a", "b") }
}

// Generic functions and methods: called through baml_lib_instantiate.
@baml.bridge.Export
function generic_ident<T>(x: T) -> T { x }
@baml.bridge.Export
class GBox<T> {
  value: T
  @baml.bridge.Export
  function get(self) -> T { self.value }
  @baml.bridge.Export
  function with_other<U>(self, other: U) -> GBox<U> { GBox<U> { value: other } }
  @baml.bridge.Export
  function make<V>(v: V) -> GBox<V> { GBox<V> { value: v } }
}
@baml.bridge.Export
function gbox_of<T>(v: T) -> GBox<T> { GBox<T> { value: v } }
@baml.bridge.Export
function gbox_value<T>(b: GBox<T>) -> T { b.value }
@baml.bridge.Export
function generic_choose<T>(a: T, b: T) -> T { a }

// A recursive alias: unrolled once, `unknown` at its inner reference.
type Rec = int | Rec[]
@baml.bridge.Export
function recursive(x: Rec) -> Rec { x }
// Union with an instance of a generic class: crosses by RealizedTy handle in Bridge3.
@baml.bridge.Export
function gbox_or_int(x: GBox<int> | int) -> int { 1 }
// Left out natively: `json` flattens into a union with other members.
@baml.bridge.Export
function json_or_secret(x: json | Secret) -> int { 1 }
@baml.bridge.Export
function with_duration(d: baml.time.Duration) -> int { 1 }
@baml.bridge.Export
function with_secret(s: Secret) -> string { s.name }
@baml.bridge.Export
function make_secret(n: string) -> Secret { Secret { name: n, _token: "t" } }

// Names the generated code uses, or the host languages define.
@baml.bridge.Export
function under(_c: int, _rt: int, _baml_c: int, _baml_rt: int, _baml_UNSET: int, _baml_extra: int) -> int { _c + _rt + _baml_c + _baml_rt + _baml_UNSET + _baml_extra }
@baml.bridge.Export
function letters(w: int, b: int, p: int, v: int, r: int, e: int, n: int, q: int, o: int) -> int { w + b + p + v + r + e + n + q + o }
@baml.bridge.Export
function defaults(x: int, toString: int = 1, constructor: int = 2, valueOf: int = 3) -> int { x * 1000 + toString * 100 + constructor * 10 + valueOf }
@baml.bridge.Export
function builtins(list: int, str: string, type: bool, print: float) -> string { str }
@baml.bridge.Export
function init_native(x: int) -> int { x }
@baml.bridge.Export
function initNative(x: int) -> int { x }
@baml.bridge.Export
function ensure(x: int) -> int { x }
@baml.bridge.Export
function prepare(x: int) -> int { x }
@baml.bridge.Export
function named(n: Named) -> Named { n }
@baml.bridge.Export
function proto_keys(m: map<string, string>) -> map<string, string> { m }

// Primitives only.
@baml.bridge.Export
function p_int(x: int) -> int { x }
@baml.bridge.Export
function p_float(x: float) -> float { x }
@baml.bridge.Export
function p_bool(x: bool) -> bool { x }
@baml.bridge.Export
function p_string(x: string) -> string { x }
@baml.bridge.Export
function p_bytes(x: uint8array) -> uint8array { x }
@baml.bridge.Export
function p_bigint(x: bigint) -> bigint { x }
@baml.bridge.Export
function p_null(x: null) -> null { x }
@baml.bridge.Export
function p_unknown(x: unknown) -> unknown { x }

// Bigint literals: the library reads any bigint, the host checks the value.
@baml.bridge.Export
function lit_big(x: 5n) -> bigint { x }
@baml.bridge.Export
function lit_bigs(x: 1n | 2n) -> bigint { x }
@baml.bridge.Export
function lit_bigs_or_string(x: 1n | 2n | string) -> string { "ok" }

// Runtime panics surface as today's back end reports them.
@baml.bridge.Export
function panic_index(i: int) -> int {
  let a = [1, 2, 3];
  a[i]
}
@baml.bridge.Export
function panic_map_key(k: string) -> int {
  let m = {"a": 1};
  m[k]
}
@baml.bridge.Export
function panic_divide(d: int) -> int { 10 / d }
@baml.bridge.Export
function panic_recurse(n: int) -> int { panic_recurse(n + 1) + 1 }
@baml.bridge.Export
function panic_explicit(msg: string) -> int { baml.sys.panic(msg) }
