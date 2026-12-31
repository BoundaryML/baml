//! Reading JSON into maps whose keys are enums with their own `Equals`.

use crate::{Program, json, prints, refuses, throws};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
enum Shade { Light, Dark }
implements baml.ops.Equals for Shade {
    function eq(self, other: Self) -> bool { shade_name(self) == shade_name(other) }
    function hash(self, state: baml.hash.Hasher) -> void { baml.ops.Equals.hash("same", state) }
}
enum Plain { One, Two }

function shade_name(s: Shade) -> string { match (s) { Shade.Light => "Light", Shade.Dark => "Dark" } }
function by_shade(m: map<Shade, int>) -> int { m[Shade.Dark] }
function by_shade_or_name(m: map<Shade | string, int>) -> int { m.length() }
function by_plain(m: map<Plain, int>) -> int { m[Plain.Two] }
function decode_by_shade() -> int { baml.json.decode<map<Shade, int>>("{\"Dark\":2}")[Shade.Dark] }
"#,
    rows: &[
        // The map cannot call the key's own hash, and would lose the key.
        json!("by_shade", r#"{"m":{"Dark":2}}"#, refuses("its own `baml.ops.Equals`")),
        json!("by_shade_or_name", r#"{"m":{"Dark":2}}"#, refuses("its own `baml.ops.Equals`")),
        json!("decode_by_shade", "{}", throws("its own `baml.ops.Equals`")),
        json!("by_shade_or_name", r#"{"m":{"other":2}}"#, prints("1")),
        json!("by_plain", r#"{"m":{"Two":2}}"#, prints("2")),
    ],
};
