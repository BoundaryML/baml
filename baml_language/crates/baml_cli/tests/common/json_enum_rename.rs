//! One program and one table of calls for enum variants renamed in JSON, run
//! by `pack_native_e2e` natively and by `wasm_differential_e2e` on wasm. The
//! program has no custom JSON hooks, so wasm links only its small JSON codec.

use std::process::Command;

const PROGRAM: &str = r#"
enum Color {
    @baml.json.Rename(key = "red")
    Red,
    Green,
    @sap.Alias(name = "azure")
    Blue,
    // Each of these two goes by the other's declared name.
    @baml.json.Rename(key = "Down")
    Up,
    @baml.json.Rename(key = "Up")
    Down,
    @sap.Alias(name = "both_alias") @baml.json.Rename(key = "both_json")
    Both,
}

class Paint {
    color: Color,
    maybe: Color?,
    either: int | Color,
    only: Color.Red,
    by_color: map<Color, int>,
}

function echo(c: Color) -> Color { c }

function declared(c: Color) -> string {
    match (c) {
        Color.Red => "Red",
        Color.Green => "Green",
        Color.Blue => "Blue",
        Color.Up => "Up",
        Color.Down => "Down",
        Color.Both => "Both",
    }
}

function echo_only(c: Color.Red) -> Color.Red { c }

function echo_down(c: Color.Down) -> Color.Down { c }

function echo_union(c: int | Color) -> int | Color { c }

function echo_map(m: map<Color, int>) -> map<Color, int> { m }

function echo_only_map(m: map<Color.Red, int>) -> map<Color.Red, int> { m }

function echo_paint(p: Paint) -> Paint { p }

function stringify(c: Color) -> string { baml.json.stringify([c]) }

function decode(s: string) -> string { declared(baml.json.decode<Color>(s)) }
"#;

const FUNCTIONS: &[&str] = &[
    "echo",
    "declared",
    "echo_only",
    "echo_down",
    "echo_union",
    "echo_map",
    "echo_only_map",
    "echo_paint",
    "stringify",
    "decode",
];

/// `(function, --json-args, Ok(stdout) or Err(text in stderr))`.
type Case = (
    &'static str,
    &'static str,
    Result<&'static str, &'static str>,
);

const CASES: &[Case] = &[
    // A variant goes by its rename, and not by its declared name.
    ("echo", r#"{"c":"red"}"#, Ok(r#""red""#)),
    (
        "echo",
        r#"{"c":"Red"}"#,
        Err("unknown variant `Red` for enum `Color`"),
    ),
    ("echo", r#"{"c":"Green"}"#, Ok(r#""Green""#)),
    // An alias is a name for models, not for JSON.
    ("echo", r#"{"c":"Blue"}"#, Ok(r#""Blue""#)),
    (
        "echo",
        r#"{"c":"azure"}"#,
        Err("unknown variant `azure` for enum `Color`"),
    ),
    ("echo", r#"{"c":"both_json"}"#, Ok(r#""both_json""#)),
    (
        "echo",
        r#"{"c":"both_alias"}"#,
        Err("unknown variant `both_alias` for enum `Color`"),
    ),
    // A rename that is another variant's declared name.
    ("declared", r#"{"c":"Up"}"#, Ok("Down")),
    ("declared", r#"{"c":"Down"}"#, Ok("Up")),
    // Single-variant types.
    ("echo_only", r#"{"c":"red"}"#, Ok(r#""red""#)),
    (
        "echo_only",
        r#"{"c":"Red"}"#,
        Err("unknown variant `Red` for enum `Color`"),
    ),
    (
        "echo_only",
        r#"{"c":"Green"}"#,
        Err("expected enum variant `Red`"),
    ),
    ("echo_down", r#"{"c":"Up"}"#, Ok(r#""Up""#)),
    (
        "echo_down",
        r#"{"c":"Down"}"#,
        Err("expected enum variant `Down`"),
    ),
    // Inside unions, map keys and classes.
    ("echo_union", r#"{"c":"red"}"#, Ok(r#""red""#)),
    (
        "echo_union",
        r#"{"c":"Red"}"#,
        Err("invalid value for parameter `c`"),
    ),
    (
        "echo_map",
        r#"{"m":{"red":1,"Up":2}}"#,
        Ok(r#"{"red":1,"Up":2}"#),
    ),
    (
        "echo_map",
        r#"{"m":{"Red":1}}"#,
        Err("unknown variant `Red` for enum `Color`"),
    ),
    (
        "echo_map",
        r#"{"m":{"azure":1}}"#,
        Err("unknown variant `azure` for enum `Color`"),
    ),
    ("echo_only_map", r#"{"m":{"red":1}}"#, Ok(r#"{"red":1}"#)),
    (
        "echo_only_map",
        r#"{"m":{"Red":1}}"#,
        Err("unknown variant `Red` for enum `Color`"),
    ),
    (
        "echo_paint",
        r#"{"p":{"color":"red","maybe":"red","either":"red","only":"red","by_color":{"red":1}}}"#,
        Ok(r#"{"color":"red","maybe":"red","either":"red","only":"red","by_color":{"red":1}}"#),
    ),
    // `baml.json` inside the program uses the same names.
    ("stringify", r#"{"c":"red"}"#, Ok(r#"["red"]"#)),
    ("decode", r#"{"s":"\"red\""}"#, Ok("Red")),
    ("decode", r#"{"s":"\"Up\""}"#, Ok("Down")),
];

/// Builds the program with `build` (a `baml-cli build` command lacking its
/// `--file` and `-f` arguments), then makes every call with `run`.
pub(crate) fn check(mut build: Command, run: impl Fn() -> Command) {
    let dir = tempfile::tempdir().expect("tempdir");
    let src = dir.path().join("json_enum_rename.baml");
    std::fs::write(&src, PROGRAM).expect("write program");
    build.arg("--file").arg(&src);
    for function in FUNCTIONS {
        build.args(["-f", function]);
    }
    let built = build.output().expect("run baml-cli build");
    assert!(
        built.status.success(),
        "build failed:\n{}",
        String::from_utf8_lossy(&built.stderr)
    );

    let mut failures = Vec::new();
    for (function, args, expected) in CASES {
        let out = run()
            .args([function, "--json-args", args])
            .output()
            .expect("run built program");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        let ok = match expected {
            Ok(text) => out.status.success() && stdout.trim() == *text,
            Err(text) => !out.status.success() && stderr.contains(text),
        };
        if !ok {
            failures.push(format!(
                "{function} {args}: expected {expected:?}, got {}: {}{}",
                out.status,
                stdout.trim(),
                stderr.trim()
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
