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

function nested_lambdas(n: int) -> int {
  let total = 0;
  borrow mut outer = (a: int) -> int throws never |mut total| {
    borrow mut inner = (b: int) -> int throws never |mut total| { total += a * b; total };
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
  let shared = 0;
  let l0 = 10;
  let l1 = 20;
  let l2 = 30;
  let r0 = ((d: int) -> int throws never |mut shared, mut l0| { shared += d; l0 += 1; shared * 1000 + l0 })(1);
  let r1 = ((d: int) -> int throws never |mut shared, mut l1| { shared += d; l1 += 1; shared * 1000 + l1 })(2);
  let r2 = ((d: int) -> int throws never |mut shared, mut l2| { shared += d; l2 += 1; shared * 1000 + l2 })(3);
  let r3 = ((d: int) -> int throws never |mut shared, mut l0| { shared += d; l0 += 1; shared * 1000 + l0 })(4);
  out = out + `${r0} ${r1} ${r2} ${r3}\n`;
  out = out + `${nested_lambdas(20)}\n`;
  borrow bound = r.run;
  out = out + `${bound(1)} ` + (`${bound(-1)}` catch (e) { E1 => e.msg, E2 => "e2" }) + "\n";
  out
}
