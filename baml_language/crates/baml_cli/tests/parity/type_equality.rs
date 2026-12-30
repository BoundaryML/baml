//! Equality of values that carry their type arguments. `is` checks and
//! `baml.reflect` make wasm link the canonical type comparison, so this program
//! must not use them.

use crate::{Program, WASM_SMALL, json, prints};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
class Box<T> { value: T }
function mk<T>(value: T) -> Box<T> { Box<T> { value: value } }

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
"#,
    rows: &[
        json!("union_order", r#"{"a":1,"b":1}"#, prints("true")).known(
            WASM_SMALL,
            prints("false"),
            "compares type arguments member by member",
        ),
        json!("union_order", r#"{"a":1,"b":2}"#, prints("false")),
        json!("same_type", r#"{"a":1,"b":1}"#, prints("true")),
        json!("with_literal", r#"{"n":1}"#, prints("true")).known(
            WASM_SMALL,
            prints("false"),
            "compares type arguments member by member",
        ),
        json!("all_variants", r#"{"n":1}"#, prints("true")).known(
            WASM_SMALL,
            prints("false"),
            "compares type arguments member by member",
        ),
        json!("both_bools", r#"{"n":1}"#, prints("true")).known(
            WASM_SMALL,
            prints("false"),
            "compares type arguments member by member",
        ),
        json!("with_unknown", r#"{"n":1}"#, prints("true")).known(
            WASM_SMALL,
            prints("false"),
            "compares type arguments member by member",
        ),
        json!("with_never", r#"{"n":1}"#, prints("true")).known(
            WASM_SMALL,
            prints("false"),
            "compares type arguments member by member",
        ),
        json!("parameter_name", r#"{"n":1}"#, prints("true")).known(
            WASM_SMALL,
            prints("false"),
            "compares type arguments member by member",
        ),
        json!("recursive", r#"{"n":1}"#, prints("true")).known(
            WASM_SMALL,
            prints("false"),
            "compares type arguments member by member",
        ),
        json!("in_list", r#"{"n":1}"#, prints("true")).known(
            WASM_SMALL,
            prints("false"),
            "compares type arguments member by member",
        ),
        json!("function_values", r#"{"n":1}"#, prints("true")).known(
            WASM_SMALL,
            prints("false"),
            "compares type arguments member by member",
        ),
        json!("key_count", r#"{"n":1}"#, prints("1")).known(
            WASM_SMALL,
            prints("2"),
            "compares type arguments member by member",
        ),
        json!("optional", r#"{"n":1}"#, prints("true")),
        json!("grouped", r#"{"n":1}"#, prints("true")),
        json!("mixed_numbers", r#"{"n":1}"#, prints("false")),
    ],
};
