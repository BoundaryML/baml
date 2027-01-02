//! Equality of values that carry their type arguments, however each type was
//! spelled. `is` checks and `baml.reflect` compare types too, so this program must
//! not use them: a wasm build has to link the comparison for equality alone.

use crate::{Program, argv, json, prints};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
class Box<T> { value: T }
function mk<T>(own value: T) -> Box<T> { Box<T> { value: own value } }

function union_order(a: int, b: int) -> bool { mk<int | string>(a) == mk<string | int>(b) }
function same_type(a: int, b: int) -> bool { mk<int | string>(a) == mk<int | string>(b) }

class Tag<T> { n: int }
enum Color { Red, Green }
type Rec = int | Rec[]
type Rec2 = int | Rec2[]
function tag<T>(n: int) -> Tag<T> { Tag<T> { n: n } }
function with_literal(n: int) -> bool { tag<int | 1>(n) == tag<int>(1) }
function all_variants(n: int) -> bool { tag<Color.Red | Color.Green>(n) == tag<Color>(1) }
function both_bools(n: int) -> bool { tag<true | false>(n) == tag<bool>(1) }
function with_unknown(n: int) -> bool { tag<unknown | int>(n) == tag<unknown>(1) }
function with_never(n: int) -> bool { tag<int | never>(n) == tag<int>(1) }
function parameter_name(n: int) -> bool { tag<(x: int) -> int throws never>(n) == tag<(y: int) -> int throws never>(1) }
function recursive(n: int) -> bool { tag<Rec>(n) == tag<Rec2>(1) }
function in_list(n: int) -> bool { [tag<int | string>(n)] == [tag<string | int>(1)] }
function function_values(n: int) -> bool { let f: unknown = tag<int | string>; let g: unknown = tag<string | int>; f == g }
function key_count(n: int) -> int {
    let m: map<Tag<int | string>, int> = {};
    m.set(tag<int | string>(n), 1);
    m.set(tag<string | int>(1), 2);
    m.length()
}
function optional(n: int) -> bool { tag<int?>(n) == tag<null | int>(1) }
function grouped(n: int) -> bool { tag<int | (string | bool)>(n) == tag<(int | string) | bool>(1) }
function mixed_numbers(n: int) -> bool { let a: unknown = n; let b: unknown = 1.0; a == b }

interface Shape { function area(self) -> int throws never; }
class Sq {
    s: int,
    implements Shape { function area(self) -> int throws never { self.s } }
}
function check(a: unknown, b: unknown) -> string {
    let m: map<unknown, int> = {};
    m[a] = 1;
    m[b] = 2;
    `${a == b} ${m.length()}`
}
function nested_union_order() -> string { check(tag<(int | string)[]>(1), tag<(string | int)[]>(1)) }
function class_in_its_interface() -> string { check(tag<Sq | Shape>(1), tag<Shape>(1)) }
function alias_and_body() -> string { check(tag<Rec>(1), tag<int | Rec[]>(1)) }
function alias_and_alias() -> string { check(tag<Rec>(1), tag<Rec2>(1)) }
function different() -> string { check(tag<int>(1), tag<string>(1)) }
function different_unions() -> string { check(tag<int | string>(1), tag<int | bool>(1)) }
function different_functions() -> string { check(tag<int | string>, tag<int | bool>) }
"#,
    rows: &[
        json!("union_order", r#"{"a":1,"b":1}"#, prints("true")),
        json!("union_order", r#"{"a":1,"b":2}"#, prints("false")),
        json!("same_type", r#"{"a":1,"b":1}"#, prints("true")),
        json!("with_literal", r#"{"n":1}"#, prints("true")),
        json!("all_variants", r#"{"n":1}"#, prints("true")),
        json!("both_bools", r#"{"n":1}"#, prints("true")),
        json!("with_unknown", r#"{"n":1}"#, prints("true")),
        json!("with_never", r#"{"n":1}"#, prints("true")),
        json!("parameter_name", r#"{"n":1}"#, prints("true")),
        json!("recursive", r#"{"n":1}"#, prints("true")),
        json!("in_list", r#"{"n":1}"#, prints("true")),
        json!("function_values", r#"{"n":1}"#, prints("true")),
        json!("key_count", r#"{"n":1}"#, prints("1")),
        json!("optional", r#"{"n":1}"#, prints("true")),
        json!("grouped", r#"{"n":1}"#, prints("true")),
        json!("mixed_numbers", r#"{"n":1}"#, prints("false")),
        // Whether two values are equal, and how many map entries they make.
        argv("nested_union_order", &[], prints("true 1")),
        argv("class_in_its_interface", &[], prints("true 1")),
        argv("alias_and_body", &[], prints("true 1")),
        argv("alias_and_alias", &[], prints("true 1")),
        argv("different", &[], prints("false 2")),
        argv("different_unions", &[], prints("false 2")),
        argv("different_functions", &[], prints("false 2")),
    ],
};
