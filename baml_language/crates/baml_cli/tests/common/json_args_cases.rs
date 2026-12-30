//! One table of `--json-args` inputs run by both `pack_native_e2e` (the full
//! JSON decoder) and `pack_wasm_e2e` (the lean decoder that wasm programs
//! without JSON hooks link), so the two cannot drift apart unnoticed.

use std::process::Output;

pub(crate) const SOURCE: &str = r#"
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
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
