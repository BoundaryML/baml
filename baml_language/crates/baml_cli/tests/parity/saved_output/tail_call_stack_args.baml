// Tail calls to a function that takes many more stack-passed arguments than
// its caller. V8's baseline compiler on arm64 aborts the process when it
// compiles such a `return_call` (`Check failed: is_int9(x)`); the wasm
// backend emits these as ordinary calls.

function wide(a0: string, a1: string, a2: string, a3: string, a4: string, a5: string, a6: string, a7: string, a8: string, a9: string, a10: string, a11: string, a12: string, a13: string, a14: string, a15: string, a16: string, a17: string, a18: string, a19: string) -> string {
  a0 + a19
}

function narrow(x: string) -> string {
  wide(x, x, x, x, x, x, x, x, x, x, x, x, x, x, x, x, x, x, x, x)
}

function widef(f0: float, f1: float, f2: float, f3: float, f4: float, f5: float, f6: float, f7: float, f8: float, f9: float, f10: float, f11: float, f12: float, f13: float, f14: float, f15: float, f16: float, f17: float, f18: float, f19: float, f20: float, f21: float, f22: float, f23: float, f24: float, f25: float, f26: float, f27: float, f28: float, f29: float, f30: float, f31: float, f32: float, f33: float, f34: float, f35: float, f36: float, f37: float, f38: float, f39: float) -> float {
  f0 + f39
}

function narrowf(y: float) -> float {
  widef(y + 0.0, y + 1.0, y + 2.0, y + 3.0, y + 4.0, y + 5.0, y + 6.0, y + 7.0, y + 8.0, y + 9.0, y + 10.0, y + 11.0, y + 12.0, y + 13.0, y + 14.0, y + 15.0, y + 16.0, y + 17.0, y + 18.0, y + 19.0, y + 20.0, y + 21.0, y + 22.0, y + 23.0, y + 24.0, y + 25.0, y + 26.0, y + 27.0, y + 28.0, y + 29.0, y + 30.0, y + 31.0, y + 32.0, y + 33.0, y + 34.0, y + 35.0, y + 36.0, y + 37.0, y + 38.0, y + 39.0)
}

function tail_call_stack_args() -> string {
  narrow("ab") + " " + narrowf(1.5).to_string() + " " + start(100000)
}

function count_down(n: int, a: string, b: string, c: string, d: string, e: string, f: string, g: string, h: string, i: string, j: string, k: string, l: string, m: string, o: string, p: string, q: string, r: string, s: string, t: string) -> string {
  if (n == 0) { a + t } else { count_down(n - 1, b, c, d, e, f, g, h, i, j, k, l, m, o, p, q, r, s, t, a) }
}

function start(n: int) -> string {
  count_down(n, "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "o", "p", "q", "r", "s", "t")
}
