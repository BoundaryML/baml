//! `baml.fs`. Every call runs in an empty directory of its own.

use crate::{Program, WASM, json, prints, throws};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
function write_read(path: string, text: string) -> string {
    baml.fs.write(path, text);
    baml.fs.read(path)
}
function read(path: string) -> string { baml.fs.read(path) }
"#,
    own_hooks: false,
    rows: &[
        json!(
            "write_read",
            r#"{"path":"a.txt","text":"hi"}"#,
            prints("hi")
        ),
        json!(
            "write_read",
            r#"{"path":"no/such/a.txt","text":"hi"}"#,
            prints("hi")
        )
        .known(WASM, throws("ENOENT"), "does not create missing folders"),
        json!("read", r#"{"path":"a.txt"}"#, throws("a.txt")),
    ],
};
