//! How JSON arguments are decoded.

use crate::{Program, json, prints, refuses};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
type Tree = Tree[] | string | null

class LitField { v: 5n }
class JsonField { name: string, extra: json }
class TreeField { name: string, tree: Tree }
class RegexField { name: string, re: baml.regex.Regex }

class EitherA { next: EitherA | EitherB | null, a: int }
class EitherB { next: EitherA | EitherB | null, b: int }

function either_chain(v: EitherA | EitherB) -> string { "ok" }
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
    rows: &[
        // Bigint literal types.
        json!("big_lit", r#"{"v":5}"#, prints("true")),
        json!("big_lit", r#"{"v":"5"}"#, prints("true")),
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
        json!("big_lit_field", r#"{"v":{"v":5}}"#, prints("true")),
        json!("big_lit_union", r#"{"v":5}"#, prints("bigint")),
        // Map keys with non-string literal types.
        json!("int_keys", r#"{"v":{"1":"a","2":"b"}}"#, prints("a")),
        json!(
            "int_keys",
            r#"{"v":{"3":"a"}}"#,
            refuses("invalid value for parameter `v`")
        ),
        json!("bool_keys", r#"{"v":{"true":"a"}}"#, prints("a")),
        json!(
            "bool_keys",
            r#"{"v":{"false":"a"}}"#,
            refuses("invalid value for parameter `v`")
        ),
        json!("big_keys", r#"{"v":{"5":"a"}}"#, prints("a")),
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
        json!("json_field", r#"{"v":{"name":"x"}}"#, prints("none")),
        json!("tree_field", r#"{"v":{"name":"x"}}"#, prints("none")),
        // Bigint keys that are the same number: the last value wins.
        json!("dup_keys", r#"{"v":{"1":"a","01":"b"}}"#, prints("1 b")),
        json!(
            "dup_keys",
            r#"{"v":{"1":"a","36893488147419103232":"b","036893488147419103232":"c"}}"#,
            prints("2 a")
        ),
        // Rust-backed classes cannot be built from JSON.
        json!(
            "regex",
            r#"{"v":{}}"#,
            refuses("invalid value for parameter `v`")
        ),
        json!(
            "regex_field",
            r#"{"v":{"name":"x","re":{}}}"#,
            refuses("invalid value for parameter `v`")
        ),
        json!("regex_union", r#"{"v":{}}"#, prints("map")),
        // A union takes the member that fits best, not the first that fits.
        json!("class_union", r#"{"v":{"x":1,"y":2}}"#, prints("B 1 2")),
        json!("class_union", r#"{"v":{"x":1}}"#, prints("A 1")),
        json!("number_union", r#"{"v":1}"#, prints("int")),
        json!("number_union", r#"{"v":1.5}"#, prints("float")),
        json!("name_union", r#"{"v":"Red"}"#, prints("enum")),
        json!("name_union", r#"{"v":"Blue"}"#, prints("string")),
        json!("big_key_count", r#"{"v":{"5":1,"5":2}}"#, prints("1")),
        // The type of a field declared as `T.Out` is the associated type.
        json!("assoc", r#"{"h":{"v":1}}"#, prints("1")),
        json!("assoc", r#"{"h":{"v":1.5}}"#, refuses("expected ")),
        json!("assoc", r#"{"h":{}}"#, refuses("missing required field `v`")),
        // `json` holds what the text says.
        json!("echo_json", r#"{"v":{"zip":"02139"}}"#, prints(r#"{"zip":"02139"}"#)),
        json!("echo_json", r#"{"v":"007"}"#, prints("007")),
        json!("json_kind", r#"{"v":"12"}"#, prints("string")),
        json!("echo_json", r#"{"v":{"b":1,"a":2,"b":3}}"#, prints(r#"{"b":3,"a":2}"#)),
        json!("echo_json", r#"{"v":{"$serde_json::private::Number":"x"}}"#, prints(r#"{"$serde_json::private::Number":"x"}"#)),
        json!("unknown_list", r#"{"v":[1]}"#, prints("json[]")),
        json!("unknown_map", r#"{"v":{"a":1}}"#, prints("map")),
        // Deep but legal nesting.
        json!("deep_union", r#"{"v":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":"x"}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}"#, prints("Deep")),
        json!("deep_union", r#"{"v":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":{"d":"x"}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}"#, prints("Deep")),
        json!("nest", r#"{"v":[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[1]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]}"#, prints("ok")),
        json!("nest", r#"{"v":[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[1]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]}"#, prints("ok")),
        json!("any", r#"{"v":[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[1]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]}"#, prints("ok")),
        json!("any", r#"{"v":[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[1]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]}"#, refuses("invalid `--json-args` JSON")),
        // Only the last of several equal keys counts.
        json!("dup_value", r#"{"v":{"a":"x","a":1}}"#, prints("1")),
        json!("num", r#"{"v":"x","v":1}"#, prints("1")),
        json!("num", r#"{"v":1e400,"v":1}"#, prints("1")),
        json!("int_key_text", r#"{"v":{"1":1,"01":2,"+1":3}}"#, prints("1 3")),
        // Large numbers. A float too large for its type is refused in any spelling.
        json!("float_text", r#"{"v":1e309}"#, refuses("number out of range at line 1 column 10")),
        json!("float_text", r#"{"v":1000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000}"#, refuses("invalid value for parameter `v`")),
        json!("float_text", r#"{"v":36893488147419107329}"#, prints("36893488147419110000.0")),
        json!("big_equal", r#"{"v":-18446744073709551616,"w":"-018446744073709551616"}"#, prints("true")),
        json!("renamed", r#"{"v":{"a":1,"b":2}}"#, prints("2 1")),
        json!("aliased", r#"{"v":{"zz":1}}"#, prints("-1")),
        // Both members lead to the same values, so trying each again at every
        // level would take 2^28 steps.
        json!("either_chain", r#"{"v":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":null,"a":1},"b":1},"a":1},"b":1},"a":1},"b":1},"a":1},"b":1},"a":1},"b":1},"a":1},"b":1},"a":1},"b":1},"a":1},"b":1},"a":1},"b":1},"a":1},"b":1},"a":1},"b":1},"a":1},"b":1},"a":1},"b":1},"a":1},"b":1}}"#, prints("ok")),
        json!("either_chain", r#"{"v":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":{"next":null,"a":"x"},"b":1},"a":1},"b":1},"a":1},"b":1},"a":1},"b":1},"a":1},"b":1},"a":1},"b":1},"a":1},"b":1},"a":1},"b":1},"a":1},"b":1},"a":1},"b":1},"a":1},"b":1},"a":1},"b":1},"a":1},"b":1},"a":1},"b":1}}"#, refuses("invalid value for parameter `v`")),
    ],
};
