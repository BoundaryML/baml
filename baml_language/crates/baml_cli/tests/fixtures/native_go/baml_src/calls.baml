// The Go native back end end to end: Go functions BAML calls back (host
// functions), BAML function values, methods, host values, deadlines, panics
// and failures nobody awaited. The Go tests are in ../go.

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
function echo_int(x: int) -> int {
  x
}

@baml.bridge.Export
function sleep_ms(ms: int) -> int {
  baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
  ms
}

// Computes without waiting: a deadline or a cancel cannot stop it.
@baml.bridge.Export
function spin(n: int) -> int {
  let i = 0;
  while (i < n) {
    i += 1;
  }
  i
}

@baml.bridge.Export
function divide(a: int, b: int) -> int {
  a / b
}

@baml.bridge.Export
function throw_my_error(code: int) -> int throws MyError {
  throw MyError { code: code, message: "thrown" }
}

@baml.bridge.Export
function apply(f: (int) -> int, x: int) -> int {
  f(x)
}

@baml.bridge.Export
function apply_twice(f: (int) -> int, x: int) -> int {
  f(f(x))
}

@baml.bridge.Export
function apply_person(f: (Person) -> Person, p: Person) -> string {
  f(p).name
}

@baml.bridge.Export
function apply_mood(f: (Mood) -> Mood, m: Mood) -> Mood {
  f(m)
}

@baml.bridge.Export
function apply_list(f: (int[]) -> int[], xs: int[]) -> int[] {
  f(xs)
}

@baml.bridge.Export
function apply_union(f: (int) -> string | int, x: int) -> string | int {
  f(x)
}

