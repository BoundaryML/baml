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
