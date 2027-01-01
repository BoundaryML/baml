@baml.bridge.Export
class Person {
  name: string
  age: int
}

@baml.bridge.Export
class MyError {
  code: int
  message: string
}

@baml.bridge.Export
enum Mood {
  Happy
  Sad
}

@baml.bridge.Export
function echo_int(x: int) -> int throws never { x }

@baml.bridge.Export
function divide(a: int, b: int) -> int { a / b }

@baml.bridge.Export
function index_of(xs: int[], i: int) -> int { xs[i] }

@baml.bridge.Export
function value_at(m: map<string, int>, k: string) -> int { m[k] }

@baml.bridge.Export
function nap(ms: int) -> int {
  baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
  ms
}

// ── callbacks ──

@baml.bridge.Export
function apply(f: (int) -> int, x: int) -> int { f(x) }

@baml.bridge.Export
function apply_str(f: (int) -> string, x: int) -> string { f(x) }

@baml.bridge.Export
function apply_two(f: (int, string) -> string, x: int, s: string) -> string { f(x, s) }

@baml.bridge.Export
function apply_person(f: (Person) -> Person, p: Person) -> Person { f(p) }

@baml.bridge.Export
function apply_mood(f: (Mood) -> Mood, m: Mood) -> Mood { f(m) }

@baml.bridge.Export
function apply_union(f: (int | string) -> int | string, x: int | string) -> int | string { f(x) }

@baml.bridge.Export
function apply_lists(f: (int[]) -> map<string, int>, xs: int[]) -> map<string, int> { f(xs) }

@baml.bridge.Export
function apply_opt(f: (int?) -> string?, x: int?) -> string? { f(x) }

@baml.bridge.Export
function apply_void(f: (int) -> void, x: int) -> int {
  f(x);
  x
}

@baml.bridge.Export
function apply_never(f: (int) -> int throws never, x: int) -> int { f(x) }

@baml.bridge.Export
function call_many(f: (int) -> int, n: int) -> int {
  let i = 0;
  let s = 0;
  while (i < n) {
    s += f(i);
    i += 1;
  }
  s
}

@baml.bridge.Export
function call_in_task(f: (int) -> int, x: int) -> int {
  let fut = spawn { f(x) };
  await fut
}

@baml.bridge.Export
function call_later(f: (int) -> int, ms: int) -> int {
  let _t = spawn {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
    f(ms)
  };
  0
}

@baml.bridge.Export
function nap_then_apply(f: (int) -> int, ms: int) -> int {
  baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
  f(ms)
}

@baml.bridge.Export
function apply_then_nap(f: (int) -> int, ms: int) -> int {
  let v = f(ms);
  baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
  v
}

// A callback whose error type the closure decides (no `throws` clause).
@baml.bridge.Export
function rethrow(f: (int) -> int, x: int) -> int { f(x) }

@baml.bridge.Export
function call_typed(f: (int) -> int throws MyError, x: int) -> int throws MyError { f(x) }

@baml.bridge.Export
function call_catch(f: (int) -> int throws MyError, x: int) -> string {
  let r = {
    let v = f(x);
    `ok ${v}`
  } catch (e) {
    MyError => `caught ${e.code}`,
  };
  r
}

@baml.bridge.Export
function call_catch_host(f: (int) -> int throws baml.errors.HostCallable, x: int) -> string {
  let r = {
    let v = f(x);
    `ok ${v}`
  } catch (e) {
    _ => "caught " + e.class_name + ": " + e.message,
  };
  r
}

@baml.bridge.Export
function pass_host_error(f: (int) -> int throws baml.errors.HostCallable, x: int) -> int throws baml.errors.HostCallable {
  f(x)
}

// ── function values ──

@baml.bridge.Export
function make_adder(n: int) -> (int) -> int throws never {
  (x: int) -> int { x + n }
}

@baml.bridge.Export
function make_greeter(greeting: string) -> (name: string, times: int) -> string throws never {
  (name: string, times: int) -> string {
    let out = "";
    for (let i = 0; i < times; i += 1) {
      out = out + greeting + " " + name + ";";
    }
    out
  }
}

