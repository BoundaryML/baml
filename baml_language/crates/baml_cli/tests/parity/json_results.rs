//! How results are written as JSON.

use crate::{Outcome, Program, WASM, json, prints, throws};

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
function bigs() -> bigint[] { [123456789012345678901234567890n, -18446744073709551616n, 0n, -9223372036854775809n] }
function controls() -> string { baml.json.stringify("\u{0}\u{1f}\u{7f}\"\\/\n\r\t\u{8}\u{c}\u{2028}") }
function control_list() -> string[] { ["\u{0}\u{1f}\u{7f}\"\\/\n\r\t\u{8}\u{c}\u{2028}"] }
function mixed_keys() -> map<int | string | bool, int> { { 1: 1, "x": 2, true: 3 } }
function one_tuple() -> (int,) { (1,) }
function attributes() -> (Sparse, Renamed) { (Sparse { a: null, b: 2 }, Renamed { a: 1, b: null }) }
function lists(n: int) -> unknown {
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
function trailing_newline(x: string) -> string { x }

class SameName { @baml.json.Rename(key = "b") a: int, b: int }
class Boom { code: int }
type Nest = Nest[] | int
enum Mark { @baml.json.Rename(key = "r") On, Off }
function mark() -> Mark { Mark.On }
function mark_key(s: string) -> map<Mark | string, int> { let m: map<Mark | string, int> = { Mark.On: 1 }; m.set(s, 2); m }
function same_name() -> SameName { SameName { a: 1, b: 2 } }
function same_name_inside() -> map<string, SameName>[] { [{ "k": same_name() }] }
function same_name_tree() -> baml.json.json { baml.json.from(same_name()) }
class SameAlias { @sap.Alias(name = "c") a: int, @sap.Alias(name = "c") b: int }
function same_alias() -> SameAlias { SameAlias { a: 1, b: 2 } }
function same_alias_used() -> string { baml.json.stringify(same_alias(), naming = baml.json.Naming.Aliased) }
@baml.json.OmitNulls
class OneOrOther { @baml.json.Rename(key = "k") a: int?, @baml.json.Rename(key = "k") b: int? }
function one_or_other(a: int?, b: int?) -> OneOrOther { OneOrOther { a: a, b: b } }
@baml.json.OmitNulls
class FlatOmit { k: int?, @baml.json.Flatten rest: map<string, baml.json.json> }
function flat_omit() -> FlatOmit { FlatOmit { k: null, rest: { "k": 2 } } }
class Flat { id: int, @baml.json.Flatten rest: map<string, baml.json.json>, other: int? }
function flat(key: string) -> Flat { let rest: map<string, baml.json.json> = {}; rest[key] = 2; Flat { id: 1, rest: rest, other: null } }
function sparse() -> Sparse { Sparse { a: null, b: null } }
function no_key_form() -> map<float, int> { {} }
function divide(a: float, b: float) -> float { a / b }
function list_of(x: float) -> float[] { [x] }
function nested(n: int) -> Nest { let r: Nest = 1; let i = 0; while (i < n) { r = [r]; i += 1; } r }
function nothing() -> null { null }
function boom() -> int throws Boom { throw Boom { code: 3 } }
function thrown_tuple() -> int throws (int,) { throw (1,) }
function exits(code: int) -> int { baml.sys.exit(code) }
"#,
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
        json!("bigs", "{}", prints("[123456789012345678901234567890,-18446744073709551616,0,-9223372036854775809]")),
        json!("controls", "{}", prints("\"\\u0000\\u001f\u{7f}\\\"\\\\/\\n\\r\\t\\b\\f\u{2028}\"")),
        json!("control_list", "{}", prints("[\"\\u0000\\u001f\u{7f}\\\"\\\\/\\n\\r\\t\\b\\f\u{2028}\"]")),
        json!("mixed_keys", "{}", prints(r#"{"1":1,"x":2,"true":3}"#)),
        json!("one_tuple", "{}", prints("[1]")),
        json!("attributes", "{}", prints(r#"[{"b":2},{"k-1":1,"b":null}]"#)),
        // No limit on nesting or on the number of values, only on the text.
        json!("lists", r#"{"n":128}"#, Outcome::PrintsBytes(257)),
        json!("lists", r#"{"n":5000}"#, Outcome::PrintsBytes(10001)),
        json!("many", r#"{"n":1200000}"#, Outcome::PrintsBytes(2_400_001)),
        json!("doubled", r#"{"n":60}"#, throws(r#"reason: "too_large""#)),
        // Errors say where and why.
        json!("same_text_keys", "{}", throws(r#"SerializationError { message: "duplicate JSON object key `1` after key conversion", path: "", reason: "map_key" }"#)),
        json!("nested_clash", "{}", throws(r#"path: "[\"a b\"][1]", reason: "map_key""#)),
        json!("not_finite", "{}", throws(r#"message: "NaN has no JSON form: a JSON number is finite", path: "[\"k\"][0].d", reason: "non_finite""#)),
        json!("cycle", "{}", throws(r#"message: "cyclic class instance in JSON serialization", path: ".d[\"x\"][0]", reason: "cycle""#)),
        json!("bytes", "{}", throws(r#"path: "[\"a\"]", reason: "uint8array""#)),
        json!("code", "{}", throws(r#"message: "cannot serialize function to JSON", path: "[0]", reason: "function""#)),
        json!("trailing_newline", r#"{"x":"a"}"#, prints("a")),
        json!("trailing_newline", r#"{"x":"a\n"}"#, prints("a\n")).known(
            WASM,
            prints("a"),
            "adds no newline after a result that ends with one",
        ),
        // Names and keys.
        json!("mark", r#"{}"#, prints(r#""r""#)),
        json!("mark_key", r#"{"s":"On"}"#, prints(r#"{"r":1,"On":2}"#)),
        json!("mark_key", r#"{"s":"r"}"#, throws("duplicate JSON object key")),
        json!("same_name", r#"{}"#, throws(r#"SerializationError { message: "duplicate JSON object key `b` in class `SameName`", path: "", reason: "map_key" }"#)),
        json!("same_name_inside", r#"{}"#, throws(r#"path: "[0][\"k\"]", reason: "map_key""#)),
        json!("same_name_tree", r#"{}"#, throws("duplicate JSON object key `b`")),
        json!("same_alias", r#"{}"#, prints(r#"{"a":1,"b":2}"#)),
        json!("same_alias_used", r#"{}"#, throws("duplicate JSON object key `c` in class `SameAlias`")),
        // A field that is left out has no key.
        json!("one_or_other", r#"{"a":1}"#, prints(r#"{"k":1}"#)),
        json!("one_or_other", r#"{"b":2}"#, prints(r#"{"k":2}"#)),
        json!("one_or_other", r#"{"a":1,"b":2}"#, throws("duplicate JSON object key `k` in class `OneOrOther`")),
        json!("flat", r#"{"key":"x"}"#, prints(r#"{"id":1,"x":2,"other":null}"#)),
        // A declared field wins over a flattened map, on either side of it.
        json!("flat", r#"{"key":"id"}"#, prints(r#"{"id":1,"other":null}"#)),
        json!("flat", r#"{"key":"other"}"#, prints(r#"{"id":1,"other":null}"#)),
        // Unless the field is left out.
        json!("flat_omit", r#"{}"#, prints(r#"{"k":2}"#)),
        json!("no_key_form", r#"{}"#, throws("JSON object keys must be")),
        json!("sparse", r#"{}"#, prints("{}")),
        // Numbers.
        json!("divide", r#"{"a":0.0,"b":0.0}"#, prints("NaN")).known(WASM, throws("failed to format return value"), "writes a plain float as JSON first"),
        json!("divide", r#"{"a":-1.0,"b":0.0}"#, prints("-Infinity")).known(WASM, throws("failed to format return value"), "writes a plain float as JSON first"),
        json!("list_of", r#"{"x":1e15}"#, prints("[1000000000000000.0]")),
        json!("list_of", r#"{"x":1e16}"#, prints("[1e+16]")),
        json!("list_of", r#"{"x":1e-6}"#, prints("[1e-6]")),
        json!("nested", r#"{"n":200}"#, prints("[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[1]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]")),
        // Endings other than a printed result.
        json!("nothing", r#"{}"#, prints("")),
        json!("boom", r#"{}"#, throws("error (uncaught exception): Boom { code: 3 }")).known(WASM, throws("Boom { code: 3 }"), "leaves out `error (uncaught exception): `"),
        json!("thrown_tuple", r#"{}"#, throws("(1,)\nTraceback")),
        json!("exits", r#"{"code":4294967299}"#, Outcome::Fails(3, "")),
    ],
};
