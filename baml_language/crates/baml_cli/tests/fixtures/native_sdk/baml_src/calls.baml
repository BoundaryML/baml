// Calls beyond plain values: Python functions BAML calls back (host
// functions), BAML function values, values that cross as handles, methods,
// deadlines, failures nobody awaited.

function apply(f: (int) -> int, x: int) -> int {
  f(x)
}

function apply_person(f: (Person) -> Person, p: Person) -> string {
  f(p).name
}

function apply_never(f: (int) -> int throws never, x: int) -> int {
  f(x)
}

function call_many(f: (int) -> int, n: int) -> int {
  let i = 0;
  let s = 0;
  while (i < n) {
    s += f(i);
    i += 1;
  }
  s
}

// The callback runs in a task the call spawned.
function call_in_task(f: (int) -> int, x: int) -> int {
  let fut = spawn { f(x) };
  await fut
}

// The callback runs after the call has returned.
function call_later(f: (int) -> int, ms: int) -> int {
  let _t = spawn {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
    f(ms)
  };
  0
}

// BAML code catches what the callback throws (a BamlError of MyError).
function call_catch(f: (int) -> int throws MyError, x: int) -> string {
  let r = {
    let v = f(x);
    `ok ${v}`
  } catch (e) {
    MyError => `caught ${e.code}`,
  };
  r
}

function nap_then_apply(f: (int) -> int, ms: int) -> int {
  baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
  f(ms)
}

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

// A callback kept inside an object that crosses as a handle (a private
// field), and called by a later call.
class Holder {
  _f: (int) -> int throws never,
}

function make_holder(f: (int) -> int throws never) -> Holder throws never {
  Holder { _f: f }
}

function holder_run(h: Holder, x: int) -> int {
  let g = h._f;
  g(x)
}

function make_duration(ms: int) -> baml.time.Duration {
  baml.time.Duration.from_milliseconds(ms)
}

function nap_for(d: baml.time.Duration) -> string {
  baml.sys.sleep(d);
  "slept"
}

function new_token() -> baml.spawn.CancelToken throws never {
  baml.spawn.CancelToken.new()
}

function fire_token(t: baml.spawn.CancelToken) -> int throws never {
  t.cancel()
}

function token_fired(t: baml.spawn.CancelToken) -> bool throws never {
  t.is_cancelled()
}

// The token it was given: one BAML object is one reference on the host.
function same_token(t: baml.spawn.CancelToken) -> baml.spawn.CancelToken throws never {
  t
}

function tokens_twice(t: baml.spawn.CancelToken) -> baml.spawn.CancelToken[] throws never {
  [t, t]
}

class Counter {
  n int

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
}

function fail_unawaited(code: int) -> int {
  let _f = spawn {
    throw MyError { code: code, message: "lost" }
  };
  0
}

function collect() -> int {
  baml.sys.collect_garbage();
  0
}

// Allocates enough to make the collector run.
function churn(n: int) -> int {
  let i = 0;
  let total = 0;
  while (i < n) {
    let xs = [i, i + 1, i + 2];
    total += xs.length();
    i += 1;
  }
  total
}

function pick_lists(x: string[] | int[]) -> string[] | int[] {
  x
}

// BAML code catches a Python exception as baml.errors.HostCallable.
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

// Handles inside function types: a callback that takes one and returns one,
// and function values that take and return one.
function apply_dur(f: (baml.time.Duration, int) -> int, ms: int) -> int {
  f(baml.time.Duration.from_milliseconds(ms), 7) + f(baml.time.Duration.from_milliseconds(ms), 8)
}

function dur_from_callback(f: (int) -> baml.time.Duration, x: int) -> string {
  let d = f(x);
  let e = f(x + 1);
  baml.sys.sleep(d);
  baml.sys.sleep(e);
  "slept"
}

function make_dur_taker() -> (baml.time.Duration, int) -> int throws never {
  (d: baml.time.Duration, x: int) -> int { x + 1 }
}

function make_dur_maker() -> (int) -> baml.time.Duration throws never {
  (ms: int) -> baml.time.Duration { baml.time.Duration.from_milliseconds(ms) }
}

// A panic in BAML code the callback calls (a nested call) that the callback
// does not handle.
function apply_catch_all(f: (int) -> int, x: int) -> string {
  let r = {
    let v = f(x);
    `ok ${v}`
  } catch (e) {
    _ => "caught",
  };
  r
}

// What BAML code sees of a host error.
function host_error_fields(f: (int) -> int throws baml.errors.HostCallable, x: int) -> string {
  let r = {
    let v = f(x);
    `ok ${v}`
  } catch (e) {
    _ => {
      let tb = "none";
      if (e.traceback != null) { tb = "some"; }
      `${e.class_name}|${e.message}|${e.language}|${tb}`
    },
  };
  r
}

// Values at a union position that only the member tells apart (an empty
// list under two list members, an empty map under two map members): a
// callback's arguments and a function value's result.
function lists_to_callback(f: (string[] | int[], map<string, int> | map<string, string>) -> int) -> int {
  let xs: int[] = [];
  let m: map<string, string> = {};
  f(xs, m) + f(["a"], {"k": 1})
}

