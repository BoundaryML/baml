// The native back end's own end-to-end project: one function per behaviour
// the generated SDKs must show (sync, async, many at once, cancellation, a
// thrown class, a panic, a refused argument, unknown, unions, enums).

class Address {
  street string
  zip int
}

class Person {
  name string
  age int
  tags string[]
  address Address
  nick string?
}

enum Mood {
  Happy
  Sad
}

class MyError {
  code int
  message string
}

function echo_int(x: int) -> int {
  x
}

function birthday(p: Person) -> Person {
  Person { name: p.name, age: p.age + 1, tags: p.tags, address: p.address, nick: p.nick }
}

function nap(ms: int) -> int {
  baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
  ms
}

function throw_my_error(code: int) -> int throws MyError {
  throw MyError { code: code, message: "boom" }
}

function do_panic(message: string) -> int {
  baml.sys.panic(message)
}

function divide(a: int, b: int) -> int {
  a / b
}

function echo_unknown(x: unknown) -> unknown {
  x
}

function pick(x: int | string | Person) -> int | string | Person {
  x
}

function maybe_mood(m: Mood?) -> Mood? {
  m
}

function with_default(a: int, b: int = 10) -> int {
  a * 100 + b
}

function counts(words: string[]) -> map<string, int> {
  let out: map<string, int> = {};
  for (let w in words) {
    out[w] = w.length();
  }
  out
}

// A union through an alias: the library flattens it to int | string | bool.
type AB = int | string

function echo_alias_union(x: AB | bool) -> AB | bool {
  x
}

// The library orders a union's members its own way, per site; a library
// packed with the members reordered must still decode right.
function echo_lit(x: "red" | "green") -> "red" | "green" {
  x
}

// Only computes (never waits): async calls of it must still run off the
// event loop, and a timeout cannot stop it (it ends the wait, not the work).
function spin(n: int) -> int {
  let total = 0;
  for (let i = 0; i < n; i += 1) {
    total += 1;
  }
  total
}

// A class the v2 library changes, inside classes it does not change: their
// values (thrown, or through unknown) are read by name.
class Inner2 {
  n int
  s string
}

class Outer2 {
  inner Inner2
  mood Mood
  tag string
}

class Err2 {
  inner Inner2
  mood Mood
}

function make_outer() -> unknown {
  Outer2 { inner: Inner2 { n: 7, s: "seven" }, mood: Mood.Sad, tag: "t" }
}

function throw_outer(x: int) -> int throws Err2 {
  throw Err2 { inner: Inner2 { n: 1, s: "x" }, mood: Mood.Sad }
}

// A thrown class whose field the v2 library renames.
class Err3 {
  k int
  old_name string
}

function throw_err3(x: int) -> int throws Err3 {
  throw Err3 { k: 1, old_name: "x" }
}

// A class only `unknown` reaches, whose optional field the v2 library
// renames: an SDK instance of it is not sent to that library.
class OptRen {
  a int?
  b string
}

function make_optren() -> unknown {
  OptRen { a: 1, b: "x" }
}