@baml.bridge.Export
function make_napper() -> (ms: int) -> int throws never {
  (ms: int) -> int {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
    ms
  }
}

// A function value sent back to a callback parameter.
@baml.bridge.Export
function use_adder(f: (int) -> int throws never, x: int) -> int { f(x) }

// ── handles ──

@baml.bridge.Export
function make_duration(ms: int) -> baml.time.Duration {
  baml.time.Duration.from_milliseconds(ms)
}

@baml.bridge.Export
function nap_for(d: baml.time.Duration) -> string {
  baml.sys.sleep(d);
  "slept"
}

@baml.bridge.Export
function duration_ms(d: baml.time.Duration) -> bigint { d.to_milliseconds() }

// Handles inside function types: a callback that gets and returns one, and
// a function value that takes and returns one.
@baml.bridge.Export
function apply_duration(f: (baml.time.Duration, int) -> int, ms: int) -> int {
  f(baml.time.Duration.from_milliseconds(ms), ms + 1)
}

@baml.bridge.Export
function make_duration_cb(f: (int) -> baml.time.Duration, ms: int) -> bigint {
  f(ms).to_milliseconds()
}

@baml.bridge.Export
function make_stretcher() -> (d: baml.time.Duration, k: int) -> baml.time.Duration throws never {
  (d: baml.time.Duration, k: int) -> baml.time.Duration {
    d.add(baml.time.Duration.from_milliseconds(k))
  }
}

// A function value that holds a host function: BAML keeps the callback for
// as long as the host holds the value.
@baml.bridge.Export
function make_holder(f: (int) -> int throws never) -> (x: int) -> int throws never {
  (x: int) -> int { f(x) }
}

// A function value that calls a host function returning handles `n` times.
@baml.bridge.Export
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
@baml.bridge.Export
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
@baml.bridge.Export
function make_hasher() -> baml.hash.DefaultHasher {
  baml.hash.DefaultHasher.new()
}

@baml.bridge.Export
function hash_after(hasher: baml.hash.DefaultHasher, text: string) -> int {
  hasher.write(text.to_utf8());
  hasher.finish()
}

@baml.bridge.Export
function same_hasher(hasher: baml.hash.DefaultHasher) -> baml.hash.DefaultHasher {
  hasher
}

// ── methods ──

@baml.bridge.Export
class Counter {
  n: int

  @baml.bridge.Export
  function zero() -> Counter {
    Counter { n: 0 }
  }

  @baml.bridge.Export
  function bump(self, by: int) -> Counter {
    Counter { n: self.n + by }
  }

  @baml.bridge.Export
  function wait_and_read(self, ms: int) -> int {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
    self.n
  }

  @baml.bridge.Export
  function visit(self, f: (int) -> int) -> int {
    f(self.n)
  }
}

// ── host values ──

@baml.bridge.Export
function echo_host_value(v: baml.host.Value) -> baml.host.Value { v }

@baml.bridge.Export
function twice_host_value(v: baml.host.Value) -> baml.host.Value[] { [v, v] }

@baml.bridge.Export
function host_value_through_callback(f: (baml.host.Value) -> baml.host.Value, v: baml.host.Value) -> baml.host.Value {
  f(v)
}

// ── unions ──

@baml.bridge.Export
function pick_lists(x: string[] | int[]) -> string[] | int[] { x }

@baml.bridge.Export
function pick_maps(x: map<string, int> | map<string, string>) -> map<string, int> | map<string, string> { x }

@baml.bridge.Export
function pick_tuples(x: (int, string) | (string, int)) -> (int, string) | (string, int) { x }

@baml.bridge.Export
function lists_cb(f: () -> string[] | int[]) -> string[] | int[] { f() }

@baml.bridge.Export
class ListsBox {
  v: string[] | int[]
  m: map<string, int> | map<string, string>
}

