// The native back end's own end-to-end project: one function per behaviour
// the generated SDKs must show (sync, async, many at once, cancellation, a
// thrown class, a panic, a refused argument, unknown, unions, enums).

@baml.bridge.Export
class Address {
  street: string
  zip: int
}

@baml.bridge.Export
class Person {
  name: string
  age: int
  tags: string[]
  address: Address
  nick: string?
}

@baml.bridge.Export
enum Mood {
  Happy
  Sad
}

@baml.bridge.Export
class MyError {
  code: int
  message: string
}

@baml.bridge.Export
function echo_int(x: int) -> int {
  x
}

@baml.bridge.Export
function birthday(p: Person) -> Person {
  Person { name: p.name, age: p.age + 1, tags: p.tags, address: p.address, nick: p.nick }
}

@baml.bridge.Export
function nap(ms: int) -> int {
  baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
  ms
}

@baml.bridge.Export
function throw_my_error(code: int) -> int throws MyError {
  throw MyError { code: code, message: "boom" }
}

@baml.bridge.Export
function do_panic(message: string) -> int {
  baml.sys.panic(message)
}

@baml.bridge.Export
function divide(a: int, b: int) -> int {
  a / b
}

@baml.bridge.Export
function echo_unknown(x: unknown) -> unknown {
  x
}

@baml.bridge.Export
function pick(x: int | string | Person) -> int | string | Person {
  x
}

@baml.bridge.Export
function maybe_mood(m: Mood?) -> Mood? {
  m
}

@baml.bridge.Export
function with_default(a: int, b: int = 10) -> int {
  a * 100 + b
}

@baml.bridge.Export
function counts(words: string[]) -> map<string, int> {
  let out: map<string, int> = {};
  for (let w in words) {
    out[w] = w.length();
  }
  out
}

// A union through an alias: the library flattens it to int | string | bool.
type AB = int | string

@baml.bridge.Export
function echo_alias_union(x: AB | bool) -> AB | bool {
  x
}

// The library orders a union's members its own way, per site; a library
// packed with the members reordered must still decode right.
@baml.bridge.Export
function echo_lit(x: "red" | "green") -> "red" | "green" {
  x
}

// Only computes (never waits): async calls of it must still run off the
// event loop, and a timeout cannot stop it (it ends the wait, not the work).
@baml.bridge.Export
function spin(n: int) -> int {
  let total = 0;
  for (let i = 0; i < n; i += 1) {
    total += 1;
  }
  total
}

// A class the v2 library changes, inside classes it does not change: their
// values (thrown, or through unknown) are read by name.
@baml.bridge.Export
class Inner2 {
  n: int
  s: string
}

@baml.bridge.Export
class Outer2 {
  inner: Inner2
  mood: Mood
  tag: string
}

@baml.bridge.Export
class Err2 {
  inner: Inner2
  mood: Mood
}

@baml.bridge.Export
function make_outer() -> unknown {
  Outer2 { inner: Inner2 { n: 7, s: "seven" }, mood: Mood.Sad, tag: "t" }
}

@baml.bridge.Export
function throw_outer(x: int) -> int throws Err2 {
  throw Err2 { inner: Inner2 { n: 1, s: "x" }, mood: Mood.Sad }
}

// A thrown class whose field the v2 library renames.
@baml.bridge.Export
class Err3 {
  k: int
  old_name: string
}

@baml.bridge.Export
function throw_err3(x: int) -> int throws Err3 {
  throw Err3 { k: 1, old_name: "x" }
}

// A class only `unknown` reaches, whose optional field the v2 library
// renames: an SDK instance of it is not sent to that library.
@baml.bridge.Export
class OptRen {
  a: int?
  b: string
}

@baml.bridge.Export
function make_optren() -> unknown {
  OptRen { a: 1, b: "x" }
}

// Thrown values under a union throws type name their member (tag 16).
@baml.bridge.Export
class ErrB {
  why: string
}

@baml.bridge.Export
function throw_union(k: int) -> int throws MyError | ErrB {
  if (k == 0) {
    throw MyError { code: 3, message: "a" }
  }
  throw ErrB { why: "b" }
}

@baml.bridge.Export
function throw_opt_union(k: int) -> int throws (int | string)? | bool {
  if (k == 0) {
    throw 7
  }
  if (k == 1) {
    throw "s"
  }
  if (k == 2) {
    throw null
  }
  throw true
}

@baml.bridge.Export
function throw_empty_list(k: int) -> int throws int[] | string[] {
  if (k == 0) {
    let xs: int[] = [];
    throw xs
  }
  let ys: string[] = [];
  throw ys
}

@baml.bridge.Export
function throw_nested(k: int) -> int throws (int | string)[] {
  throw [1, "a"]
}

// Two exports with one function type each way (a callback type and a
// function-value result type with a union of two maps): the library packed
// from the changed program (v2) leaves out the `_a` ones, so the SDK must
// read the function type from the `_b` site.
@baml.bridge.Export
function site_a_cb(f: (map<string, int> | map<string, string>) -> int) -> int {
  f({"k": 1})
}

@baml.bridge.Export
function site_b_cb(f: (map<string, int> | map<string, string>) -> int) -> int {
  f({"k": 2}) + f({"s": "v"})
}

@baml.bridge.Export
function site_a_fn() -> (bool) -> map<string, int> | map<string, string> throws never {
  (num: bool) -> map<string, int> | map<string, string> {
    if (num) { {"k": 1} } else { {"s": "v"} }
  }
}

@baml.bridge.Export
function site_b_fn() -> (bool) -> map<string, int> | map<string, string> throws never {
  (num: bool) -> map<string, int> | map<string, string> {
    if (num) { {"k": 2} } else { {"s": "w"} }
  }
}
