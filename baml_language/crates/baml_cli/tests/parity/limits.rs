//! Sizes and depths that a 32-bit target could get wrong.

use crate::{Program, WASM, json, prints, throws};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
function semaphore(n: int) -> int { baml.sync.Semaphore.new(n).capacity() }
function zeroes(n: int) -> string { uint8array.zeroes(n).length().to_string() catch (e) { baml.panics.AllocFailure => "AllocFailure", baml.errors.InvalidArgument => "InvalidArgument" } }
function depth(n: int) -> int { if (n == 0) { 0 } else { 1 + depth(n - 1) } }
function at(i: int) -> int { [1, 2, 3].at(i) ?? -1 }
function slice(from: int, to: int) -> string { "abc".slice(from, to) }
"#,
    rows: &[
        json!("semaphore", r#"{"n":4294967296}"#, prints("4294967296")).known(
            WASM,
            prints("4294967295"),
            "stops at the largest 32-bit number",
        ),
        json!(
            "zeroes",
            r#"{"n":1125899906842624}"#,
            prints("AllocFailure")
        )
        .known(
            WASM,
            prints("InvalidArgument"),
            "takes a size over 32 bits for a negative one",
        ),
        json!("depth", r#"{"n":2000}"#, prints("2000")),
        json!("depth", r#"{"n":2500}"#, prints("2500")).known(
            WASM,
            throws("StackOverflow"),
            "has a smaller stack",
        ),
        json!("at", r#"{"i":4294967297}"#, prints("-1")),
        json!("at", r#"{"i":-4294967295}"#, prints("-1")),
        json!("slice", r#"{"from":0,"to":4294967298}"#, prints("abc")),
    ],
};
