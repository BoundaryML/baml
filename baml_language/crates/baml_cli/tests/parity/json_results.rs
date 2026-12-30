//! How results are written as JSON.

use crate::{Outcome, Program, WASM, WASM_SMALL, json, prints, throws};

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

class SameName { @baml.json.Rename(key = "b") a: int, b: int }
@baml.json.OmitNulls
class Sparse { a: int?, b: int? }
class Boom { code: int }
type Nest = Nest[] | int
enum Mark { @baml.json.Rename(key = "r") On, Off }
function mark() -> Mark { Mark.On }
function mark_key(s: string) -> map<Mark | string, int> { let m: map<Mark | string, int> = { Mark.On: 1 }; m.set(s, 2); m }
function same_name() -> SameName { SameName { a: 1, b: 2 } }
function sparse() -> Sparse { Sparse { a: null, b: null } }
function no_key_form() -> map<float, int> { {} }
function divide(a: float, b: float) -> float { a / b }
function list_of(x: float) -> float[] { [x] }
function nested(n: int) -> Nest { let r: Nest = 1; let i = 0; while (i < n) { r = [r]; i += 1; } r }
function bigs() -> bigint[] { [-9223372036854775809n, -18446744073709551616n] }
function nothing() -> null { null }
function boom() -> int throws Boom { throw Boom { code: 3 } }
function thrown_tuple() -> int throws (int,) { throw (1,) }
function exits(code: int) -> int { baml.sys.exit(code) }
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
        // Names and keys.
        json!("mark", r#"{}"#, prints(r#""r""#)).known(WASM_SMALL, prints(r#""On""#), "ignores `@baml.json.Rename`"),
        json!("mark_key", r#"{"s":"On"}"#, prints(r#"{"r":1,"On":2}"#)).known(WASM_SMALL, prints(r#"{"On":1,"On":2}"#), "ignores `@baml.json.Rename`"),
        json!("mark_key", r#"{"s":"r"}"#, throws("duplicate JSON object key")).known(WASM_SMALL, prints(r#"{"On":1,"r":2}"#), "ignores `@baml.json.Rename`"),
        json!("same_name", r#"{}"#, prints(r#"{"b":2}"#)).known(WASM_SMALL, prints(r#"{"b":1,"b":2}"#), "writes the key twice"),
        json!("no_key_form", r#"{}"#, throws("JSON object keys must be")).known(WASM_SMALL, prints("{}"), "checks key types only if there are keys"),
        json!("sparse", r#"{}"#, prints("{}")),
        // Numbers.
        json!("divide", r#"{"a":0.0,"b":0.0}"#, prints("NaN")).known(WASM, throws("failed to format return value"), "writes a plain float as JSON first"),
        json!("divide", r#"{"a":-1.0,"b":0.0}"#, prints("-Infinity")).known(WASM, throws("failed to format return value"), "writes a plain float as JSON first"),
        json!("list_of", r#"{"x":1e15}"#, prints("[1000000000000000.0]")),
        json!("list_of", r#"{"x":1e16}"#, prints("[1e+16]")).known(WASM_SMALL, prints("[10000000000000000.0]"), "never writes an exponent"),
        json!("list_of", r#"{"x":1e-6}"#, prints("[1e-6]")).known(WASM_SMALL, prints("[0.000001]"), "never writes an exponent"),
        json!("bigs", r#"{}"#, prints("[-9223372036854775809,-18446744073709551616]")),
        json!("nested", r#"{"n":200}"#, prints("[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[1]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]")).known(WASM_SMALL, throws("maximum recursion depth"), "refuses deep results"),
        // Endings other than a printed result.
        json!("nothing", r#"{}"#, prints("")),
        json!("boom", r#"{}"#, throws("error (uncaught exception): Boom { code: 3 }")).known(WASM, throws("Boom { code: 3 }"), "leaves out `error (uncaught exception): `"),
        json!("thrown_tuple", r#"{}"#, throws("(1,)\nTraceback")).known(WASM_SMALL, throws("(1)\nTraceback"), "leaves out the comma"),
        json!("exits", r#"{"code":4294967299}"#, Outcome::Fails(3, "")),
    ],
};
