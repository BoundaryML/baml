//! One table of `--json-args` inputs run by both `pack_native_e2e` (the full
//! JSON decoder) and `pack_wasm_e2e` (the lean decoder that wasm programs
//! without JSON hooks link), so the two cannot drift apart unnoticed.

use std::process::Output;

pub(crate) const SOURCE: &str = r#"
type Tree = Tree[] | string | null
type IntTree = int | IntTree[]
type Either = Left | Right | int

class LitField { v: 5n }
class JsonField { name: string, extra: json }
class TreeField { name: string, tree: Tree }
class A { x: int }
class B { x: int, y: int? }
class Left { x: Either }
class Right { x: Either }
class Person { friends: Person[], id: int | string }
interface Source { type Item }
class IntSource { n: int }
implements Source for IntSource { type Item = int }
class Held<T extends Source> { item: (T as Source).Item, more: (T as Source).Item[] }
enum Color { Red, Green }
class RegexField { name: string, re: baml.regex.Regex }

function big_lit(v: 5n) -> bool { v == 5n }
function big_lit_wide(v: -36893488147419103232n) -> bool { v == -36893488147419103232n }
function big_lit_field(v: LitField) -> bool { v.v == 5n }
function big_lit_union(v: 5n | bool) -> string { match (v) { borrow b: bool => "bool", _ => "bigint" } }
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
function class_union(v: A | B) -> string {
    match (v) { borrow b: B => `B ${b.x} ${b.y ?? -1}`, borrow a: A => `A ${a.x}` }
}
function float_or_int(v: float | int) -> string { match (v) { int => "int", _ => "float" } }
function bigint_or_int(v: bigint | int) -> string { match (v) { int => "int", _ => "bigint" } }
function float_or_bigint(v: float | bigint) -> string { match (v) { bigint => "bigint", _ => "float" } }
function string_or_enum(v: string | Color) -> string { match (v) { Color => "enum", _ => "string" } }
function map_or_class(v: map<string, unknown> | A) -> string { match (v) { A => "class", _ => "map" } }
function class_or_map(v: A | map<string, int>) -> string { match (v) { A => "class", _ => "map" } }
function a_float(v: float) -> float { v }
function int_tree(v: IntTree) -> string { "ran" }
function either(v: Either) -> string { "ran" }
function person(v: Person) -> string { "ran" }
function people(v: map<string, Person[]>) -> string { "ran" }
class SharedKey {
    @baml.json.Rename(key = "k")
    a: int,
    @baml.json.Rename(key = "k")
    b: int
}
function enum_keys(v: map<Color, int>) -> int { v[Color.Green] }
function decode_shared(v: string) -> string {
    let shared = baml.json.decode<SharedKey>(v);
    `${shared.a} ${shared.b}`
}
function decode_int_keys(v: string) -> int { baml.json.decode<map<int, int>>(v)[1] }
function decode_held(v: string) -> string { held(baml.json.decode<Held<IntSource>>(v)) }
function held(v: Held<IntSource>) -> string { `${v.item} ${v.more.length()}` }
"#;

pub(crate) const FUNCTIONS: &[&str] = &[
    "big_lit",
    "big_lit_wide",
    "big_lit_field",
    "big_lit_union",
    "int_keys",
    "bool_keys",
    "big_keys",
    "json_field",
    "tree_field",
    "dup_keys",
    "regex",
    "regex_field",
    "regex_union",
    "class_union",
    "float_or_int",
    "bigint_or_int",
    "float_or_bigint",
    "string_or_enum",
    "map_or_class",
    "class_or_map",
    "a_float",
    "int_tree",
    "either",
    "person",
    "people",
    "held",
    "enum_keys",
    "decode_shared",
    "decode_int_keys",
    "decode_held",
];

