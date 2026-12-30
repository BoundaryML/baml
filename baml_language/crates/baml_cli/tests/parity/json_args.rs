//! How JSON arguments are decoded.

use crate::{NATIVE, NATIVE_AND_WASM_FULL, Program, WASM, WASM_SMALL, json, prints, refuses};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
type Tree = Tree[] | string | null

class LitField { v: 5n }
class JsonField { name: string, extra: json }
class TreeField { name: string, tree: Tree }
class RegexField { name: string, re: baml.regex.Regex }

function big_lit(v: 5n) -> bool { v == 5n }
function big_lit_wide(v: -36893488147419103232n) -> bool { v == -36893488147419103232n }
function big_lit_field(v: LitField) -> bool { v.v == 5n }
function big_lit_union(v: 5n | bool) -> string { match (v) { let b: bool => "bool", _ => "bigint" } }
function int_keys(v: map<1 | 2, string>) -> string { v[1] }
function bool_keys(v: map<true, string>) -> string { v[true] }
function big_keys(v: map<5n, string>) -> string { v[5n] }
function json_field(v: JsonField) -> string { if (v.extra == null) { "none" } else { "some" } }
function tree_field(v: TreeField) -> string { if (v.tree == null) { "none" } else { "some" } }
function dup_keys(v: map<bigint, string>) -> string { `${v.length()} ${v[1n]}` }
function regex(v: baml.regex.Regex) -> string { "ran" }
function regex_field(v: RegexField) -> string { "ran" }
function regex_union(v: baml.regex.Regex | map<string, string>) -> string {
    match (v) { baml.regex.Regex => "regex", _ => "map" }
}

class A { x: int }
class B { x: int, y: int? }
enum Color { Red, Green }
function class_union(v: A | B) -> string { match (v) { let a: A => `A ${a.x}`, let b: B => `B ${b.x} ${b.y ?? 0}` } }
function number_union(v: float | int) -> string { match (v) { let i: int => "int", let f: float => "float" } }
function name_union(v: string | Color) -> string { match (v) { let c: Color => "enum", let s: string => "string" } }
function big_key_count(v: map<bigint, int>) -> int { v.length() }

