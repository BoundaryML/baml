// Values: the native back ends accept a value exactly when today's back end
// does, and give the same value back. Each function returns its argument.

class C0 {
  a int
}

// A `null` inside a union member refuses any other value.
function mn_int(x: map<string, null> | int) -> map<string, null> | int { x }
function ln_int(x: null[] | int) -> null[] | int { x }
function tn_int(x: (null, int) | int) -> (null, int) | int { x }
function mn_cls(x: map<string, null> | C0) -> map<string, null> | C0 { x }

// Elements inside a union member are checked as in a typed position.
function u_truemap(x: map<string, true> | int) -> map<string, true> | int { x }
function u_booltuple(x: (bool, int) | string) -> (bool, int) | string { x }
function u_bigintlit(x: (1n | 2n)[] | string) -> (1n | 2n)[] | string { x }
function u_intlist(x: int[] | string) -> int[] | string { x }

// A list or map with a tuple or class: the member the value fits.
function lc(x: int[] | (C0, int)) -> int[] | (C0, int) { x }
function mk_lc() -> int[] | (C0, int) { (C0 { a: 1 }, 2) }
function st(x: string[] | (int, int)) -> string[] | (int, int) { x }
function msc(x: map<string, string> | C0) -> map<string, string> | C0 { x }
function mbc(x: map<string, bool> | C0) -> map<string, bool> | C0 { x }

// Integers and floats.
function p_int_or_str(x: int | string) -> int | string { x }
function p_int_or_float(x: int | float) -> int | float { x }
function p_lits(x: 1 | 2 | "a") -> 1 | 2 | "a" { x }

// Containers in typed positions.
function p_strlist(x: string[]) -> string[] { x }
function p_tup2(x: (string, string)) -> (string, string) { x }
function p_cls(x: C0) -> C0 { x }
function p_cls_or_int(x: int | C0) -> int | C0 { x }
function p_strmap(x: map<string, int>) -> map<string, int> { x }

// Through `unknown`.
function kind(x: unknown) -> string {
  match (x) {
    let i: int => "int",
    let b: bigint => "bigint",
    let f: float => "float",
    _ => "other"
  }
}
function big_unknown() -> unknown { 9007199254740993 }
function bytes_unknown(x: uint8array) -> unknown { x }

// A class no typed signature reaches: it crosses only through `unknown`.
class Lonely {
  q int
}
function make_lonely() -> unknown { Lonely { q: 3 } }

// A thrown enum names its enum.
function throw_color(x: int) -> int throws Color { throw Color.Red }
