//! `baml.fs`, `baml.glob` and `baml.archive`. Every call runs in an empty
//! directory of its own. `baml_tests/baml_src/fs` has the detailed tests.

use crate::{Program, json, prints, throws};

pub(crate) const PROGRAM: Program = Program {
    source: r##"
function write_read(path: string, text: string) -> string {
    baml.fs.write(path, text);
    baml.fs.read(path)
}
function read(path: string) -> string { baml.fs.read(path) }
function remove_all(path: string) -> string {
    baml.fs.remove_dir_all(path);
    "removed"
}
function atomic_keeps_executable(path: string) -> bool {
    baml.fs.write(path, "old");
    baml.fs.chmod(path, 0o755);
    baml.fs.write_atomic(path, b"new");
    baml.fs.metadata(path).is_executable
}
function scan(files: string[], pattern: string) -> string {
    for (let file in files) {
        baml.fs.write(file, "");
    }
    baml.glob.new(pattern).scan(".").join(" ")
}
function unpack(base64: string, destination: string) -> string {
    baml.archive.extract(uint8array.from_base64(base64), "zip", destination);
    baml.fs.read(`${destination}/dir/x.txt`)
}
"##,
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
        ),
        json!("read", r#"{"path":"a.txt"}"#, throws("a.txt")),
        json!("remove_all", r#"{"path":"missing"}"#, prints("removed")),
        json!("atomic_keeps_executable", r#"{"path":"a"}"#, prints("true")),
        json!("scan", r#"{"files":["b/2","a","b/1"],"pattern":"**"}"#, prints("a b/1 b/2")),
        json!(
            "unpack",
            r#"{"base64":"UEsDBBQAAAAAAAAAIQCGphA2BQAAAAUAAAAJAAAAZGlyL3gudHh0aGVsbG9QSwECFAMUAAAAAAAAACEAhqYQNgUAAAAFAAAACQAAAAAAAAAAAAAApAEAAAAAZGlyL3gudHh0UEsFBgAAAAABAAEANwAAACwAAAAAAA==","destination":"new/out"}"#,
            prints("hello")
        ),
        json!("unpack", r#"{"base64":"","destination":""}"#, throws("destination path cannot be empty")),
    ],
};
