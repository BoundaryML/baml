// Calls beyond plain values: Python functions BAML calls back (host
// functions), BAML function values, values that cross as handles, methods,
// deadlines, failures nobody awaited.

@baml.bridge.Export
function apply(f: (int) -> int, x: int) -> int {
  f(x)
}

@baml.bridge.Export
function apply_person(f: (Person) -> Person, p: Person) -> string {
  f(p).name
}

@baml.bridge.Export
function apply_never(f: (int) -> int throws never, x: int) -> int {
  f(x)
}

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

// The callback runs in a task the call spawned.
@baml.bridge.Export
function call_in_task(f: (int) -> int, x: int) -> int {
  let fut = spawn { f(x) };
  await fut
}

// The callback runs after the call has returned.
@baml.bridge.Export
function call_later(f: (int) -> int, ms: int) -> int {
  let _t = spawn {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
    f(ms)
  };
  0
}

// BAML code catches what the callback throws (a BamlError of MyError).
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
function nap_then_apply(f: (int) -> int, ms: int) -> int {
  baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
  f(ms)
}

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

// A callback kept inside a function value BAML returns (a handle), and
// called by a later call.
@baml.bridge.Export
function make_holder(f: (int) -> int throws never) -> (int) -> int throws never {
  (x: int) -> int { f(x) }
}

@baml.bridge.Export
function holder_run(h: (int) -> int throws never, x: int) -> int {
  h(x)
}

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
function new_token() -> baml.spawn.CancelToken throws never {
  baml.spawn.CancelToken.new()
}

@baml.bridge.Export
function fire_token(t: baml.spawn.CancelToken) -> int throws never {
  t.cancel()
}

@baml.bridge.Export
function token_fired(t: baml.spawn.CancelToken) -> bool throws never {
  t.is_cancelled()
}

// The token it was given: one BAML object is one reference on the host.
@baml.bridge.Export
function same_token(t: baml.spawn.CancelToken) -> baml.spawn.CancelToken throws never {
  t
}

@baml.bridge.Export
function tokens_twice(t: baml.spawn.CancelToken) -> baml.spawn.CancelToken[] throws never {
  [t, t]
}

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
}

@baml.bridge.Export
function fail_unawaited(code: int) -> int {
  let _f = spawn {
    throw MyError { code: code, message: "lost" }
  };
  0
}

@baml.bridge.Export
function collect() -> int {
  baml.sys.collect_garbage();
  0
}

// Allocates enough to make the collector run.
@baml.bridge.Export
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

@baml.bridge.Export
function pick_lists(x: string[] | int[]) -> string[] | int[] {
  x
}

// BAML code catches a Python exception as baml.errors.HostCallable.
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

// Handles inside function types: a callback that takes one and returns one,
// and function values that take and return one.
@baml.bridge.Export
function apply_dur(f: (baml.time.Duration, int) -> int, ms: int) -> int {
  f(baml.time.Duration.from_milliseconds(ms), 7) + f(baml.time.Duration.from_milliseconds(ms), 8)
}

@baml.bridge.Export
function dur_from_callback(f: (int) -> baml.time.Duration, x: int) -> string {
  let d = f(x);
  let e = f(x + 1);
  baml.sys.sleep(d);
  baml.sys.sleep(e);
  "slept"
}

@baml.bridge.Export
function make_dur_taker() -> (baml.time.Duration, int) -> int throws never {
  (d: baml.time.Duration, x: int) -> int { x + 1 }
}

@baml.bridge.Export
function make_dur_maker() -> (int) -> baml.time.Duration throws never {
  (ms: int) -> baml.time.Duration { baml.time.Duration.from_milliseconds(ms) }
}

// A panic in BAML code the callback calls (a nested call) that the callback
// does not handle.
@baml.bridge.Export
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
@baml.bridge.Export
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
@baml.bridge.Export
function lists_to_callback(f: (string[] | int[], map<string, int> | map<string, string>) -> int) -> int {
  let xs: int[] = [];
  let m: map<string, string> = {};
  f(xs, m) + f(["a"], {"k": 1})
}

@baml.bridge.Export
function make_lists_fn() -> (bool) -> string[] | int[] throws never {
  (empty: bool) -> string[] | int[] {
    let xs: int[] = [];
    if (empty) { xs } else { [1, 2] }
  }
}

