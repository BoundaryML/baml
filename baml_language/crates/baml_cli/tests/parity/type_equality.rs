//! Equality of values that carry their type arguments. `is` checks and
//! `baml.reflect` make wasm link the canonical type comparison, so this program
//! must not use them.

use crate::{Program, WASM, WASM_SMALL, json, prints};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
class Box<T> { value: T }
function mk<T>(value: T) -> Box<T> { Box<T> { value: value } }

function union_order(a: int, b: int) -> bool { mk<int | string>(a) == mk<string | int>(b) }
function same_type(a: int, b: int) -> bool { mk<int | string>(a) == mk<int | string>(b) }
"#,
    wasm: WASM,
    rows: &[
        json!("union_order", r#"{"a":1,"b":1}"#, prints("true")).known(
            WASM_SMALL,
            prints("false"),
            "compares type arguments member by member",
        ),
        json!("union_order", r#"{"a":1,"b":2}"#, prints("false")),
        json!("same_type", r#"{"a":1,"b":1}"#, prints("true")),
    ],
};