@baml.bridge.Export
function pick_box(b: ListsBox) -> ListsBox { b }

@baml.bridge.Export
function pick_list_items(xs: (string[] | int[])[]) -> (string[] | int[])[] { xs }

@baml.bridge.Export
function pass_empty_ints(f: (x: string[] | int[]) -> string) -> string {
  let xs: int[] = [];
  f(xs)
}

@baml.bridge.Export
function pass_empty_int_map(f: (x: map<string, int> | map<string, string>) -> string) -> string {
  let m: map<string, int> = {};
  f(m)
}

@baml.bridge.Export
function make_list_echo() -> (x: string[] | int[]) -> string[] | int[] throws never {
  (x: string[] | int[]) -> string[] | int[] { x }
}

// ── the collector ──

@baml.bridge.Export
function collect() -> int {
  baml.sys.collect_garbage();
  0
}

@baml.bridge.Export
function fail_unawaited(code: int) -> int {
  let _f = spawn {
    throw MyError { code: code, message: "lost" }
  };
  0
}

@baml.bridge.Export
function nested_divide(f: (int) -> int, x: int) -> int { f(x) }

// A task the call spawned calls f while the call still runs, then g with
// f's answer after the call returned.
@baml.bridge.Export
function spawn_then_return(f: (int) -> int, g: (int) -> int, x: int, ms: int) -> int {
  let _t = spawn {
    let v = f(x);
    g(v)
  };
  baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
  0
}

@baml.bridge.Export
class HashBox {
  h: baml.hash.DefaultHasher
}

// A thrown value holding a handle.
@baml.bridge.Export
function throw_hasher(text: string) -> int throws HashBox {
  let h = baml.hash.DefaultHasher.new();
  h.write(text.to_utf8());
  throw HashBox { h: h }
}

// ── errors let through a callback, at a site with another throws union ──

@baml.bridge.Export
class ErrA {
  a: int
}

@baml.bridge.Export
class ErrB {
  b: string
}

@baml.bridge.Export
class ErrC {
  c: bool
}

@baml.bridge.Export
function inner_ab(which: int) -> int throws ErrB | ErrA {
  match (which) {
    0 => throw ErrA { a: 11 },
    _ => throw ErrB { b: "bee" }
  }
}

@baml.bridge.Export
function inner_num(which: int) -> int throws int | float {
  match (which) {
    0 => throw 7,
    _ => throw 2.5
  }
}

// The callback's union lists the members in the other order.
@baml.bridge.Export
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
@baml.bridge.Export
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
@baml.bridge.Export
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

@baml.bridge.Export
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
@baml.bridge.Export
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
@baml.bridge.Export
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
@baml.bridge.Export
function mention_ab(x: ErrA | ErrB) -> int { 0 }
@baml.bridge.Export
function mention_ac(x: ErrA | ErrC) -> int { 0 }
@baml.bridge.Export
function mention_num(x: float | int) -> int { 0 }

@baml.bridge.Export
class JsonHolder {
  j: json
  js: json[]
  jm: map<string, json>
  o: json?
}

@baml.bridge.Export
function echo_json(x: json) -> json { x }

@baml.bridge.Export
function echo_json_holder(h: JsonHolder) -> JsonHolder { h }

@baml.bridge.Export
function json_via(f: (json) -> json, x: json) -> json { f(x) }

@baml.bridge.Export
function json_kind(value: json) -> string {
  match (value) {
    let m: map<string, json> => "object",
    let arr: json[] => "array",
    let s: string => "string",
    _ => "other",
  }
}

@baml.bridge.Export
function json_thrown(x: json) -> int throws json { throw x }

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
class GStack<T> {
  items: T[]

  @baml.bridge.Export
  function top(self) -> T? {
    if (self.items.length() == 0) { null } else { self.items[self.items.length() - 1] }
  }

  @baml.bridge.Export
  function map_to<U>(self, f: (T) -> U) -> U[] {
    let out: U[] = [];
    for (let x in self.items) { out.push(f(x)); }
    out
  }
}

