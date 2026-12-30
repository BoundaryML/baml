//! `file:` URLs and `baml.path` under the Unix rules.

use crate::{Program, json, prints, throws};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
function to_url(path: string) -> string { baml.url.from_file_path(path).as_str() }
function to_path(url: string) -> string { baml.url.parse(url).to_file_path() }
function absolute(path: string, base: string) -> string { baml.path.absolute(path, base = base) }
function is_absolute(path: string) -> bool { baml.path.is_absolute(path) }
"#,
    own_hooks: true,
    rows: &[
        json!("to_url", r#"{"path":"/a b/é#?%.txt"}"#, prints("file:///a%20b/%C3%A9%23%3F%25.txt")),
        json!("to_url", r#"{"path":"/a/../b"}"#, prints("file:///a/../b")),
        json!("to_url", r#"{"path":"/"}"#, prints("file:///")),
        json!("to_url", r#"{"path":"rel"}"#, throws("rel")),
        json!("to_path", r#"{"url":"file:///a%20b/%C3%A9"}"#, prints("/a b/é")),
        json!("to_path", r#"{"url":"file://localhost/x"}"#, prints("/x")),
        json!("to_path", r#"{"url":"file://host/x"}"#, throws("baml.url.Error")),
        json!("to_path", r#"{"url":"https://a/b"}"#, throws("baml.url.Error")),
        json!("to_path", r#"{"url":"file:///%FF"}"#, throws("baml.url.Error")),
        json!("absolute", r#"{"path":"a/./b//c/","base":"/r"}"#, prints("/r/a/b/c/")),
        json!("absolute", r#"{"path":"../x","base":"/r"}"#, prints("/r/../x")),
        json!("absolute", r#"{"path":"//a/b","base":"/r"}"#, prints("//a/b")),
        json!("absolute", r#"{"path":"","base":""}"#, throws("baml.errors.Io")),
        json!("is_absolute", r#"{"path":"/a"}"#, prints("true")),
        json!("is_absolute", r#"{"path":"a"}"#, prints("false")),
    ],
};
