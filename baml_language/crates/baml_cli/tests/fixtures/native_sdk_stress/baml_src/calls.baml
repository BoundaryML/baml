// Calls under load: many callbacks from many calls at once, deep re-entry,
// cancellation in the middle, and churn of function values and handles.

@baml.bridge.Export
function cs_call_many(f: (int) -> int, n: int) -> int {
  let i = 0;
  let s = 0;
  while (i < n) {
    s += f(i);
    i += 1;
  }
  s
}

// Each level calls the host, which calls this function again one level down.
@baml.bridge.Export
function cs_descend(f: (int) -> int, n: int) -> int {
  if (n == 0) {
    0
  } else {
    f(n) + 1
  }
}

@baml.bridge.Export
function cs_in_tasks(f: (int) -> int, n: int) -> int {
  let a = spawn { f(1) };
  let b = spawn { f(2) };
  let c = spawn { f(n) };
  (await a) + (await b) + (await c)
}

@baml.bridge.Export
function cs_adder(n: int) -> (int) -> int throws never {
  (x: int) -> int { x + n }
}

// A box: a function value BAML returns, holding the host function it calls
// (a handle the host owns; the host function is let go when it is released).
@baml.bridge.Export
function cs_box(f: (int) -> int throws never) -> (int) -> int throws never {
  (x: int) -> int { f(x) }
}

@baml.bridge.Export
function cs_unbox(b: (int) -> int throws never, x: int) -> int {
  b(x)
}

// A cancel token: a Rust-backed class, so a handle.
@baml.bridge.Export
function cs_token() -> baml.spawn.CancelToken throws never {
  baml.spawn.CancelToken.new()
}

@baml.bridge.Export
function cs_churn(n: int) -> int {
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
function cs_collect() -> int {
  baml.sys.collect_garbage();
  0
}

// Lifetimes under concurrency (the concurrency review's attacks).
@baml.bridge.Export
function cs_pass_host_error(f: (int) -> int throws baml.errors.HostCallable, x: int) -> int throws baml.errors.HostCallable {
  f(x)
}

@baml.bridge.Export
function cs_catch_pass(f: (int) -> int throws baml.errors.HostCallable, g: (baml.errors.HostCallable) -> int, x: int) -> int {
  let r = {
    f(x)
  } catch (e) {
    _ => g(e),
  };
  r
}

@baml.bridge.Export
function cs_hc_msg(e: baml.errors.HostCallable, x: int) -> string {
  e.message
}

// A callback that returns a handle (a cancel token).
@baml.bridge.Export
function cs_ret_token(f: (int) -> baml.spawn.CancelToken, x: int) -> int {
  let t = f(x);
  if (t.is_cancelled()) {
    0
  } else {
    x + 1
  }
}

@baml.bridge.Export
function cs_nap_loop(f: (int) -> int, n: int, ms: int) -> int {
  let i = 0;
  let s = 0;
  while (i < n) {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
    s += f(i);
    i += 1;
  }
  s
}

@baml.bridge.Export
function cs_late_many(f: (int) -> int, n: int, ms: int) -> int {
  let i = 0;
  while (i < n) {
    let k = i;
    let _t = spawn {
      baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
      f(k)
    };
    i += 1;
  }
  0
}

@baml.bridge.Export
function cs_fn_unknown(n: int) -> unknown {
  (x: int) -> int { x + n }
}

@baml.bridge.Export
function cs_future_unknown(n: int) -> unknown {
  let f = spawn { n + 1 };
  f
}

@baml.bridge.Export
function cs_give_fn(f: (unknown) -> int, n: int) -> int {
  f((x: int) -> int { x + n })
}

@baml.bridge.Export
class CsErr {
  code: int
}

@baml.bridge.Export
function cs_fail_unawaited(code: int) -> int {
  let _f = spawn {
    throw CsErr { code: code }
  };
  0
}

// A function kept in a function value and called across many calls: the
// handles its replies send must not pile up until the value is dropped.
@baml.bridge.Export
function cs_holder(f: (int) -> baml.spawn.CancelToken throws never) -> (int) -> int throws never {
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
function cs_holder_run(h: (int) -> int throws never, n: int) -> int {
  h(n)
}

@baml.bridge.Export
function cs_wait(ms: int) -> int {
  baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
  ms
}
