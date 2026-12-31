class Person {
  name: string
  age: int
}

class MyError {
  code: int
  message: string
}

enum Mood {
  Happy
  Sad
}

function echo_int(x: int) -> int throws never { x }

function divide(a: int, b: int) -> int { a / b }

function index_of(xs: int[], i: int) -> int { xs[i] }

function value_at(m: map<string, int>, k: string) -> int { m[k] }

function nap(ms: int) -> int {
  baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
  ms
}

// ── callbacks ──

function apply(f: (int) -> int, x: int) -> int { f(x) }

function apply_str(f: (int) -> string, x: int) -> string { f(x) }

function apply_two(f: (int, string) -> string, x: int, s: string) -> string { f(x, s) }

function apply_person(f: (Person) -> Person, p: Person) -> Person { f(p) }

function apply_mood(f: (Mood) -> Mood, m: Mood) -> Mood { f(m) }

function apply_union(f: (int | string) -> int | string, x: int | string) -> int | string { f(x) }

function apply_lists(f: (int[]) -> map<string, int>, xs: int[]) -> map<string, int> { f(xs) }

function apply_opt(f: (int?) -> string?, x: int?) -> string? { f(x) }

function apply_void(f: (int) -> void, x: int) -> int {
  f(x);
  x
}

function apply_never(f: (int) -> int throws never, x: int) -> int { f(x) }

function call_many(f: (int) -> int, n: int) -> int {
  let i = 0;
  let s = 0;
  while (i < n) {
    s += f(i);
    i += 1;
  }
  s
}

function call_in_task(f: (int) -> int, x: int) -> int {
  let fut = spawn { f(x) };
  await fut
}

function call_later(f: (int) -> int, ms: int) -> int {
  let _t = spawn {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
    f(ms)
  };
  0
}

function nap_then_apply(f: (int) -> int, ms: int) -> int {
  baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
  f(ms)
}

function apply_then_nap(f: (int) -> int, ms: int) -> int {
  let v = f(ms);
  baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
  v
}

// A callback whose error type the closure decides (no `throws` clause).
function rethrow(f: (int) -> int, x: int) -> int { f(x) }

function call_typed(f: (int) -> int throws MyError, x: int) -> int throws MyError { f(x) }

function call_catch(f: (int) -> int throws MyError, x: int) -> string {
  let r = {
    let v = f(x);
    `ok ${v}`
  } catch (e) {
    MyError => `caught ${e.code}`,
  };
  r
}

function call_catch_host(f: (int) -> int throws baml.errors.HostCallable, x: int) -> string {
  let r = {
    let v = f(x);
    `ok ${v}`
  } catch (e) {
    _ => "caught " + e.class_name + ": " + e.message,
  };
  r
}

function pass_host_error(f: (int) -> int throws baml.errors.HostCallable, x: int) -> int throws baml.errors.HostCallable {
  f(x)
}

// ── function values ──

function make_adder(n: int) -> (int) -> int throws never {
  (x: int) -> int { x + n }
}

function make_greeter(greeting: string) -> (name: string, times: int) -> string throws never {
  (name: string, times: int) -> string {
    let out = "";
    for (let i = 0; i < times; i += 1) {
      out = out + greeting + " " + name + ";";
    }
    out
  }
}

function make_napper() -> (ms: int) -> int throws never {
  (ms: int) -> int {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
    ms
  }
}

// A function value sent back to a callback parameter.
function use_adder(f: (int) -> int throws never, x: int) -> int { f(x) }

// ── handles ──

function make_duration(ms: int) -> baml.time.Duration {
  baml.time.Duration.from_milliseconds(ms)
}

function nap_for(d: baml.time.Duration) -> string {
  baml.sys.sleep(d);
  "slept"
}

function duration_ms(d: baml.time.Duration) -> bigint { d.to_milliseconds() }

// Handles inside function types: a callback that gets and returns one, and
// a function value that takes and returns one.
function apply_duration(f: (baml.time.Duration, int) -> int, ms: int) -> int {
  f(baml.time.Duration.from_milliseconds(ms), ms + 1)
}

function make_duration_cb(f: (int) -> baml.time.Duration, ms: int) -> bigint {
  f(ms).to_milliseconds()
}

function make_stretcher() -> (d: baml.time.Duration, k: int) -> baml.time.Duration throws never {
  (d: baml.time.Duration, k: int) -> baml.time.Duration {
    d.add(baml.time.Duration.from_milliseconds(k))
  }
}

