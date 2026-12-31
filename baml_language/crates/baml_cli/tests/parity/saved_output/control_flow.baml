class Boom {
  code: int,
}

function thrower(n: int) -> int throws Boom | string {
  if (n % 3 == 0) { throw Boom { code: n }; }
  if (n % 3 == 1) { throw `s${n}`; }
  n * 10
}

function nested(n: int) -> string {
  let log = "";
  let i = 0;
  while (i < n) {
    i += 1;
    if (i == 2) { continue; }
    let r = {
      let inner = {
        thrower(i) catch (e) {
          Boom => { if (e.code > 6) { throw e; } 0 - e.code }
        }
      } catch (e) {
        string => { if (i == 7) { break; } 1000 + i }
        Boom => 2000 + e.code
      };
      inner
    } catch (e) {
      _ => -1
    };
    log = log + `${i}:${r},`;
  }
  log
}

function defers(n: int) -> string {
  let log = "";
  {
    defer { log = log + "A;" }
    let i = 0;
    while (i < n) {
      defer { log = log + `d${i};` }
      i += 1;
      if (i == 2) { continue; }
      if (i == 4) { break; }
      log = log + `b${i};`;
    }
    defer { log = log + "B;" }
  }
  log
}

function early_in_loop(xs: int[]) -> int {
  for (let x in xs) {
    for (let y in xs) {
      if (x * y == 12) { return x * 100 + y; }
    }
  }
  -1
}

function make_closures(n: int) -> (() -> int throws never)[] {
  let out: (() -> int throws never)[] = [];
  let i = 0;
  while (i < n) {
    let j = i;
    out.push(() -> int { j * j + i });
    i += 1;
  }
  out
}

function counter() -> (() -> int throws never) {
  let c = 0;
  () -> int { c += 1; c }
}

function rec_even(n: int) -> bool { if (n == 0) { true } else { rec_odd(n - 1) } }
function rec_odd(n: int) -> bool { if (n == 0) { false } else { rec_even(n - 1) } }

function sum_to(n: int, acc: int) -> int {
  if (n == 0) { acc } else { sum_to(n - 1, acc + n) }
}

function many(a: int, b: int, c: int, d: int, e: int, f: int, g: int, h: int, i: int, j: int, k: int, l: int, m: string, n: float, o: bool, p: int?) -> string {
  `${a}${b}${c}${d}${e}${f}${g}${h}${i}${j}${k}${l}${m}${n}${o}${p ?? -1}`
}

function defaults(a: int, b: int = 5, c: string = "z") -> string {
  `${a}-${b}-${c}`
}

function control_flow() -> string {
  let out = nested(12) + "\n";
  out = out + defers(6) + "\n";
  out = out + `${early_in_loop([1, 2, 3, 4, 5, 6])}\n`;
  let cs = make_closures(5);
  for (let c in cs) { out = out + `${c()},`; }
  out = out + "\n";
  let ctr = counter();
  ctr(); ctr();
  out = out + `${ctr()} ${rec_even(1001)} ${rec_odd(1001)} ${sum_to(100000, 0)}\n`;
  out = out + many(1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, "m", 1.5, true, null) + "\n";
  out = out + defaults(1) + " " + defaults(1, b = 2) + " " + defaults(1, b = 2, c = "q") + " " + defaults(1, c = "w") + "\n";
  out
}
