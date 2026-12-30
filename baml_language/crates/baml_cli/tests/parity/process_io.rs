//! Command-line flags, environment variables and standard input.

use crate::{Program, WASM, argv, json, prints, refuses};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
function add(a: int, b: int = 2) -> int { a + b }
function env(name: string) -> string { baml.env.get(name) ?? "unset" }
function ask() -> string { baml.io.input(null) }
function ask_six() -> string {
    let lines = "";
    for (let i in [1, 2, 3, 4, 5, 6]) { lines += `[${baml.io.input(null)}]`; }
    lines
}
function ask_at_once() -> string {
    let a = spawn { baml.io.input(null) };
    let b = spawn { baml.io.input(null) };
    let first = await a;
    let second = await b;
    // The two reads may start in either order.
    if (first < second) { `${first}|${second}` } else { `${second}|${first}` }
}
"#,
    own_hooks: false,
    rows: &[
        argv("add", &["--a", "1"], prints("3")),
        argv("add", &["--a=1", "--b", "-5"], prints("-4")),
        argv(
            "add",
            &["--a", "x"],
            refuses("error: invalid value for `--a`: expected integer"),
        )
        .known(
            WASM,
            refuses("invalid value for `--a`: expected integer"),
            "leaves out `error: `",
        ),
        json!("env", r#"{"name":"PARITY_VALUE"}"#, prints("é=1")).env(&[("PARITY_VALUE", "é=1")]),
        json!("env", r#"{"name":"PARITY_VALUE"}"#, prints("unset")),
        json!("ask", "{}", prints("one")).stdin("one\ntwo\n"),
        json!("ask_six", "{}", prints("[a\r][b][][c d][é][]"))
            .stdin("a\r\r\nb\n\nc d\r\né"),
        json!("ask_six", "{}", prints("[][][][][][]")),
        json!("ask_at_once", "{}", prints("one|two")).stdin("one\ntwo\n"),
    ],
};
