//! Reading JSON into maps whose keys are enums with their own `Equals`.

use crate::{Program, json, prints};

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
function by_shade_or_name(m: map<Shade | string, int>) -> int { m[Shade.Dark] }
function count_by_shade_or_name(m: map<Shade | string, int>) -> int { m.length() }
function by_plain(m: map<Plain, int>) -> int { m[Plain.Two] }
function decode_by_shade() -> int { baml.json.decode<map<Shade, int>>("{\"Dark\":2}")[Shade.Dark] }

enum Level { Low, High, Top }
implements baml.ops.Equals for Level {
    // `High` and `Top` are the same key.
    function eq(self, other: Self) -> bool { (self is Level.Low) == (other is Level.Low) }
    function hash(self, state: baml.hash.Hasher) -> void { baml.ops.Equals.hash(self is Level.Low, state) }
}
class Levels { nested: map<Level, map<Shade, int>>[], name: string }
class Upper { v: int }
implements baml.FromJson for Upper {
    function from_json(j: baml.json.json) -> Self throws baml.json.DecodeError { Upper { v: 10 * baml.json.to<int>(j) } }
}
function by_level(m: map<Level, int>) -> string { `${m} ${m[Level.Low]} ${m[Level.High]} ${m[Level.Top]}` }
function by_level_nested(l: Levels) -> int { l.nested[0][Level.Top][Shade.Dark] }
function by_level_union(m: map<Level, int> | string) -> int {
    match (m) { let m: map<Level, int> => m[Level.Top], let s: string => 0 }
}
function by_level_override(m: map<Level, Upper>) -> string { `${m[Level.High].v} ${m.length()}` }
"#,
    rows: &[
        json!("by_shade", r#"{"m":{"Dark":2}}"#, prints("2")),
        json!("by_shade", r#"{"m":{"Light":1,"Dark":2}}"#, prints("2")),
        json!("by_shade_or_name", r#"{"m":{"Light":1,"other":3,"Dark":2}}"#, prints("2")),
        json!("decode_by_shade", "{}", prints("2")),
        json!("count_by_shade_or_name", r#"{"m":{"other":2}}"#, prints("1")),
        // Keys that are equal become one entry, which holds the last value.
        json!("by_level", r#"{"m":{"High":1,"Low":2,"Top":3}}"#, prints("{High: 3, Low: 2} 2 3 3")),
        json!("by_level_nested", r#"{"l":{"nested":[{"High":{"Light":1,"Dark":4}}],"name":"x"}}"#, prints("4")),
        json!("by_level_union", r#"{"m":{"High":5}}"#, prints("5")),
        json!("by_level_override", r#"{"m":{"Low":3,"High":1,"Top":2}}"#, prints("20 2")),
        json!("by_plain", r#"{"m":{"Two":2}}"#, prints("2")),
    ],
};
