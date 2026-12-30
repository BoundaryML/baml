// Function values inside other values: a class field, an optional field, a
// list element. The host calls them, and sends the value back with them.

class Scaler {
  factor: int
  scale: (x: int) -> int throws never
}

function make_scaler(f: int) -> Scaler throws never {
  Scaler { factor: f, scale: (x: int) -> int { x * f } }
}

/// Calls the scaler's function from BAML.
function apply_scaler(s: Scaler, x: int) -> int {
  let g = s.scale;
  g(x)
}

class MaybeFn {
  name: string
  f: ((x: int) -> int throws never)?
}

function make_maybe(with_fn: bool) -> MaybeFn throws never {
  if (with_fn) {
    MaybeFn { name: "with", f: (x: int) -> int { x + 1 } }
  } else {
    MaybeFn { name: "without", f: null }
  }
}

function run_maybe(m: MaybeFn, x: int) -> int {
  match (m.f) {
    null => -1,
    let g: (x: int) -> int throws never => g(x),
  }
}

function make_fns(n: int) -> ((x: int) -> int throws never)[] throws never {
  [(x: int) -> int { x + n }, (x: int) -> int { x * n }]
}

/// The sum of every function applied to `x`.
function apply_all(fs: ((x: int) -> int throws never)[], x: int) -> int {
  let total = 0;
  let i = 0;
  while (i < fs.length()) {
    let f = fs[i];
    total += f(x);
    i += 1;
  }
  total
}

/// A CSV reader with an `on_skip` callback (kept in its `_on_skip` field).
function reader_with_on_skip(src: string, on_skip: (error: baml.csv.Error) -> null throws never) -> baml.csv.Reader {
  baml.csv.reader(src, options = baml.csv.ReaderOptions { has_header: true, on_error: "skip", on_skip: on_skip })
}

/// The records left in `r` (a skipped one calls its `on_skip`).
function count_records(r: baml.csv.Reader) -> int {
  let n = 0;
  while (true) {
    match (r.next()) {
      let _rec: baml.csv.Record => { n += 1; },
      _ => { break; },
    }
  }
  n
}
