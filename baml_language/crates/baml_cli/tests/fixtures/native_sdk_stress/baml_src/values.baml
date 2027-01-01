// Values: the native back ends accept a value exactly when today's back end
// does, and give the same value back. Each function returns its argument.

@baml.bridge.Export
class C0 {
  a: int
}

// A `null` inside a union member refuses any other value.
@baml.bridge.Export
function mn_int(x: map<string, null> | int) -> map<string, null> | int { x }
@baml.bridge.Export
function ln_int(x: null[] | int) -> null[] | int { x }
@baml.bridge.Export
function tn_int(x: (null, int) | int) -> (null, int) | int { x }
@baml.bridge.Export
function mn_cls(x: map<string, null> | C0) -> map<string, null> | C0 { x }

// Elements inside a union member are checked as in a typed position.
@baml.bridge.Export
function u_truemap(x: map<string, true> | int) -> map<string, true> | int { x }
@baml.bridge.Export
function u_booltuple(x: (bool, int) | string) -> (bool, int) | string { x }
@baml.bridge.Export
function u_bigintlit(x: (1n | 2n)[] | string) -> (1n | 2n)[] | string { x }
@baml.bridge.Export
function u_intlist(x: int[] | string) -> int[] | string { x }

// A list or map with a tuple or class: the member the value fits.
@baml.bridge.Export
function lc(x: int[] | (C0, int)) -> int[] | (C0, int) { x }
@baml.bridge.Export
function mk_lc() -> int[] | (C0, int) { (C0 { a: 1 }, 2) }
@baml.bridge.Export
function st(x: string[] | (int, int)) -> string[] | (int, int) { x }
@baml.bridge.Export
function msc(x: map<string, string> | C0) -> map<string, string> | C0 { x }
@baml.bridge.Export
function mbc(x: map<string, bool> | C0) -> map<string, bool> | C0 { x }

// Integers and floats.
@baml.bridge.Export
function p_int_or_str(x: int | string) -> int | string { x }
@baml.bridge.Export
function p_int_or_float(x: int | float) -> int | float { x }
@baml.bridge.Export
function p_lits(x: 1 | 2 | "a") -> 1 | 2 | "a" { x }

// Containers in typed positions.
@baml.bridge.Export
function p_strlist(x: string[]) -> string[] { x }
@baml.bridge.Export
function p_tup2(x: (string, string)) -> (string, string) { x }
@baml.bridge.Export
function p_cls(x: C0) -> C0 { x }
@baml.bridge.Export
function p_cls_or_int(x: int | C0) -> int | C0 { x }
@baml.bridge.Export
function p_strmap(x: map<string, int>) -> map<string, int> { x }

// Through `unknown`.
@baml.bridge.Export
function kind(x: unknown) -> string {
  match (x) {
    let i: int => "int",
    let b: bigint => "bigint",
    let f: float => "float",
    _ => "other"
  }
}
@baml.bridge.Export
function big_unknown() -> unknown { 9007199254740993 }
@baml.bridge.Export
function bytes_unknown(x: uint8array) -> unknown { x }

// A class no typed signature reaches: it crosses only through `unknown`.
@baml.bridge.Export
class Lonely {
  q: int
}
@baml.bridge.Export
function make_lonely() -> unknown { Lonely { q: 3 } }

// A thrown enum names its enum.
@baml.bridge.Export
function throw_color(x: int) -> int throws Color { throw Color.Red }

// Unions cross flat (format 3): members depth first through aliases and
// optionals, null hoisted to one presence byte, duplicates dropped; a union
// left with one member is that type, with no member index.
type A1 = int | bool
type AN = int?
@baml.bridge.Export
function fu1(x: (int | bool)? | bool) -> (int | bool)? | bool { x }
@baml.bridge.Export
function fu2(x: A1 | bool) -> A1 | bool { x }
@baml.bridge.Export
function fu3(x: ((bool | null) | int) | bool) -> ((bool | null) | int) | bool { x }
@baml.bridge.Export
function fu4(x: AN | null) -> AN | null { x }
@baml.bridge.Export
function fu5(x: Color | Color.Red) -> Color | Color.Red { x }
@baml.bridge.Export
function fu6(x: (Color.Red | null) | Color) -> (Color.Red | null) | Color { x }
@baml.bridge.Export
class FlatHolder {
  a: (int | bool)? | bool
  b: A1 | bool
  c: Color | Color.Red
  d: ((Color.Red | null) | Color)[]
  e: map<string, AN | null>
}
@baml.bridge.Export
function fu_holder(x: FlatHolder) -> FlatHolder { x }
@baml.bridge.Export
function fu_throw(x: int) -> int throws (int | bool)? | bool { throw true }
@baml.bridge.Export
function fu_throw_enum(x: int) -> int throws Color | Color.Red { throw Color.Green }

// An enum variant as a type: the host checks the variant.
@baml.bridge.Export
function p_variant(x: Color.Red) -> Color.Red { x }
@baml.bridge.Export
function p_variants(x: Color.Red | int) -> Color.Red | int { x }
// A tuple takes the tuple member, a list the list member.
@baml.bridge.Export
function lt(x: int[] | (int, int)) -> int[] | (int, int) { x }

// A class whose BAML field name is not a Python attribute name.
@baml.bridge.Export
class Aliased {
  model_config: string
}
@baml.bridge.Export
function p_aliased(x: Aliased) -> Aliased { x }
// Enums: a member of another enum is not this enum.
@baml.bridge.Export
function p_color(x: Color) -> Color { x }
@baml.bridge.Export
function p_color_or_str(x: Color | string) -> Color | string { x }
@baml.bridge.Export
function p_color_map(x: map<Color, int>) -> map<Color, int> { x }

// A list of classes, for a setter that calls BAML while it is decoded.
@baml.bridge.Export
function c0_list(x: C0[]) -> C0[] { x }
// A list through `unknown`: the library matches it element by element (a
// deliberate difference: today's back end types the list from its contents).
@baml.bridge.Export
function len_unknown(x: unknown) -> int {
  match (x) {
    let l: unknown[] => l.length(),
    _ => -1
  }
}
