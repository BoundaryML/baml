//! How results are written as JSON.

use crate::{Outcome, Program, json, prints, throws};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
class Plain { x: int, name: string?, tags: string[] }
enum Color { Red, Green }

function plain(x: int) -> Plain { Plain { x: x, name: null, tags: ["a", "\"\n\u{1F600}"] } }
function scalars(x: float) -> (int | float | string | bool | null)[] { [1, x, "s", true, null] }
function number(x: float) -> float { x }
function big() -> map<string, bigint> { { "n": 36893488147419103232n } }
function color_keys() -> map<Color, Color> { { Color.Red: Color.Green } }
@baml.json.OmitNulls
class Sparse { a: int?, b: int? }
class Renamed { @baml.json.Rename(key = "k-1") a: int, @sap.Alias(name = "zed") b: string? }
class Any { d: unknown }

function floats() -> float[] { [1e300, 1e-7, 0.1, -0.0, 1e15, 1e16, 0.00001, 5e-324, 1658206780088562.25] }
function ints() -> int[] { [0, -1, 9223372036854775807] }
function bigs() -> bigint[] { [123456789012345678901234567890n, -18446744073709551616n, 0n] }
function controls() -> string { baml.json.stringify("\u{0}\u{1f}\u{7f}\"\\/\n\r\t\u{8}\u{c}\u{2028}") }
function control_list() -> string[] { ["\u{0}\u{1f}\u{7f}\"\\/\n\r\t\u{8}\u{c}\u{2028}"] }
function mixed_keys() -> map<int | string | bool, int> { { 1: 1, "x": 2, true: 3 } }
function one_tuple() -> (int,) { (1,) }
function attributes() -> (Sparse, Renamed) { (Sparse { a: null, b: 2 }, Renamed { a: 1, b: null }) }
function nested_lists(n: int) -> unknown {
    let v: unknown = 1;
    let i = 0;
    while (i < n) { v = [v]; i += 1; }
    v
}
function many(n: int) -> int[] {
    let v: int[] = [];
    let i = 0;
    while (i < n) { v.push(7); i += 1; }
    v
}
function doubled(n: int) -> unknown {
    let v: unknown = [1];
    let i = 0;
    while (i < n) { v = [v, v]; i += 1; }
    v
}
function nested_clash() -> map<string, map<int | string, int>[]> { { "a b": [{}, { 1: 1, "1": 2 }] } }
function not_finite() -> map<string, Any[]> { { "k": [Any { d: 0.0 / 0.0 }] } }
function cycle() -> unknown { let a = Any { d: null }; a.d = { "x": [a] }; a }
function bytes() -> map<string, unknown> { { "a": uint8array.from_hex("00ff") } }
function code() -> unknown[] { [cycle] }
function same_text_keys() -> map<int | string, int> { { 1: 10, "1": 20 } }
"#,
    own_hooks: false,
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
        json!("floats", "{}", prints("[1e+300,1e-7,0.1,-0.0,1000000000000000.0,1e+16,0.00001,5e-324,1658206780088562.2]")),
        json!("ints", "{}", prints("[0,-1,9223372036854775807]")),
        json!("bigs", "{}", prints("[123456789012345678901234567890,-18446744073709551616,0]")),
        json!("controls", "{}", prints("\"\\u0000\\u001f\u{7f}\\\"\\\\/\\n\\r\\t\\b\\f\u{2028}\"")),
        json!("control_list", "{}", prints("[\"\\u0000\\u001f\u{7f}\\\"\\\\/\\n\\r\\t\\b\\f\u{2028}\"]")),
        json!("mixed_keys", "{}", prints(r#"{"1":1,"x":2,"true":3}"#)),
        json!("one_tuple", "{}", prints("[1]")),
        json!("attributes", "{}", prints(r#"[{"b":2},{"k-1":1,"b":null}]"#)),
        // No limit on nesting or on the number of values, only on the text.
        json!("nested_lists", r#"{"n":128}"#, Outcome::PrintsBytes(257)),
        json!("nested_lists", r#"{"n":5000}"#, Outcome::PrintsBytes(10001)),
        json!("many", r#"{"n":1200000}"#, Outcome::PrintsBytes(2_400_001)),
        json!("doubled", r#"{"n":60}"#, throws(r#"reason: "too_large""#)),
        // Errors say where and why.
        json!("same_text_keys", "{}", throws(r#"SerializationError { message: "duplicate JSON object key `1` after key conversion", path: "", reason: "map_key" }"#)),
        json!("nested_clash", "{}", throws(r#"path: "[\"a b\"][1]", reason: "map_key""#)),
        json!("not_finite", "{}", throws(r#"message: "NaN has no JSON form: a JSON number is finite", path: "[\"k\"][0].d", reason: "non_finite""#)),
        json!("cycle", "{}", throws(r#"message: "cyclic class instance in JSON serialization", path: ".d[\"x\"][0]", reason: "cycle""#)),
        json!("bytes", "{}", throws(r#"path: "[\"a\"]", reason: "uint8array""#)),
        json!("code", "{}", throws(r#"message: "cannot serialize function to JSON", path: "[0]", reason: "function""#)),
    ],
};
