//! How uncaught values are shown. A class instance with a custom `to_string`
//! is in `json_hooks`.

use crate::{Program, json, throws};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
class Boom<T> { v: T, w: string }
class Empty {}
enum Color { Red, Green }

function bytes() -> null { throw [uint8array.from_hex("00ff10")] }
function code() -> null { throw [bytes] }
function tuples() -> null { throw ((1,), (1, 2), "s") }
function controls() -> null { throw ["\u{0}\u{1f}\u{7f}\"\\/\n\r\t\u{8}\u{c}\u{2028}"] }
function types() -> null { throw [reflect.Type.of<map<string, int?>>()] }
function floats() -> null { throw [1e21, 1e-7, 0.0 / 0.0, 1.0 / 0.0, -0.0] }
function bigs() -> null { throw [123456789012345678901234567890n, -5n] }
function text() -> null { throw "a\nb" }
function object() -> null { throw [Boom<Color> { v: Color.Red, w: "x" }, Empty {}, null] }
function mapping() -> null { throw { "a": 1, "b": [true] } }
function cycle() -> null { let a: unknown[] = [1]; a.push(a); throw a }
function nested(n: int) -> null {
    let v: unknown = 1;
    let i = 0;
    while (i < n) { v = [v]; i += 1; }
    throw v
}
function many(n: int) -> null {
    let v: unknown[] = [];
    let i = 0;
    while (i < n) { v.push([i]); i += 1; }
    throw v
}
function long(n: int) -> null {
    let v: int[] = [];
    let i = 0;
    while (i < n) { v.push(i); i += 1; }
    throw [v, "end"]
}
"#,
    rows: &[
        json!("bytes", "{}", throws("[[0, 255, 16]]\nTraceback")),
        json!("code", "{}", throws("[<function>]\nTraceback")),
        json!("tuples", "{}", throws("((1,), (1, 2), \"s\")\nTraceback")),
        json!("controls", "{}", throws("[\"\\0\\u{1f}\\u{7f}\\\"\\\\/\\n\\r\\t\\u{8}\\u{c}\\u{2028}\"]\nTraceback")),
        json!("types", "{}", throws("[map<string, int | null>]\nTraceback")),
        json!("floats", "{}", throws("[1000000000000000000000.0, 0.0000001, NaN, Infinity, -0.0]\nTraceback")),
        json!("bigs", "{}", throws("[123456789012345678901234567890, -5]\nTraceback")),
        json!("text", "{}", throws("a\nb\nTraceback")),
        json!("object", "{}", throws("[Boom { v: Red, w: \"x\" }, Empty, null]\nTraceback")),
        json!("mapping", "{}", throws("{\"a\": 1, \"b\": [true]}\nTraceback")),
        json!("cycle", "{}", throws("[1, <...>]\nTraceback")),
        // What is left out, and where.
        json!("nested", r#"{"n":200}"#, throws("[[[<...>]]]")),
        json!("many", r#"{"n":400}"#, throws("[254], [255], [256], [257]")),
        json!("many", r#"{"n":20000}"#, throws("], <...>]\nTraceback")),
        json!("long", r#"{"n":20000}"#, throws("10948, <...>, <...>], <...>]\nTraceback")),
    ],
};