/// `(function, JSON for its parameter `v`, printed result)`; `None` means the
/// argument is refused.
const CASES: &[(&str, &str, Option<&str>)] = &[
    // Bigint literal types.
    ("big_lit", "5", Some("true")),
    ("big_lit", r#""5""#, Some("true")),
    ("big_lit", "6", None),
    ("big_lit", "-5", None),
    ("big_lit", "18446744073709551621", None), // 5 + 2^64
    // The same low bytes as the literal, with the other sign.
    ("big_lit", r#""-251""#, None),
    ("big_lit", "true", None),
    ("big_lit_wide", "-36893488147419103232", Some("true")),
    ("big_lit_wide", "36893488147419103232", None),
    ("big_lit_wide", "4685472994722226110464", None),
    ("big_lit_field", r#"{"v":5}"#, Some("true")),
    ("big_lit_union", "5", Some("bigint")),
    // Map keys with non-string literal types.
    ("int_keys", r#"{"1":"a","2":"b"}"#, Some("a")),
    ("int_keys", r#"{"3":"a"}"#, None),
    ("bool_keys", r#"{"true":"a"}"#, Some("a")),
    ("bool_keys", r#"{"false":"a"}"#, None),
    ("big_keys", r#"{"5":"a"}"#, Some("a")),
    ("big_keys", r#"{"6":"a"}"#, None),
    ("big_keys", r#"{"-251":"a"}"#, None),
    // A missing field whose type is nullable only through an alias.
    ("json_field", r#"{"name":"x"}"#, Some("none")),
    ("tree_field", r#"{"name":"x"}"#, Some("none")),
    // Bigint keys that are the same number: the last value wins.
    ("dup_keys", r#"{"1":"a","01":"b"}"#, Some("1 b")),
    (
        "dup_keys",
        r#"{"1":"a","36893488147419103232":"b","036893488147419103232":"c"}"#,
        Some("2 a"),
    ),
    // Rust-backed classes cannot be built from JSON.
    ("regex", "{}", None),
    ("regex_field", r#"{"name":"x","re":{}}"#, None),
    ("regex_union", "{}", Some("map")),
    // The union member that suits the value best, not the first that takes it.
    ("class_union", r#"{"x":1,"y":2}"#, Some("B 1 2")),
    ("class_union", r#"{"x":1}"#, Some("A 1")),
    ("float_or_int", "1", Some("int")),
    ("float_or_int", "1.0", Some("float")),
    ("bigint_or_int", "1", Some("int")),
    ("float_or_bigint", "99999999999999999999", Some("bigint")),
    ("string_or_enum", r#""Red""#, Some("enum")),
    ("string_or_enum", r#""Blue""#, Some("string")),
    ("map_or_class", r#"{"x":1}"#, Some("class")),
    ("map_or_class", r#"{"y":1}"#, Some("map")),
    ("class_or_map", r#"{"x":1,"y":2}"#, Some("map")),
    // A field typed by an associated type of the class's type argument.
    ("held", r#"{"item":3,"more":[1,2]}"#, Some("3 2")),
    ("enum_keys", r#"{"Red":1,"Green":2}"#, Some("2")),
    // Decoding text in the program, which builds no tree if it can.
    (
        "decode_held",
        r#""{\"item\":3,\"more\":[1,2]}""#,
        Some("3 2"),
    ),
    // Fields that share a key both read its last value.
    ("decode_shared", r#""{\"k\":1,\"k\":2}""#, Some("2 2")),
    // `1` and `01` are one key. The second `1` replaces the first in its
    // place, so `01` still comes last.
    (
        "decode_int_keys",
        r#""{\"1\":10,\"01\":20,\"1\":30}""#,
        Some("20"),
    ),
];

/// `(function, JSON for v, path of the bad value, why it is bad)`.
const ERRORS: &[(&str, &str, &str, &str)] = &[
    (
        "person",
        r#"{"friends":[{"friends":[],"id":1},{"friends":[],"id":true}],"id":2}"#,
        ".friends[1].id",
        "no union member matched: `int`: expected integer; `string`: expected string",
    ),
    (
        "people",
        r#"{"k":[{"friends":[]}]}"#,
        "[0]",
        "missing required field `id`",
    ),
    (
        "class_union",
        "5",
        "",
        "`A`: expected JSON object for class `A`, got 5",
    ),
    (
        "class_union",
        r#"{"x":"s"}"#,
        "",
        "`B`: expected integer at `.x`",
    ),
    (
        "dup_keys",
        r#"{"x":"a"}"#,
        "",
        "expected bigint map key, got `x`",
    ),
    (
        "held",
        r#"{"item":3,"more":[1,true]}"#,
        ".more[1]",
        "expected integer",
    ),
];

/// Runs every case through `run(function, json_args)` and reports all mismatches.
pub(crate) fn check_all(run: impl Fn(&str, &str) -> Output) {
    let mut failures = Vec::new();
    for (function, json, expected) in CASES {
        let out = run(function, &format!(r#"{{"v":{json}}}"#));
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        let ok = match expected {
            Some(text) => out.status.success() && stdout.trim() == *text,
            None => {
                out.status.code() == Some(2) && stderr.contains("invalid value for parameter `v`")
            }
        };
        if !ok {
            failures.push(format!(
                "{function} {json}: expected {expected:?}, got {:?}\n  stdout: {stdout}\n  stderr: {stderr}",
                out.status.code()
            ));
        }
    }
    for (function, json, path, why) in ERRORS {
        let out = run(function, &format!(r#"{{"v":{json}}}"#));
        let stderr = String::from_utf8_lossy(&out.stderr);
        if out.status.code() != Some(2) || !stderr.contains(path) || !stderr.contains(why) {
            failures.push(format!(
                "{function} {json}: expected `{why}` at `{path}`, got {stderr}"
            ));
        }
    }

    // Arguments too long to list. No float is as large as 1 with 400 zeros.
    let huge = format!("1{}", "0".repeat(400));
    let nested = |open: &str, leaf: &str, close: &str, depth| {
        format!("{}{leaf}{}", open.repeat(depth), close.repeat(depth))
    };
    for (function, json, runs) in [
        ("a_float", huge.clone(), false),
        ("a_float", format!("-{huge}"), false),
        // Naming a type and choosing a union member are not levels of nesting.
        ("int_tree", nested("[", "1", "]", 120), true),
        // Both classes take the same object, so trying each of them again at
        // every level would never end.
        ("either", nested(r#"{"x":"#, "1", "}", 60), true),
        ("either", nested(r#"{"x":"#, "true", "}", 60), false),
        ("int_tree", nested("[", "true", "]", 120), false),
    ] {
        let out = run(function, &format!(r#"{{"v":{json}}}"#));
        if out.status.code() != Some(if runs { 0 } else { 2 }) {
            failures.push(format!(
                "{function} {json}: got {:?}, {}",
                out.status.code(),
                String::from_utf8_lossy(&out.stderr)
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A `FromJson` override, in every kind of place that can hold one.
pub(crate) const HOOKS_SOURCE: &str = r#"
class Hook {
  id: int,
  implements baml.FromJson {
    function from_json(j: baml.json.json) -> Self throws baml.json.DecodeError {
      let base: Hook = baml._from_json_structural_default<Hook>(j);
      baml.io.println(`hook ${base.id}`);
      if (base.id == 13) { throw baml.json.DecodeError { message: "unlucky", path: "" } };
      Hook { id: base.id + 100 }
    }
  }
}
class All { a: Hook, l: Hook[], m: map<string, Hook>, t: (int, Hook), n: Hook?, last: int }
function all(v: All) -> string { baml.json.stringify(v) }
function int_keys(v: map<int, Hook>) -> string { baml.json.stringify(v) }
function int_key_maps(v: map<int, Hook>[]) -> string { baml.json.stringify(v) }
function union(v: Hook[] | Hook | string) -> string { baml.json.stringify(v) }
"#;

pub(crate) const HOOKS_FUNCTIONS: &[&str] = &["all", "int_keys", "int_key_maps", "union"];

/// `(function, JSON for v, ids the hook saw in order, output or error text)`.
type HookCase = (
    &'static str,
    &'static str,
    &'static [i64],
    Result<&'static str, &'static str>,
);
const HOOK_CASES: &[HookCase] = &[
    (
        "all",
        r#"{"a":{"id":1},"l":[{"id":2},{"id":3}],"m":{"k":{"id":4}},"t":[9,{"id":5}],"n":{"id":6},"last":0}"#,
        &[1, 2, 3, 4, 5, 6],
        Ok(
            r#"{"a":{"id":101},"l":[{"id":102},{"id":103}],"m":{"k":{"id":104}},"t":[9,{"id":105}],"n":{"id":106},"last":0}"#,
        ),
    ),
    // The hooks before a bad value run, and one that throws comes first.
    (
        "all",
        r#"{"a":{"id":1},"l":[],"m":{},"t":[9,{"id":5}],"n":null,"last":"x"}"#,
        &[1, 5],
        Err(".last"),
    ),
    (
        "all",
        r#"{"a":{"id":1},"l":[{"id":13}],"m":{},"t":[9,{"id":5}],"n":null,"last":"x"}"#,
        &[1, 13],
        Err("unlucky"),
    ),
    // Keys that are one number: every value is decoded, the last one stays.
    (
        "int_keys",
        r#"{"1":{"id":1},"01":{"id":2},"2":{"id":3}}"#,
        &[1, 2, 3],
        Ok(r#"{"1":{"id":102},"2":{"id":103}}"#),
    ),
    (
        "int_keys",
        r#"{"1":{"id":1},"1":{"id":2}}"#,
        &[2],
        Ok(r#"{"1":{"id":102}}"#),
    ),
    (
        "int_key_maps",
        r#"[{"1":{"id":1},"01":{"id":2},"001":{"id":3},"2":{"id":4}},{"2":{"id":5},"1":{"id":6},"02":{"id":7}}]"#,
        &[1, 2, 3, 4, 5, 6, 7],
        Ok(r#"[{"1":{"id":103},"2":{"id":104}},{"2":{"id":107},"1":{"id":106}}]"#),
    ),
    // A hook runs once, after its union member is chosen.
    (
        "union",
        r#"[{"id":1},{"id":2}]"#,
        &[1, 2],
        Ok(r#"[{"id":101},{"id":102}]"#),
    ),
    ("union", r#"{"id":4}"#, &[4], Ok(r#"{"id":104}"#)),
    (
        "union",
        r#"[{"id":1},{"id":"x"}]"#,
        &[],
        Err("no union member matched"),
    ),
];

/// Runs every hook case through `run(function, json_args)`.
pub(crate) fn check_hooks(run: impl Fn(&str, &str) -> Output) {
    let mut failures = Vec::new();
    for (function, json, hooks, expected) in HOOK_CASES {
        let out = run(function, &format!(r#"{{"v":{json}}}"#));
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        let mut want: Vec<_> = hooks.iter().map(|id| format!("hook {id}")).collect();
        let ok = match expected {
            Ok(text) => {
                want.push((*text).to_owned());
                out.status.success()
            }
            Err(text) => out.status.code() == Some(2) && stderr.contains(text),
        };
        if !ok || !stdout.lines().eq(want.iter().map(String::as_str)) {
            failures.push(format!(
                "{function} {json}: expected {want:?} and {expected:?}\n  stdout: {stdout}\n  stderr: {stderr}"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