@baml.bridge.Export
function make_maps_fn() -> (bool) -> map<string, int> | map<string, string> throws never {
  (empty: bool) -> map<string, int> | map<string, string> {
    let m: map<string, string> = {};
    if (empty) { m } else { {"k": "v"} }
  }
}

// Thrown values at a union throws type (the library names the member).
@baml.bridge.Export
function throw_err_or_str(k: int) -> int throws MyError | string {
  if (k == 0) { throw "zero" }
  throw MyError { code: k, message: "u" }
}

@baml.bridge.Export
function throw_lists(empty: bool) -> int throws string[] | int[] {
  let xs: int[] = [];
  if (empty) { throw xs }
  throw ["a"]
}

@baml.bridge.Export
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
@baml.bridge.Export
function cb_dur(f: (baml.time.Duration, int) -> int, ms: int) -> int {
  f(baml.time.Duration.from_milliseconds(ms), 42)
}

@baml.bridge.Export
function cb_dur_back(f: (baml.time.Duration) -> baml.time.Duration, ms: int) -> string {
  let d = f(baml.time.Duration.from_milliseconds(ms));
  baml.sys.sleep(d);
  "slept"
}

@baml.bridge.Export
function cb_dur_list(f: (baml.time.Duration[]) -> int, ms: int) -> int {
  f([baml.time.Duration.from_milliseconds(ms), baml.time.Duration.from_milliseconds(ms)])
}

@baml.bridge.Export
function mk_dur_fn() -> (int) -> baml.time.Duration throws never {
  (ms: int) -> baml.time.Duration { baml.time.Duration.from_milliseconds(ms) }
}

@baml.bridge.Export
function mk_dur_pair_fn() -> (int) -> (baml.time.Duration, int) throws never {
  (ms: int) -> (baml.time.Duration, int) { (baml.time.Duration.from_milliseconds(ms), 7) }
}

@baml.bridge.Export
function mk_nap_fn() -> (baml.time.Duration, int) -> int throws never {
  (d: baml.time.Duration, n: int) -> int {
    baml.sys.sleep(d);
    n
  }
}

@baml.bridge.Export
function dur_in_unknown(ms: int) -> unknown {
  baml.time.Duration.from_milliseconds(ms)
}

@baml.bridge.Export
function nap_unknown(d: unknown) -> string {
  "got"
}

@baml.bridge.Export
function throw_dur(ms: int) -> int throws baml.time.Duration {
  throw baml.time.Duration.from_milliseconds(ms)
}

@baml.bridge.Export
function cb_map(f: (map<string, int>) -> map<string, int>, m: map<string, int>) -> int {
  f(m).length()
}

// Union positions the library writes as tag 16 (a member index, then the
// member's typed form): an empty list or map says which member it is only so.
type ListsU = string[] | int[]
type MapsU = map<string, string> | map<string, int>

@baml.bridge.Export
function cb_union_empty(f: (ListsU, MapsU) -> int, full: bool) -> int {
  let xs: int[] = if (full) { [1, 2] } else { [] };
  let m: map<string, int> = if (full) { {"a": 1} } else { {} };
  f(xs, m)
}

@baml.bridge.Export
function mk_union_list_fn() -> (bool) -> ListsU throws never {
  (full: bool) -> ListsU {
    let xs: int[] = if (full) { [1, 2] } else { [] };
    xs
  }
}

@baml.bridge.Export
function mk_union_map_fn() -> (bool) -> MapsU throws never {
  (full: bool) -> MapsU {
    let m: map<string, int> = if (full) { {"a": 1} } else { {} };
    m
  }
}

// A call through a function value whose throws type is a union: the thrown
// value names its member (tag 16).
@baml.bridge.Export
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
@baml.bridge.Export
function throw_dur_or_str(ms: int) -> int throws baml.time.Duration | string {
  throw baml.time.Duration.from_milliseconds(ms)
}

@baml.bridge.Export
function cb_bigint(f: () -> bigint) -> bigint {
  f()
}

// A callback BAML keeps (in a function value) that returns a fresh handle
// (a cancel token) each time it is called.
@baml.bridge.Export
function keep_dur_cb(f: (int) -> baml.spawn.CancelToken throws never) -> (int) -> int throws never {
  (n: int) -> int {
    let i = 0;
    while (i < n) {
      let _t = f(i);
      i += 1;
    }
    n
  }
}

@baml.bridge.Export
function run_dur_keeper(k: (int) -> int throws never, n: int) -> int {
  k(n)
}
