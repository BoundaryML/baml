class E1 { msg: string }
class E2 { code: int }

interface Runner {
  function run(self, n: int) -> int throws E1 | E2
}

class R1 {
  base: int,
  implements Runner {
    function run(self, n: int) -> int throws E1 | E2 {
      if (n < 0) { throw E1 { msg: `neg ${n}` }; }
      if (n == 0) { throw E2 { code: self.base }; }
      if (n == 13) { baml.sys.panic("thirteen"); }
      if (n == 14) { let xs = [1]; return xs[n]; }
      if (n == 15) { return n / (n - 15); }
      n + self.base
    }
  }
}

function via_closure(f: (int) -> int throws E1 | E2, n: int) -> string {
  let r = f(n) catch (e) {
    E1 => { 0 - 1 }
    E2 => { if (e.code > 100) { throw e; } 0 - 2 }
  };
  `${r}`
}

function layered(r: Runner, n: int) -> string {
  let log = "";
  let out = {
    defer { log = log + "[d1]"; }
    let a = {
      defer { log = log + "[d2]"; }
      via_closure((x: int) -> int throws E1 | E2 { r.run(x) }, n)
    } catch (e) {
      E2 => `rethrown-${e.code}`
    };
    a
  } catch_all_panics (e) {
    baml.panics.UserPanic => "panic:" + e.message,
    baml.panics.IndexOutOfBounds => "oob",
    baml.panics.DivisionByZero => "div0",
    _ => "other-panic",
  };
  out + log
}

function finally_return(n: int) -> string {
  let log = "";
  let r = {
    defer { log = log + "D"; }
    if (n > 2) { "big" } else { "small" }
  };
  r + log
}

function throw_in_loop(xs: int[]) -> string {
  let out = "";
  for (let x in xs) {
    let v = {
      if (x % 2 == 0) { throw E2 { code: x }; }
      x
    } catch (e) {
      E2 => { if (e.code == 4) { continue; } if (e.code == 8) { break; } 0 - e.code }
    };
    out = out + `${v},`;
  }
  out
}

function counter_factory() -> ((int) -> int throws never)[] {
  let fs: ((int) -> int throws never)[] = [];
  let shared = 0;
  for (let i in [1, 2, 3]) {
    let local = i * 10;
    fs.push((d: int) -> int throws never { shared += d; local += 1; shared * 1000 + local });
  }
  fs
}

function nested_lambdas(n: int) -> int {
  let total = 0;
  let outer = (a: int) -> int throws never {
    let inner = (b: int) -> int throws never { total += a * b; total };
    inner(a) + inner(a + 1)
  };
  let i = 0;
  while (i < n) { outer(i); i += 1; }
  total
}

function exceptions_and_closures() -> string {
  let r = R1 { base: 7 };
  let big = R1 { base: 200 };
  let out = "";
  for (let n in [-3, 0, 5, 13, 14, 15]) {
    out = out + layered(r, n) + " | " + layered(big, n) + "\n";
  }
  out = out + finally_return(1) + finally_return(5) + "\n";
  out = out + throw_in_loop([1, 2, 3, 4, 5, 6, 7, 8, 9]) + "\n";
  let fs = counter_factory();
  out = out + `${fs[0](1)} ${fs[1](2)} ${fs[2](3)} ${fs[0](4)}\n`;
  out = out + `${nested_lambdas(20)}\n`;
  let bound = r.run;
  out = out + `${bound(1)} ` + (`${bound(-1)}` catch (e) { E1 => e.msg, E2 => "e2" }) + "\n";
  out
}
