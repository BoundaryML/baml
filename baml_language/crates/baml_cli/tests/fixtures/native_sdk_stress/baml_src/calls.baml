// Calls under load: many callbacks from many calls at once, deep re-entry,
// cancellation in the middle, and churn of function values and handles.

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
function cs_descend(f: (int) -> int, n: int) -> int {
  if (n == 0) {
    0
  } else {
    f(n) + 1
  }
}

function cs_in_tasks(f: (int) -> int, n: int) -> int {
  let a = spawn { f(1) };
  let b = spawn { f(2) };
  let c = spawn { f(n) };
  (await a) + (await b) + (await c)
}

function cs_adder(n: int) -> (int) -> int throws never {
  (x: int) -> int { x + n }
}

class CsBox {
  _f: (int) -> int throws never,
}

function cs_box(f: (int) -> int throws never) -> CsBox throws never {
  CsBox { _f: f }
}

function cs_unbox(b: CsBox, x: int) -> int {
  let g = b._f;
  g(x)
}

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

function cs_collect() -> int {
  baml.sys.collect_garbage();
  0
}

// Lifetimes under concurrency (the concurrency review's attacks).
function cs_pass_host_error(f: (int) -> int throws baml.errors.HostCallable, x: int) -> int throws baml.errors.HostCallable {
  f(x)
}

function cs_catch_pass(f: (int) -> int throws baml.errors.HostCallable, g: (baml.errors.HostCallable) -> int, x: int) -> int {
  let r = {
    f(x)
  } catch (e) {
    _ => g(e),
  };
  r
}

function cs_hc_msg(e: baml.errors.HostCallable, x: int) -> string {
  e.message
}

function cs_ret_box(f: (int) -> CsBox, x: int) -> int {
  let b = f(x);
  let g = b._f;
  g(x)
}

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

function cs_fn_unknown(n: int) -> unknown {
  (x: int) -> int { x + n }
}

function cs_future_unknown(n: int) -> unknown {
  let f = spawn { n + 1 };
  f
}

function cs_give_fn(f: (unknown) -> int, n: int) -> int {
  f((x: int) -> int { x + n })
}

class CsErr {
  code int
}

function cs_fail_unawaited(code: int) -> int {
  let _f = spawn {
    throw CsErr { code: code }
  };
  0
}
