//! Environment variables, standard input, URLs, times and random numbers.

use crate::{Program, WASM, json, prints, throws};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
function env(name: string) -> string { baml.env.get(name) ?? "unset" }
function has_env(name: string) -> bool { baml.env.get(name) != null }
function ask() -> string { baml.io.input(null) }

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
        json!("ask", "{}", prints("one")).stdin("one\ntwo\n").known(
            WASM,
            throws("HostUnavailable"),
            "does not read stdin under Node",
        ),
        json!("has_env", r#"{"name":"TZ"}"#, prints("false")).known(
            WASM,
            prints("true"),
            "sets `TZ` to the host's time zone",
        ),
        json!(
            "file_url",
            r#"{"path":"/a b/c"}"#,
            prints("file:///a%20b/c")
        )
        .on_unix()
        .known(
            WASM,
            throws("file-path conversion is not supported"),
            "does not convert file paths",
        ),
        json!("url_path", r#"{"url":"file:///a%20b"}"#, prints("/a b"))
            .on_unix()
            .known(
                WASM,
                throws("file-path conversion is not supported"),
                "does not convert file paths",
            ),
        json!(
            "to_zone",
            r#"{"s":"2026-07-01T00:00:00Z","zone":"America/New_York"}"#,
            prints("-240")
        ),
        json!("random", r#"{"n":4}"#, prints("76b8e0ad")),
    ],
};
