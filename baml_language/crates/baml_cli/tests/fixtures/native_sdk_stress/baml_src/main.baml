// Stress project for the native back ends: names that collide with what the
// generated code uses and with host built-ins, primitive-only functions,
// standard-library and private-field classes, and every nesting of alias,
// optional and union. Each function returns its argument.

type AB = int | string
type ABN = int | string | null
type OAB = AB?
// A nullable union inside a union: the library lifts the null to the top.
type OU = (int | string)? | bool

class Holder {
  a: AB | bool
  b: ABN | bool
  c: (int | string)? | bool
  d: OAB[]
  e: map<string, ABN>
}

// A field named `constructor` breaks TypeScript classes on both back ends
// (a known limit of the TypeScript generator), so it is left out here.
class Named {
  toString: string?
  hasOwnProperty: int?
  valueOf: string
}

class Secret {
  name: string
  _token: string
}

enum Color {
  Red
  Green
}

// Unions, optionals and aliases, nested every way.
function u_alias(x: AB | bool) -> AB | bool { x }
function u_alias_null(x: ABN | bool) -> ABN | bool { x }
function u_opt_union(x: (int | string)? | bool) -> (int | string)? | bool { x }
function u_opt_alias(x: AB?) -> AB? { x }
function u_alias_of_opt(x: OAB | float) -> OAB | float { x }
function u_opt_outer(x: (AB | bool)?) -> (AB | bool)? { x }
function u_two_aliases(x: AB | ABN) -> AB | ABN { x }
function u_two_opts(x: int? | string?) -> int? | string? { x }
function u_list(x: (AB | bool)[]) -> (AB | bool)[] { x }
function u_map(x: map<string, ABN>) -> map<string, ABN> { x }
function u_holder(h: Holder) -> Holder { h }
function u_list_or_scalar(x: AB | AB[]) -> AB | AB[] { x }
function u_list_opt_union(x: ((int | string)? | bool)[]) -> ((int | string)? | bool)[] { x }
function u_alias_opt_union(x: OU | float) -> OU | float { x }
function u_tuples(x: (int, string) | (int, string, bool)) -> (int, string) | (int, string, bool) { x }
function u_lit(x: "red" | "green") -> "red" | "green" { x }
function u_one_lit(x: "only") -> "only" { x }
function u_enum_or_null(x: Color?) -> Color? { x }

// Results are fine, but the library refuses every argument of these.
function refused_lists(x: string[] | int[]) -> int { 1 }
function refused_maps(x: map<string, int> | map<string, string>) -> int { 1 }
function refused_tuples(x: (int, string) | (string, int)) -> int { 1 }
// The same unions reached from an argument through a class field, an
// optional, a wider union, a list and a map.
class HoldsLists {
  v: string[] | int[]
}
function refused_field(x: HoldsLists) -> int { 1 }
function refused_optional(x: (map<string, int> | map<string, string>)?) -> int { 1 }
function refused_wider(x: (int, int) | (string, string) | bool) -> int { 1 }
function refused_in_list(x: (string[] | int[])[]) -> int { 1 }
function refused_in_map(x: map<string, string[] | int[]>) -> int { 1 }
// The same unions given back: a host that names the member (tag 16) sends
// them, and the result shows the member it named.
function pick_lists(x: string[] | int[]) -> string[] | int[] { x }
function pick_maps(x: map<string, int> | map<string, string>) -> map<string, int> | map<string, string> { x }
function pick_tuples(x: (int, string) | (string, int)) -> (int, string) | (string, int) { x }
function pick_field(x: HoldsLists) -> HoldsLists { x }
function pick_in_list(x: (string[] | int[])[]) -> (string[] | int[])[] { x }
// Only returned: kept, since a result carries its member index.
function returns_lists(b: bool) -> string[] | int[] {
  if (b) { ["a"] } else { [1] }
}
function returns_maps(b: bool) -> map<string, int> | map<string, string> {
  if (b) { {"k": 1} } else { {"k": "v"} }
}
function returns_tuples(b: bool) -> (int, int) | (string, string) {
  if (b) { (1, 2) } else { ("a", "b") }
}

// Generic functions and methods: called through baml_lib_instantiate.
function generic_ident<T>(x: T) -> T { x }
class GBox<T> {
  value: T
  function get(self) -> T { self.value }
  function with_other<U>(self, other: U) -> GBox<U> { GBox<U> { value: other } }
  function make<V>(v: V) -> GBox<V> { GBox<V> { value: v } }
}
function gbox_of<T>(v: T) -> GBox<T> { GBox<T> { value: v } }
function gbox_value<T>(b: GBox<T>) -> T { b.value }
function generic_choose<T>(a: T, b: T) -> T { a }

// A recursive alias: unrolled once, `unknown` at its inner reference.
type Rec = int | Rec[]
function recursive(x: Rec) -> Rec { x }
// Union with an instance of a generic class: crosses by RealizedTyPb handle in Bridge3.
function gbox_or_int(x: GBox<int> | int) -> int { 1 }
// Left out natively: `json` flattens into a union with other members.
function json_or_secret(x: json | Secret) -> int { 1 }
function with_duration(d: baml.time.Duration) -> int { 1 }
function with_secret(s: Secret) -> string { s.name }
function make_secret(n: string) -> Secret { Secret { name: n, _token: "t" } }

// Names the generated code uses, or the host languages define.
function under(_c: int, _rt: int, _baml_c: int, _baml_rt: int, _baml_UNSET: int, _baml_extra: int) -> int { _c + _rt + _baml_c + _baml_rt + _baml_UNSET + _baml_extra }
function letters(w: int, b: int, p: int, v: int, r: int, e: int, n: int, q: int, o: int) -> int { w + b + p + v + r + e + n + q + o }
function defaults(x: int, toString: int = 1, constructor: int = 2, valueOf: int = 3) -> int { x * 1000 + toString * 100 + constructor * 10 + valueOf }
function builtins(list: int, str: string, type: bool, print: float) -> string { str }
function init_native(x: int) -> int { x }
function initNative(x: int) -> int { x }
function ensure(x: int) -> int { x }
function prepare(x: int) -> int { x }
function named(n: Named) -> Named { n }
function proto_keys(m: map<string, string>) -> map<string, string> { m }

// Primitives only.
function p_int(x: int) -> int { x }
function p_float(x: float) -> float { x }
function p_bool(x: bool) -> bool { x }
function p_string(x: string) -> string { x }
function p_bytes(x: uint8array) -> uint8array { x }
function p_bigint(x: bigint) -> bigint { x }
function p_null(x: null) -> null { x }
function p_unknown(x: unknown) -> unknown { x }

// Bigint literals: the library reads any bigint, the host checks the value.
function lit_big(x: 5n) -> bigint { x }
function lit_bigs(x: 1n | 2n) -> bigint { x }
function lit_bigs_or_string(x: 1n | 2n | string) -> string { "ok" }

// Runtime panics surface as today's back end reports them.
function panic_index(i: int) -> int {
  let a = [1, 2, 3];
  a[i]
}
function panic_map_key(k: string) -> int {
  let m = {"a": 1};
  m[k]
}
function panic_divide(d: int) -> int { 10 / d }
function panic_recurse(n: int) -> int { panic_recurse(n + 1) + 1 }
function panic_explicit(msg: string) -> int { baml.sys.panic(msg) }
