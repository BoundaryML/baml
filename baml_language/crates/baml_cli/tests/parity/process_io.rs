//! Command-line flags, environment variables and standard input.

use crate::{Program, WASM, argv, json, prints, refuses, throws};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
function add(a: int, b: int = 2) -> int { a + b }
function env(name: string) -> string { baml.env.get(name) ?? "unset" }
function ask() -> string { baml.io.input(null) }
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
        json!("ask", "{}", prints("one")).stdin("one\ntwo\n").known(
            WASM,
            throws("HostUnavailable"),
            "does not read stdin under Node",
        ),
    ],
};
