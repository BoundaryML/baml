//! `file:` URLs and `baml.path` under the Unix rules, which a wasm
//! program follows on every host.

use crate::{Program, json, prints, throws};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
function to_url(path: string) -> string { baml.url.from_file_path(path).as_str() }
function to_path(url: string) -> string { baml.url.parse(url).to_file_path() }
function absolute(path: string, base: string) -> string { baml.path.absolute(path, base = base) }
function has_root(path: string) -> bool { baml.path.is_absolute(path) }
"#,
    rows: &[
        json!(
            "to_url",
            r#"{"path":"/a b/é#?%.txt"}"#,
            prints("file:///a%20b/%C3%A9%23%3F%25.txt")
        )
        .on_unix(),
        json!("to_url", r#"{"path":"/a/../b"}"#, prints("file:///a/../b")).on_unix(),
        json!("to_url", r#"{"path":"/"}"#, prints("file:///")).on_unix(),
        json!("to_url", r#"{"path":"rel"}"#, throws("rel")).on_unix(),
        json!(
            "to_path",
            r#"{"url":"file:///a%20b/%C3%A9"}"#,
            prints("/a b/é")
        )
        .on_unix(),
        json!("to_path", r#"{"url":"file://localhost/x"}"#, prints("/x")).on_unix(),
        json!(
            "to_path",
            r#"{"url":"file://host/x"}"#,
            throws("baml.url.Error")
        )
        .on_unix(),
        json!(
            "to_path",
            r#"{"url":"https://a/b"}"#,
            throws("baml.url.Error")
        )
        .on_unix(),
        json!(
            "to_path",
            r#"{"url":"file:///%FF"}"#,
            throws("baml.url.Error")
        )
        .on_unix(),
        json!(
            "absolute",
            r#"{"path":"a/./b//c/","base":"/r"}"#,
            prints("/r/a/b/c/")
        )
        .on_unix(),
        json!(
            "absolute",
            r#"{"path":"../x","base":"/r"}"#,
            prints("/r/../x")
        )
        .on_unix(),
        json!(
            "absolute",
            r#"{"path":"//a/b","base":"/r"}"#,
            prints("//a/b")
        )
        .on_unix(),
        json!(
            "absolute",
            r#"{"path":"","base":""}"#,
            throws("baml.errors.Io")
        )
        .on_unix(),
        json!("has_root", r#"{"path":"/a"}"#, prints("true")).on_unix(),
        json!("has_root", r#"{"path":"a"}"#, prints("false")).on_unix(),
    ],
};