// A function value that holds a host function: BAML keeps the callback for
// as long as the host holds the value.
function make_holder(f: (int) -> int throws never) -> (x: int) -> int throws never {
  (x: int) -> int { f(x) }
}

// A function value that calls a host function returning handles `n` times.
function make_hasher_maker(f: (int) -> baml.hash.DefaultHasher throws never) -> (n: int) -> int throws never {
  (n: int) -> int {
    let i = 0;
    while (i < n) {
      let _h = f(i);
      i += 1;
    }
    n
  }
}

// A function value that hands one hasher to a host function `n` times
// (called after `make_hasher_sink` returned: a late callback).
function make_hasher_sink(f: (h: baml.hash.DefaultHasher) -> int throws never) -> (h: baml.hash.DefaultHasher, n: int) -> int throws never {
  (h: baml.hash.DefaultHasher, n: int) -> int {
    let i = 0;
    let total = 0;
    while (i < n) {
      total += f(h);
      i += 1;
    }
    total
  }
}

// `baml.hash.DefaultHasher` (a `rust class`): it crosses as a handle.
function make_hasher() -> baml.hash.DefaultHasher {
  baml.hash.DefaultHasher.new()
}

function hash_after(hasher: baml.hash.DefaultHasher, text: string) -> int {
  hasher.write(text.to_utf8());
  hasher.finish()
}

function same_hasher(hasher: baml.hash.DefaultHasher) -> baml.hash.DefaultHasher {
  hasher
}

// ── methods ──

class Counter {
  n: int

  function zero() -> Counter {
    Counter { n: 0 }
  }

  function bump(self, by: int) -> Counter {
    Counter { n: self.n + by }
  }

  function wait_and_read(self, ms: int) -> int {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
    self.n
  }

  function visit(self, f: (int) -> int) -> int {
    f(self.n)
  }
}

// ── host values ──

function echo_host_value(v: baml.host.Value) -> baml.host.Value { v }

function twice_host_value(v: baml.host.Value) -> baml.host.Value[] { [v, v] }

function host_value_through_callback(f: (baml.host.Value) -> baml.host.Value, v: baml.host.Value) -> baml.host.Value {
  f(v)
}

// ── unions ──

function pick_lists(x: string[] | int[]) -> string[] | int[] { x }

function pick_maps(x: map<string, int> | map<string, string>) -> map<string, int> | map<string, string> { x }

function pick_tuples(x: (int, string) | (string, int)) -> (int, string) | (string, int) { x }

function lists_cb(f: () -> string[] | int[]) -> string[] | int[] { f() }

class ListsBox {
  v: string[] | int[]
  m: map<string, int> | map<string, string>
}

function pick_box(b: ListsBox) -> ListsBox { b }

function pick_list_items(xs: (string[] | int[])[]) -> (string[] | int[])[] { xs }

function pass_empty_ints(f: (x: string[] | int[]) -> string) -> string {
  let xs: int[] = [];
  f(xs)
}

function pass_empty_int_map(f: (x: map<string, int> | map<string, string>) -> string) -> string {
  let m: map<string, int> = {};
  f(m)
}

function make_list_echo() -> (x: string[] | int[]) -> string[] | int[] throws never {
  (x: string[] | int[]) -> string[] | int[] { x }
}

// ── the collector ──

function collect() -> int {
  baml.sys.collect_garbage();
  0
}

function fail_unawaited(code: int) -> int {
  let _f = spawn {
    throw MyError { code: code, message: "lost" }
  };
  0
}

function nested_divide(f: (int) -> int, x: int) -> int { f(x) }

// A task the call spawned calls f while the call still runs, then g with
// f's answer after the call returned.
function spawn_then_return(f: (int) -> int, g: (int) -> int, x: int, ms: int) -> int {
  let _t = spawn {
    let v = f(x);
    g(v)
  };
  baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
  0
}

class HashBox {
  h: baml.hash.DefaultHasher
}

// A thrown value holding a handle.
function throw_hasher(text: string) -> int throws HashBox {
  let h = baml.hash.DefaultHasher.new();
  h.write(text.to_utf8());
  throw HashBox { h: h }
}

// ── errors let through a callback, at a site with another throws union ──

class ErrA {
  a: int
}

class ErrB {
  b: string
}

class ErrC {
  c: bool
}

