//! Environment variables, standard input, URLs, times and random numbers.

use crate::{Program, json, prints};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
function env(name: string) -> string { baml.env.get(name) ?? "unset" }
function has_env(name: string) -> bool { baml.env.get(name) != null }
function ask() -> string { baml.io.input(null) }
function ask_six() -> string {
    let lines = "";
    for (let i in [1, 2, 3, 4, 5, 6]) { lines += `[${baml.io.input(null)}]`; }
    lines
}
function ask_at_once() -> string {
    let pair = scope {
        let a = spawn { baml.io.input(null) };
        let b = spawn { baml.io.input(null) };
        (await a, await b)
    };
    let first = pair.0;
    let second = pair.1;
    // The two reads may start in either order.
    if (first < second) { `${first}|${second}` } else { `${second}|${first}` }
}

function file_url(path: string) -> string { baml.url.from_file_path(path).as_str() }
function url_path(url: string) -> string { baml.url.parse(url).to_file_path() }
function random(n: int) -> string { baml.random.ChaCha20.new(seed = uint8array.zeroes(32)).upcast<baml.random.Rng>().random(n).to_hex() }
function to_zone(s: string, zone: string) -> int {
    let o = baml.time.TimeZoneOffset.from_timezone(zone, baml.time.Instant.parse(s));
    o.hours() * 60 + o.minutes()
}
"#,
    rows: &[
        json!("env", r#"{"name":"PARITY_VALUE"}"#, prints("é=1")).env(&[("PARITY_VALUE", "é=1")]),
        json!("env", r#"{"name":"PARITY_VALUE"}"#, prints("unset")),
        json!("ask", "{}", prints("one")).stdin("one\ntwo\n"),
        json!("ask_six", "{}", prints("[a\r][b][][c d][é][]")).stdin("a\r\r\nb\n\nc d\r\né"),
        json!("ask_six", "{}", prints("[][][][][][]")),
        json!("ask_at_once", "{}", prints("one|two")).stdin("one\ntwo\n"),
        json!("env", r#"{"name":"TZ"}"#, prints("unset")),
        json!("has_env", r#"{"name":"TZ"}"#, prints("false")),
        json!(
            "file_url",
            r#"{"path":"/a b/c"}"#,
            prints("file:///a%20b/c")
        )
        .on_unix(),
        json!("url_path", r#"{"url":"file:///a%20b"}"#, prints("/a b")).on_unix(),
        json!(
            "to_zone",
            r#"{"s":"2026-07-01T00:00:00Z","zone":"America/New_York"}"#,
            prints("-240")
        ),
        json!("random", r#"{"n":4}"#, prints("76b8e0ad")),
    ],
};