@baml.bridge.Export
function apply_void(f: (int) -> null, x: int) -> int {
  f(x);
  x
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

@baml.bridge.Export
function nap_then_apply(f: (int) -> int, ms: int) -> int {
  baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
  f(ms)
}

// BAML code catches what the callback throws (baml_go.Throw of MyError).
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
function call_propagate(f: (int) -> int throws MyError, x: int) -> int throws MyError {
  f(x)
}

// BAML code catches a Go error as baml.errors.HostCallable.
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

// A callback that throws one of two values or raises a Go error.
@baml.bridge.Export
class OtherError {
  code: int
}

@baml.bridge.Export
function pass_values_or_host(f: (k: int) -> int throws MyError | OtherError | baml.errors.HostCallable, k: int) -> int throws MyError | OtherError | baml.errors.HostCallable {
  f(k)
}

// A union Go spells as any (four members), inside a list.
@baml.bridge.Export
function count_wide(xs: (int[] | string[] | bool | float)[]) -> int {
  xs.length()
}

// A callback without a throws clause: a Go panic is catchable.
@baml.bridge.Export
function call_open(f: (int) -> int, x: int) -> string {
  let r = {
    let v = f(x);
    `ok ${v}`
  } catch (e) {
    _ => "caught",
  };
  r
}

@baml.bridge.Export
function make_adder(n: int) -> (x: int) -> int throws never {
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
function make_sleeper() -> (ms: int) -> int throws baml.errors.Io {
  (ms: int) -> int throws baml.errors.Io {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
    ms
  }
}

@baml.bridge.Export
function make_thrower() -> (code: int) -> int throws MyError {
  (code: int) -> int throws MyError {
    throw MyError { code: code, message: "from a function value" }
  }
}

// A function value that calls the Go function it captured.
@baml.bridge.Export
function wrap(f: (int) -> int throws never) -> (x: int) -> int throws never {
  (x: int) -> int { f(x) + 1 }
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

  @baml.bridge.Export
  function apply(self, f: (int) -> int) -> int {
    f(self.n)
  }
}

@baml.bridge.Export
function pick_lists(x: string[] | int[]) -> string[] | int[] {
  x
}

@baml.bridge.Export
function list_kind(x: string[] | int[]) -> string {
  match (x) {
    let s: string[] => "strings",
    let i: int[] => "ints",
  }
}

@baml.bridge.Export
function map_kind(x: map<string, int> | map<string, string>) -> string {
  match (x) {
    let i: map<string, int> => "ints",
    let s: map<string, string> => "strings",
  }
}

@baml.bridge.Export
function echo_host(v: baml.host.Value) -> baml.host.Value {
  v
}

@baml.bridge.Export
function twice_host(v: baml.host.Value) -> baml.host.Value[] {
  [v, v]
}

@baml.bridge.Export
function host_through(f: (baml.host.Value) -> baml.host.Value, v: baml.host.Value) -> baml.host.Value {
  f(v)
}

@baml.bridge.Export
function fail_unawaited(code: int) -> int {
  let _f = spawn {
    throw MyError { code: code, message: "lost" }
  };
  0
}

// Allocates enough to make the collector run (and forces a full major GC
// so promoted old-gen objects and watched futures are swept).
@baml.bridge.Export
function churn(n: int) -> int {
  let i = 0;
  let total = 0;
  while (i < n) {
    let xs = [i, i + 1, i + 2];
    total += xs.length();
    i += 1;
  }
  baml.sys.collect_garbage();
  total
}

// Re-entry: the callback calls back into BAML.
@baml.bridge.Export
function reenter(f: (int) -> int, depth: int) -> int {
  f(depth)
}

// Values that cross as handles: an opaque class of the standard library.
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

// Reads the token after a nap: the handle must stay valid while the call
// runs, even when Go lets it go meanwhile.
@baml.bridge.Export
function token_fired_later(t: baml.spawn.CancelToken, ms: int) -> bool {
  baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
  t.is_cancelled()
}

@baml.bridge.Export
function tokens(n: int) -> baml.spawn.CancelToken[] throws never {
  let out: baml.spawn.CancelToken[] = [];
  for (let i = 0; i < n; i += 1) {
    out.push(baml.spawn.CancelToken.new());
  }
  out
}

// Handles inside function types: an argument a callback receives (with a
// value after it), the result a callback returns, the argument and the
// result of a function value.
@baml.bridge.Export
function token_to_callback(f: (baml.spawn.CancelToken, int) -> int, t: baml.spawn.CancelToken, x: int) -> int {
  f(t, x)
}

@baml.bridge.Export
function token_from_callback(f: (int) -> baml.spawn.CancelToken, x: int) -> bool {
  f(x).is_cancelled()
}

@baml.bridge.Export
function make_token_reader() -> (t: baml.spawn.CancelToken, x: int) -> int throws never {
  (t: baml.spawn.CancelToken, x: int) -> int {
    if (t.is_cancelled()) {
      x + 1000
    } else {
      x
    }
  }
}

@baml.bridge.Export
function make_token_maker() -> (x: int) -> baml.spawn.CancelToken throws never {
  (x: int) -> baml.spawn.CancelToken {
    baml.spawn.CancelToken.new()
  }
}

// A callback result only the member form can name: an empty list under two
// list members.
@baml.bridge.Export
function lists_from_callback(f: (int) -> string[] | int[], x: int) -> int {
  let r = f(x);
  match (r) {
    let s: string[] => s.length(),
    let i: int[] => i.length(),
  }
}

// A function value whose argument only the member form can name.
@baml.bridge.Export
function make_lists_reader() -> (xs: string[] | int[]) -> int throws never {
  (xs: string[] | int[]) -> int {
    match (xs) {
      let s: string[] => s.length() + 100,
      let i: int[] => i.length() + 200,
    }
  }
}

// Empty containers sent to the host under two list or two map members: only
// the member form says which member they are.
@baml.bridge.Export
function lists_to_callback(f: (xs: string[] | int[]) -> int, which: int) -> int {
  if (which == 0) {
    let xs: string[] = [];
    f(xs)
  } else {
    let xs: int[] = [];
    f(xs)
  }
}

@baml.bridge.Export
function maps_to_callback(f: (m: map<string, int> | map<string, string>) -> int, which: int) -> int {
  if (which == 0) {
    let m: map<string, int> = {};
    f(m)
  } else {
    let m: map<string, string> = {};
    f(m)
  }
}

@baml.bridge.Export
function make_lists_maker() -> (which: int) -> string[] | int[] throws never {
  (which: int) -> string[] | int[] {
    if (which == 0) {
      let xs: string[] = [];
      xs
    } else {
      let xs: int[] = [];
      xs
    }
  }
}

// Lifetimes under load (review A of pull request 5873).

// A task left running calls f after a nap, reads the token f returns, and
// reports what it saw.
@baml.bridge.Export
function later_token(f: (ms: int) -> baml.spawn.CancelToken, report: (s: string) -> null, ms: int) -> int {
  let _t = spawn {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
    let r = {
      let t = f(ms);
      if (t.is_cancelled()) { "fired" } else { "live" }
    } catch (e) {
      _ => "caught",
    };
    report(r);
  };
  0
}

// Waits first, so it goes through baml_lib_call and holds a worker while it
// spins.
@baml.bridge.Export
function spin_wait(n: int) -> int {
  baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
  let i = 0;
  while (i < n) {
    i += 1;
  }
  i
}

// Computes, then returns handles (it never waits).
@baml.bridge.Export
function spin_tokens(n: int, k: int) -> baml.spawn.CancelToken[] throws never {
  let i = 0;
  while (i < n) {
    i += 1;
  }
  let out: baml.spawn.CancelToken[] = [];
  for (let j = 0; j < k; j += 1) {
    out.push(baml.spawn.CancelToken.new());
  }
  out
}

// Computes, then returns a function value.
@baml.bridge.Export
function spin_adder(n: int, a: int) -> (x: int) -> int throws never {
  let i = 0;
  while (i < n) {
    i += 1;
  }
  (x: int) -> int { x + a }
}

// A callback that returns a handle n times, then a check made while that
// callback is still registered (the closure is alive until this call ends).
@baml.bridge.Export
function tokens_from_callback(f: (i: int) -> baml.spawn.CancelToken, check: (n: int) -> int, n: int) -> int {
  let c = 0;
  for (let i = 0; i < n; i += 1) {
    if (f(i).is_cancelled()) {
      c += 1;
    }
  }
  check(c)
}

// A BAML error a callback gets from a nested call and returns is thrown on
// as the callback declares it: the nested function's union lists the
// members in another order, lacks one, or is not a union.
@baml.bridge.Export
class FwdA {
  code: int
}

@baml.bridge.Export
class FwdB {
  code: int
}

@baml.bridge.Export
class FwdC {
  v: int | string
}

@baml.bridge.Export
function fwd_inner(k: int) -> int throws FwdB | FwdA {
  if (k == 0) {
    throw FwdA { code: 1 };
  }
  throw FwdB { code: 2 };
}

@baml.bridge.Export
function fwd_outer(cb: (k: int) -> int throws FwdA | FwdB, k: int) -> string {
  let r = {
    let v = cb(k);
    `ok ${v}`
  } catch (e) {
    FwdA => `FwdA ${e.code}`,
    FwdB => `FwdB ${e.code}`,
  };
  r
}

@baml.bridge.Export
function fwd_inner_num(k: int) -> int throws int | float {
  if (k == 0) {
    throw 7;
  }
  throw 2.5;
}

@baml.bridge.Export
function fwd_outer_num(cb: (k: int) -> int throws float | int, k: int) -> string {
  let r = {
    let v = cb(k);
    `ok ${v}`
  } catch (e) {
    int => `int ${e}`,
    float => `float ${e}`,
  };
  r
}

@baml.bridge.Export
function fwd_outer_lacks(cb: (k: int) -> int throws FwdA | FwdC, k: int) -> string {
  let r = {
    let v = cb(k);
    `ok ${v}`
  } catch (e) {
    FwdA => `FwdA ${e.code}`,
    FwdC => "FwdC",
  };
  r
}

@baml.bridge.Export
function fwd_outer_one(cb: (k: int) -> int throws FwdA, k: int) -> string {
  let r = {
    let v = cb(k);
    `ok ${v}`
  } catch (e) {
    FwdA => `FwdA ${e.code}`,
  };
  r
}

@baml.bridge.Export
function fwd_inner_c(k: int) -> int throws FwdC {
  if (k == 0) {
    throw FwdC { v: 5 };
  }
  throw FwdC { v: "five" };
}

@baml.bridge.Export
function fwd_outer_c(cb: (k: int) -> int throws FwdC, k: int) -> string {
  let r = {
    let v = cb(k);
    `ok ${v}`
  } catch (e) {
    FwdC => `FwdC ${e.v}`,
  };
  r
}

// One BAML object is one reference on the host: every crossing of a token
// carries the same handle id while Go holds one.
@baml.bridge.Export
function same_token(t: baml.spawn.CancelToken) -> baml.spawn.CancelToken throws never {
  t
}

@baml.bridge.Export
function token_twice(t: baml.spawn.CancelToken) -> baml.spawn.CancelToken[] throws never {
  [t, t]
}