@baml.bridge.Export
function g_identity<T>(x: T) -> T { x }

@baml.bridge.Export
function g_first<T>(xs: T[]) -> T { xs[0] }

@baml.bridge.Export
function g_none<T>() -> T? { null }

@baml.bridge.Export
function g_wrap<T>(x: T) -> GBox<T> { GBox<T> { value: x } }

@baml.bridge.Export
function g_unwrap<T>(b: GBox<T>) -> T { b.value }

@baml.bridge.Export
function g_swap<A, B>(p: GPair<A, B>) -> GPair<B, A> { GPair<B, A> { first: p.second, second: p.first } }

@baml.bridge.Export
function g_apply<T, U>(f: (T) -> U, x: T) -> U { f(x) }

@baml.bridge.Export
function g_values<T>(m: map<string, T>) -> T[] {
  let out: T[] = [];
  for (let k in m.keys()) { out.push(m[k]); }
  out
}

@baml.bridge.Export
function g_or<T>(x: T?, fallback: T) -> T { if (x == null) { fallback } else { x } }

@baml.bridge.Export
function g_either<T>(x: T | string) -> T | string { x }

@baml.bridge.Export
function g_slow<T>(x: T, ms: int) -> T {
  baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
  x
}

@baml.bridge.Export
function g_throw<T>(x: T) -> int throws T { throw x }

// Cancels the token it is given (the one the call carries), then waits:
// the call is cancelled from BAML code.
@baml.bridge.Export
function cancel_own(t: baml.spawn.CancelToken, ms: int) -> int {
  t.cancel();
  baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
  ms
}

@baml.bridge.Export
function quick(x: int) -> int { x + 1 }

@baml.bridge.Export
class GOpt<T> {
  v: T?
}

@baml.bridge.Export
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

@baml.bridge.Export
class PText {
  text: string

  implements PSource {
    type Item = string

    function get(self) -> Self.Item {
      return self.text
    }
  }
}

@baml.bridge.Export
function p_pinned<T extends PSource<Item = string>>(s: T) -> T.Item { s.get() }

@baml.bridge.Export
function p_unpinned<T extends PSource>(s: T) -> T.Item { s.get() }

// ── a class with function-typed fields: each crosses as its handle ──

@baml.bridge.Export
class Callbacks {
  label: string
  scale: (x: int) -> int throws never
  describe: ((x: int) -> string throws never)?
}

@baml.bridge.Export
function make_callbacks(k: int, with_describe: bool) -> Callbacks {
  Callbacks {
    label: "times " + k.to_string(),
    scale: (x: int) -> int { x * k },
    describe: if (with_describe) { (x: int) -> string { "x=" + x.to_string() } } else { null },
  }
}

@baml.bridge.Export
function use_callbacks(c: Callbacks, x: int) -> int {
  let f = c.scale;
  f(x)
}

// A standard-library class with a function-typed private field.
@baml.bridge.Export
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
@baml.bridge.Export
class Dog {
    name: string,

    @baml.bridge.Export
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
@baml.bridge.Export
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
@baml.bridge.Export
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
@baml.bridge.Export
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

@baml.bridge.Export
function make_dog(name: string) -> Dog {
    Dog { name: name }
}

// A standard-library class: `read` from its `baml.io.Read` block, `write`
// the default of `baml.io.Write`.
@baml.bridge.Export
function tcp_open(addr: string) -> baml.net.TcpStream {
    baml.net.TcpStream.connect(addr)
}

@baml.bridge.Export
function make_cyborg(id: int) -> Cyborg {
    Cyborg { id: id }
}

@baml.bridge.Export
function make_num(n: int) -> Num {
    Num { n: n }
}

@baml.bridge.Export
function make_crate_int(item: int) -> Crate<int> {
    Crate { item: item }
}

@baml.bridge.Export
function csv_reader_with(text: string, options: baml.csv.ReaderOptions) -> baml.csv.Reader throws baml.csv.Error {
    baml.csv.reader(text, options = options)
}
