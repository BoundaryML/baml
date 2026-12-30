//! How results are written as JSON.

use crate::{Program, WASM, WASM_SMALL, json, prints, throws};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
class Plain { x: int, name: string?, tags: string[] }
enum Color { Red, Green }

function plain(x: int) -> Plain { Plain { x: x, name: null, tags: ["a", "\"\n\u{1F600}"] } }
function scalars(x: float) -> (int | float | string | bool | null)[] { [1, x, "s", true, null] }
function number(x: float) -> float { x }
function big() -> map<string, bigint> { { "n": 36893488147419103232n } }
function color_keys() -> map<Color, Color> { { Color.Red: Color.Green } }
function same_text_keys() -> map<int | string, int> { { 1: 10, "1": 20 } }
function trailing_newline(x: string) -> string { x }
"#,
    wasm: WASM,
    rows: &[
        json!(
            "plain",
            r#"{"x":3}"#,
            prints("{\"x\":3,\"name\":null,\"tags\":[\"a\",\"\\\"\\n\u{1F600}\"]}"),
        ),
        json!(
            "scalars",
            r#"{"x":1.0}"#,
            prints(r#"[1,1.0,"s",true,null]"#)
        ),
        json!("number", r#"{"x":1}"#, prints("1.0")),
        json!(
            "number",
            r#"{"x":1e21}"#,
            prints("1000000000000000000000.0")
        ),
        json!("number", r#"{"x":-0.0}"#, prints("-0.0")),
        json!("big", "{}", prints(r#"{"n":36893488147419103232}"#)),
        json!("color_keys", "{}", prints(r#"{"Red":"Green"}"#)),
        json!("same_text_keys", "{}", throws("duplicate")).known(
            WASM_SMALL,
            prints(r#"{"1":10,"1":20}"#),
            "writes the key twice",
        ),
        json!("trailing_newline", r#"{"x":"a"}"#, prints("a")),
        json!("trailing_newline", r#"{"x":"a\n"}"#, prints("a\n")).known(
            WASM,
            prints("a"),
            "adds no newline after a result that ends with one",
        ),
    ],
};