function inner_ab(which: int) -> int throws ErrB | ErrA {
  match (which) {
    0 => throw ErrA { a: 11 },
    _ => throw ErrB { b: "bee" }
  }
}

function inner_num(which: int) -> int throws int | float {
  match (which) {
    0 => throw 7,
    _ => throw 2.5
  }
}

// The callback's union lists the members in the other order.
function outer_ab(cb: (int) -> int throws ErrA | ErrB, which: int) -> string {
  let r = {
    let v = cb(which);
    `ok ${v}`
  } catch (e) {
    ErrA => `ErrA ${e.a}`,
    ErrB => `ErrB ${e.b}`,
  };
  r
}

// One member only: the plain form.
function outer_a(cb: (int) -> int throws ErrA, which: int) -> string {
  let r = {
    let v = cb(which);
    `ok ${v}`
  } catch (e) {
    ErrA => `ErrA ${e.a}`,
  };
  r
}

// Another union, lacking ErrB.
function outer_ac(cb: (int) -> int throws ErrA | ErrC, which: int) -> string {
  let r = {
    let v = cb(which);
    `ok ${v}`
  } catch (e) {
    ErrA => `ErrA ${e.a}`,
    ErrC => `ErrC ${e.c}`,
  };
  r
}

function outer_num(cb: (int) -> int throws float | int, which: int) -> string {
  let r = {
    let v = cb(which);
    `ok ${v}`
  } catch (e) {
    float => `float ${e}`,
    int => `int ${e}`,
  };
  r
}

// A callback with no declared throws: the error is the caller's effect.
function outer_any(cb: (int) -> int, which: int) -> string {
  let r = {
    let v = cb(which);
    `ok ${v}`
  } catch (e) {
    ErrA => `ErrA ${e.a}`,
    ErrB => `ErrB ${e.b}`,
    int => `int ${e}`,
    float => `float ${e}`,
  };
  r
}

// A host-error callback: a forwarded BAML throw is outside its throws type.
function outer_host(cb: (int) -> int throws baml.errors.HostCallable, which: int) -> string {
  let r = {
    let v = cb(which);
    `ok ${v}`
  } catch (e) {
    _ => "caught " + e.class_name,
  };
  r
}

// These give the callbacks' unions a Rust type.
function mention_ab(x: ErrA | ErrB) -> int { 0 }
function mention_ac(x: ErrA | ErrC) -> int { 0 }
function mention_num(x: float | int) -> int { 0 }

class JsonHolder {
  j: json
  js: json[]
  jm: map<string, json>
  o: json?
}

function echo_json(x: json) -> json { x }

function echo_json_holder(h: JsonHolder) -> JsonHolder { h }

function json_via(f: (json) -> json, x: json) -> json { f(x) }

function json_kind(value: json) -> string {
  match (value) {
    let m: map<string, json> => "object",
    let arr: json[] => "array",
    let s: string => "string",
    _ => "other",
  }
}

function json_thrown(x: json) -> int throws json { throw x }

class GBox<T> {
  value: T
}

class GPair<A, B> {
  first: A
  second: B
}

class GStack<T> {
  items: T[]

  function top(self) -> T? {
    if (self.items.length() == 0) { null } else { self.items[self.items.length() - 1] }
  }

  function map_to<U>(self, f: (T) -> U) -> U[] {
    let out: U[] = [];
    for (let x in self.items) { out.push(f(x)); }
    out
  }
}

function g_identity<T>(x: T) -> T { x }

function g_first<T>(xs: T[]) -> T { xs[0] }

function g_none<T>() -> T? { null }

function g_wrap<T>(x: T) -> GBox<T> { GBox<T> { value: x } }

function g_unwrap<T>(b: GBox<T>) -> T { b.value }

function g_swap<A, B>(p: GPair<A, B>) -> GPair<B, A> { GPair<B, A> { first: p.second, second: p.first } }

function g_apply<T, U>(f: (T) -> U, x: T) -> U { f(x) }

function g_values<T>(m: map<string, T>) -> T[] {
  let out: T[] = [];
  for (let k in m.keys()) { out.push(m[k]); }
  out
}

function g_or<T>(x: T?, fallback: T) -> T { if (x == null) { fallback } else { x } }

function g_either<T>(x: T | string) -> T | string { x }

function g_slow<T>(x: T, ms: int) -> T {
  baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
  x
}

function g_throw<T>(x: T) -> int throws T { throw x }