interface HasOut { type Out }
class IntOut { implements HasOut { type Out = int } }
class Holder<T extends HasOut> { v: T.Out }
class Deep { d: Deep | string }
class Node { n: Node?, v: int }
class Renamed { @baml.json.Rename(key = "b") a: int, @baml.json.Rename(key = "a") b: int }
class Aliased { @sap.Alias(name = "zz") a: int? }
type Nest = Nest[] | int
function assoc(h: Holder<IntOut>) -> int { h.v }
function echo_json(v: json) -> json { v }
function json_kind(v: json) -> string { match (v) { let s: string => "string", let b: bigint => "bigint", _ => "other" } }
function deep_union(v: Deep | map<string, unknown>) -> string { match (v) { let d: Deep => "Deep", _ => "map" } }
function unknown_list(v: unknown) -> string { match (v) { let a: json[] => "json[]", let a: unknown[] => "unknown[]", _ => "other" } }
function unknown_map(v: unknown) -> string { match (v) { let m: map<string, json> => "map", _ => "other" } }
function nest(v: Nest) -> string { "ok" }
function dup_value(v: map<string, int>) -> int { v["a"] }
function float_text(v: float) -> string { `${v}` }
function num(v: int) -> int { v }
function any(v: unknown) -> string { "ok" }
function int_key_text(v: map<int, int>) -> string { `${v.length()} ${v[1]}` }
function big_equal(v: bigint, w: bigint) -> bool { v == w }
function renamed(v: Renamed) -> string { `${v.a} ${v.b}` }
function aliased(v: Aliased) -> int { v.a ?? -1 }
"#,
    wasm: WASM,
    rows: &[
        // Bigint literal types.
        json!("big_lit", r#"{"v":5}"#, prints("true")).known(
            WASM_SMALL,
            refuses("value does not match literal type"),
            "no bigint literals",
        ),
        json!("big_lit", r#"{"v":"5"}"#, prints("true")).known(
            WASM_SMALL,
            refuses("value does not match literal type"),
            "no bigint literals",
        ),
        json!(
            "big_lit",
            r#"{"v":6}"#,
            refuses("invalid value for parameter `v`")
        ),
        json!(
            "big_lit",
            r#"{"v":-5}"#,
            refuses("invalid value for parameter `v`")
        ),
        json!(
            "big_lit",
            r#"{"v":18446744073709551621}"#,
            refuses("invalid value for parameter `v`")
        ), // 5 + 2^64
        // The same low bytes as the literal, with the other sign.
        json!(
            "big_lit",
            r#"{"v":"-251"}"#,
            refuses("invalid value for parameter `v`")
        ),
        json!(
            "big_lit",
            r#"{"v":true}"#,
            refuses("invalid value for parameter `v`")
        ),
        json!(
            "big_lit_wide",
            r#"{"v":-36893488147419103232}"#,
            prints("true")
        )
        .known(
            WASM_SMALL,
            refuses("value does not match literal type"),
            "no bigint literals",
        ),
        json!(
            "big_lit_wide",
            r#"{"v":36893488147419103232}"#,
            refuses("invalid value for parameter `v`")
        ),
        json!(
            "big_lit_wide",
            r#"{"v":4685472994722226110464}"#,
            refuses("invalid value for parameter `v`")
        ),
        json!("big_lit_field", r#"{"v":{"v":5}}"#, prints("true")).known(
            WASM_SMALL,
            refuses("field `v`: value does not match literal type"),
            "no bigint literals",
        ),
        json!("big_lit_union", r#"{"v":5}"#, prints("bigint")).known(
            WASM_SMALL,
            refuses("value did not match any member of union"),
            "no bigint literals",
        ),
        // Map keys with non-string literal types.
        json!("int_keys", r#"{"v":{"1":"a","2":"b"}}"#, prints("a")).known(
            WASM_SMALL,
            refuses("map key `1` did not match union key type"),
            "no literal map keys except strings",
        ),
        json!(
            "int_keys",
            r#"{"v":{"3":"a"}}"#,
            refuses("invalid value for parameter `v`")
        ),
        json!("bool_keys", r#"{"v":{"true":"a"}}"#, prints("a")).known(
            WASM_SMALL,
            refuses("unsupported map key `true`"),
            "no literal map keys except strings",
        ),
        json!(
            "bool_keys",
            r#"{"v":{"false":"a"}}"#,
            refuses("invalid value for parameter `v`")
        ),
        json!("big_keys", r#"{"v":{"5":"a"}}"#, prints("a")).known(
            WASM_SMALL,
            refuses("unsupported map key `5`"),
            "no literal map keys except strings",
        ),
        json!(
            "big_keys",
            r#"{"v":{"6":"a"}}"#,
            refuses("invalid value for parameter `v`")
        ),
        json!(
            "big_keys",
            r#"{"v":{"-251":"a"}}"#,
            refuses("invalid value for parameter `v`")
        ),
        // A missing field whose type is nullable only through an alias.
        json!("json_field", r#"{"v":{"name":"x"}}"#, prints("none")).known(
            WASM_SMALL,
            refuses("missing required field `extra`"),
            "does not see null behind an alias",
        ),
        json!("tree_field", r#"{"v":{"name":"x"}}"#, prints("none")).known(
            WASM_SMALL,
            refuses("missing required field `tree`"),
            "does not see null behind an alias",
        ),
        // Bigint keys that are the same number: the last value wins.
        json!("dup_keys", r#"{"v":{"1":"a","01":"b"}}"#, prints("1 b")).known(
            WASM_SMALL,
            prints("2 a"),
            "compares bigint keys as text",
        ),
        json!(
            "dup_keys",
            r#"{"v":{"1":"a","36893488147419103232":"b","036893488147419103232":"c"}}"#,
            prints("2 a")
        )
        .known(WASM_SMALL, prints("3 a"), "compares bigint keys as text"),
        // Rust-backed classes cannot be built from JSON.
        json!(
            "regex",
            r#"{"v":{}}"#,
            refuses("invalid value for parameter `v`")
        )
        .known(
            WASM_SMALL,
            prints("ran"),
            "builds a Rust-backed class from an object",
        ),
        json!(
            "regex_field",
            r#"{"v":{"name":"x","re":{}}}"#,
            refuses("invalid value for parameter `v`")
        )
        .known(
            WASM_SMALL,
            prints("ran"),
            "builds a Rust-backed class from an object",
        ),
        json!("regex_union", r#"{"v":{}}"#, prints("map")).known(
            WASM_SMALL,
            prints("regex"),
            "builds a Rust-backed class from an object",
        ),
        // A union takes the member that fits best, not the first that fits.
        json!("class_union", r#"{"v":{"x":1,"y":2}}"#, prints("B 1 2")).known(
            WASM_SMALL,
            prints("A 1"),
            "takes the first member that fits",
        ),
        json!("class_union", r#"{"v":{"x":1}}"#, prints("A 1")),
        json!("number_union", r#"{"v":1}"#, prints("int")).known(
            WASM_SMALL,
            prints("float"),
            "takes the first member that fits",
        ),
        json!("number_union", r#"{"v":1.5}"#, prints("float")),
        json!("name_union", r#"{"v":"Red"}"#, prints("enum")).known(
            WASM_SMALL,
            prints("string"),
            "takes the first member that fits",
        ),
        json!("name_union", r#"{"v":"Blue"}"#, prints("string")),
        json!("big_key_count", r#"{"v":{"5":1,"5":2}}"#, prints("1")).known(
            WASM_SMALL,
            prints("2"),
            "keeps both of two equal keys",
        ),
        // The type of a field declared as `T.Out` is the associated type.
        json!("assoc", r#"{"h":{"v":1}}"#, prints("1")).known(NATIVE_AND_WASM_FULL, refuses("AssociatedTypeProjection"), "cannot decode an associated type"),
        json!("assoc", r#"{"h":{"v":1.5}}"#, refuses("invalid value for parameter `h`")).known(WASM_SMALL, prints("4609434218613702656"), "stores any value in an associated-type field, unchecked"),
        json!("assoc", r#"{"h":{}}"#, refuses("missing required field `v`")).known(WASM_SMALL, prints("0"), "stores any value in an associated-type field, unchecked"),
        // `json` holds what the text says.
        json!("echo_json", r#"{"v":{"zip":"02139"}}"#, prints(r#"{"zip":"02139"}"#)).known(WASM_SMALL, prints(r#"{"zip":2139}"#), "reads a string of digits in `json` as a bigint"),
        json!("echo_json", r#"{"v":"007"}"#, prints("007")).known(WASM_SMALL, prints("7"), "reads a string of digits in `json` as a bigint"),
        json!("json_kind", r#"{"v":"12"}"#, prints("string")).known(WASM_SMALL, prints("bigint"), "reads a string of digits in `json` as a bigint"),
        json!("echo_json", r#"{"v":{"b":1,"a":2,"b":3}}"#, prints(r#"{"b":3,"a":2}"#)),
        json!("echo_json", r#"{"v":{"$serde_json::private::Number":"x"}}"#, prints(r#"{"$serde_json::private::Number":"x"}"#)).known(NATIVE, refuses("invalid `--json-args` JSON"), "takes the key that `serde_json` reserves for numbers"),
        json!("unknown_list", r#"{"v":[1]}"#, prints("json[]")).known(WASM_SMALL, prints("unknown[]"), "gives lists in `unknown` the wrong element type"),
        json!("unknown_map", r#"{"v":{"a":1}}"#, prints("map")).known(WASM_SMALL, prints("other"), "gives maps in `unknown` the wrong value type"),
        // Deep but legal nesting.
        json!("deep_union", r#"{"v":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":"x"}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}"#, prints("Deep")),
        json!("deep_union", r#"{"v":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":"x"}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}"#, prints("Deep")).known(WASM_SMALL, prints("map"), "counts union steps as nesting"),
        json!("nest", r#"{"v":[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[1]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]}"#, prints("ok")),
        json!("nest", r#"{"v":[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[1]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]}"#, prints("ok")).known(WASM_SMALL, refuses("value did not match"), "counts union and alias steps as nesting"),
        json!("any", r#"{"v":[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[1]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]}"#, prints("ok")),
        json!("any", r#"{"v":[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[1]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]}"#, refuses("invalid `--json-args` JSON")).known(WASM, prints("ok"), "allows one more level of nesting"),
        // Only the last of several equal keys counts.
        json!("dup_value", r#"{"v":{"a":"x","a":1}}"#, prints("1")).known(WASM_SMALL, refuses("expected `int`"), "checks values that a later key replaces"),
        json!("num", r#"{"v":"x","v":1}"#, prints("1")),
        json!("num", r#"{"v":1e400,"v":1}"#, prints("1")).known(WASM, refuses("overflows float"), "checks numbers that a later key replaces"),
        json!("int_key_text", r#"{"v":{"1":1,"01":2,"+1":3}}"#, prints("1 3")),
        // Large numbers. A float too large for its type is refused in any spelling.
        json!("float_text", r#"{"v":1e309}"#, refuses("")),
        json!("float_text", r#"{"v":1000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000}"#, refuses("")).known(NATIVE_AND_WASM_FULL, prints("Infinity"), "turns a large integer into infinity"),
        json!("float_text", r#"{"v":36893488147419107329}"#, prints("36893488147419110000.0")),
        json!("big_equal", r#"{"v":-18446744073709551616,"w":"-018446744073709551616"}"#, prints("true")),
        json!("renamed", r#"{"v":{"a":1,"b":2}}"#, prints("2 1")),
        json!("aliased", r#"{"v":{"zz":1}}"#, prints("-1")),
    ],
};