function make_lists_fn() -> (bool) -> string[] | int[] throws never {
  (empty: bool) -> string[] | int[] {
    let xs: int[] = [];
    if (empty) { xs } else { [1, 2] }
  }
}

function make_maps_fn() -> (bool) -> map<string, int> | map<string, string> throws never {
  (empty: bool) -> map<string, int> | map<string, string> {
    let m: map<string, string> = {};
    if (empty) { m } else { {"k": "v"} }
  }
}

// Thrown values at a union throws type (the library names the member).
function throw_err_or_str(k: int) -> int throws MyError | string {
  if (k == 0) { throw "zero" }
  throw MyError { code: k, message: "u" }
}

function throw_lists(empty: bool) -> int throws string[] | int[] {
  let xs: int[] = [];
  if (empty) { throw xs }
  throw ["a"]
}

function make_thrower() -> (bool) -> int throws string[] | int[] throws never {
  (empty: bool) -> int throws string[] | int[] {
    let xs: int[] = [];
    if (empty) { throw xs }
    throw [1, 2]
  }
}

// Handles inside function types: as a callback's argument (before another
// argument), as its result, as a function value's result and argument, in a
// tuple result; through unknown; thrown.
function cb_dur(f: (baml.time.Duration, int) -> int, ms: int) -> int {
  f(baml.time.Duration.from_milliseconds(ms), 42)
}

function cb_dur_back(f: (baml.time.Duration) -> baml.time.Duration, ms: int) -> string {
  let d = f(baml.time.Duration.from_milliseconds(ms));
  baml.sys.sleep(d);
  "slept"
}

function cb_dur_list(f: (baml.time.Duration[]) -> int, ms: int) -> int {
  f([baml.time.Duration.from_milliseconds(ms), baml.time.Duration.from_milliseconds(ms)])
}

function mk_dur_fn() -> (int) -> baml.time.Duration throws never {
  (ms: int) -> baml.time.Duration { baml.time.Duration.from_milliseconds(ms) }
}

function mk_dur_pair_fn() -> (int) -> (baml.time.Duration, int) throws never {
  (ms: int) -> (baml.time.Duration, int) { (baml.time.Duration.from_milliseconds(ms), 7) }
}

function mk_nap_fn() -> (baml.time.Duration, int) -> int throws never {
  (d: baml.time.Duration, n: int) -> int {
    baml.sys.sleep(d);
    n
  }
}

function dur_in_unknown(ms: int) -> unknown {
  baml.time.Duration.from_milliseconds(ms)
}

function nap_unknown(d: unknown) -> string {
  "got"
}

function throw_dur(ms: int) -> int throws baml.time.Duration {
  throw baml.time.Duration.from_milliseconds(ms)
}

function cb_map(f: (map<string, int>) -> map<string, int>, m: map<string, int>) -> int {
  f(m).length()
}

// Union positions the library writes as tag 16 (a member index, then the
// member's typed form): an empty list or map says which member it is only so.
type ListsU = string[] | int[]
type MapsU = map<string, string> | map<string, int>

function cb_union_empty(f: (ListsU, MapsU) -> int, full: bool) -> int {
  let xs: int[] = if (full) { [1, 2] } else { [] };
  let m: map<string, int> = if (full) { {"a": 1} } else { {} };
  f(xs, m)
}

function mk_union_list_fn() -> (bool) -> ListsU throws never {
  (full: bool) -> ListsU {
    let xs: int[] = if (full) { [1, 2] } else { [] };
    xs
  }
}

function mk_union_map_fn() -> (bool) -> MapsU throws never {
  (full: bool) -> MapsU {
    let m: map<string, int> = if (full) { {"a": 1} } else { {} };
    m
  }
}

// A call through a function value whose throws type is a union: the thrown
// value names its member (tag 16).
function mk_throw_union_fn() -> (int) -> int throws MyError | ErrB {
  (k: int) -> int throws MyError | ErrB {
    if (k == 0) {
      throw MyError { code: 4, message: "f" }
    }
    throw ErrB { why: "fv" }
  }
}

// A thrown value at a union throws type that holds a handle, from a call
// that computes without waiting (so it ends Threw even when given up).
function throw_dur_or_str(ms: int) -> int throws baml.time.Duration | string {
  throw baml.time.Duration.from_milliseconds(ms)
}

function cb_bigint(f: () -> bigint) -> bigint {
  f()
}

// A callback BAML keeps (in a private field) that returns a fresh handle
// each time it is called.
class DurKeeper {
  _f: (int) -> baml.time.Duration throws never,
}

function keep_dur_cb(f: (int) -> baml.time.Duration throws never) -> DurKeeper throws never {
  DurKeeper { _f: f }
}

function run_dur_keeper(k: DurKeeper, n: int) -> int {
  let g = k._f;
  let i = 0;
  while (i < n) {
    let _d = g(i);
    i += 1;
  }
  n
}