// Cancels the token it is given (the one the call carries), then waits:
// the call is cancelled from BAML code.
function cancel_own(t: baml.spawn.CancelToken, ms: int) -> int {
  t.cancel();
  baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
  ms
}

function quick(x: int) -> int { x + 1 }

class GOpt<T> {
  v: T?
}

function g_opt_box<T>(b: GOpt<T>) -> GOpt<T> { b }

// Projections through an interface's associated type. Pinned by the bound
// (`Item = string`), the result is `string` everywhere. Unpinned, the
// library describes the template's result as erased; the SDK, which types
// it `unknown`, refuses the function at load rather than read an
// instance's typed result as a self-described one.
interface PSource {
  type Item
  function get(self) -> Self.Item throws never
}

class PText {
  text: string

  implements PSource {
    type Item = string

    function get(self) -> Self.Item {
      return self.text
    }
  }
}

function p_pinned<T extends PSource<Item = string>>(s: T) -> T.Item { s.get() }

function p_unpinned<T extends PSource>(s: T) -> T.Item { s.get() }

// ── a class with function-typed fields: each crosses as its handle ──

class Callbacks {
  label: string
  scale: (x: int) -> int throws never
  describe: ((x: int) -> string throws never)?
}

function make_callbacks(k: int, with_describe: bool) -> Callbacks {
  Callbacks {
    label: "times " + k.to_string(),
    scale: (x: int) -> int { x * k },
    describe: if (with_describe) { (x: int) -> string { "x=" + x.to_string() } } else { null },
  }
}

function use_callbacks(c: Callbacks, x: int) -> int {
  let f = c.scale;
  f(x)
}

// A standard-library class with a function-typed private field.
function csv_reader(text: string) -> baml.csv.Reader throws baml.csv.Error {
  baml.csv.reader(text)
}

// ── methods of interface implementations (bex2_boundary library_ifaces.baml) ──
interface Animal {
    function speak(self) -> string throws never;

    // A default method: the interface's body, run with `self` the
    // implementing class.
    function greet(self, name: string) -> string throws never {
        "hello " + name + ", " + self.speak()
    }
}

interface Robot {
    function speak(self) -> string throws never;
}

interface Into<T> {
    function into(self) -> T throws never;
}

// An own method and one interface give `speak`: BAML's `dog.speak()` is
// the own one, `dog.upcast<Animal>().speak()` the other.
class Dog {
    name: string,

    function speak(self) -> string {
        "own " + self.name
    }

    implements Animal {
        function speak(self) -> string {
            "woof " + self.name
        }
    }
}

// Two interfaces give `speak`: ambiguous in BAML, each reachable.
class Cyborg {
    id: int,

    implements Animal {
        function speak(self) -> string {
            "animal " + self.id.to_string()
        }

        function greet(self, name: string) -> string throws never {
            "cyborg greets " + name
        }
    }

    implements Robot {
        function speak(self) -> string {
            "beep " + self.id.to_string()
        }
    }
}

// One generic interface implemented twice on one class.
class Num {
    n: int,

    implements Into<string> {
        function into(self) -> string {
            "n=" + self.n.to_string()
        }
    }

    implements Into<int> {
        function into(self) -> int {
            self.n * 10
        }
    }
}

// A generic implementor.
class Crate<T> {
    item: T,

    implements Into<T> {
        function into(self) -> T {
            self.item
        }
    }

    implements Animal {
        function speak(self) -> string {
            "crate"
        }
    }
}

// Left out: an implementor that is not a class, and a narrower pattern.
implements Robot for int {
    function speak(self) -> string {
        "int " + self.to_string()
    }
}

implements Robot for Crate<int> {
    function speak(self) -> string {
        "crate of int " + self.item.to_string()
    }
}

function make_dog(name: string) -> Dog {
    Dog { name: name }
}

// A standard-library class: `read` from its `baml.io.Read` block, `write`
// the default of `baml.io.Write`.
function tcp_open(addr: string) -> baml.net.TcpStream {
    baml.net.TcpStream.connect(addr)
}

function make_cyborg(id: int) -> Cyborg {
    Cyborg { id: id }
}

function make_num(n: int) -> Num {
    Num { n: n }
}

function make_crate_int(item: int) -> Crate<int> {
    Crate { item: item }
}

function csv_reader_with(text: string, options: baml.csv.ReaderOptions) -> baml.csv.Reader throws baml.csv.Error {
    baml.csv.reader(text, options = options)
}
