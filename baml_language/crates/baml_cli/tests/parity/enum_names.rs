//! The names enum variants go by in JSON.

use crate::{Program, json, prints, refuses};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
enum Color {
    @baml.json.Rename(key = "red")
    Red,
    Green,
    @sap.Alias(name = "azure")
    Blue,
    // Each of these two goes by the other's declared name.
    @baml.json.Rename(key = "Down")
    Up,
    @baml.json.Rename(key = "Up")
    Down,
    @sap.Alias(name = "both_alias") @baml.json.Rename(key = "both_json")
    Both,
}

class Paint {
    color: Color,
    maybe: Color?,
    either: int | Color,
    only: Color.Red,
    by_color: map<Color, int>,
}

function echo(c: Color) -> Color { c }

function declared(c: Color) -> string {
    match (c) {
        Color.Red => "Red",
        Color.Green => "Green",
        Color.Blue => "Blue",
        Color.Up => "Up",
        Color.Down => "Down",
        Color.Both => "Both",
    }
}

function echo_only(c: Color.Red) -> Color.Red { c }

function echo_down(c: Color.Down) -> Color.Down { c }

function echo_union(c: int | Color) -> int | Color { c }

function echo_map(m: map<Color, int>) -> map<Color, int> { m }

function echo_only_map(m: map<Color.Red, int>) -> map<Color.Red, int> { m }

function echo_paint(p: Paint) -> Paint { p }

function stringify(c: Color) -> string { baml.json.stringify([c]) }

function decode(s: string) -> string { declared(baml.json.decode<Color>(s)) }
"#,
    own_hooks: false,
    rows: &[
        // A variant goes by its rename, and not by its declared name.
        json!("echo", r#"{"c":"red"}"#, prints(r#""red""#)),
        json!("echo", r#"{"c":"Red"}"#, refuses("unknown variant `Red` for enum `Color`")),
        json!("echo", r#"{"c":"Green"}"#, prints(r#""Green""#)),
        // An alias is a name for models, not for JSON.
        json!("echo", r#"{"c":"Blue"}"#, prints(r#""Blue""#)),
        json!("echo", r#"{"c":"azure"}"#, refuses("unknown variant `azure` for enum `Color`")),
        json!("echo", r#"{"c":"both_json"}"#, prints(r#""both_json""#)),
        json!("echo", r#"{"c":"both_alias"}"#, refuses("unknown variant `both_alias` for enum `Color`")),
        // A rename that is another variant's declared name.
        json!("declared", r#"{"c":"Up"}"#, prints("Down")),
        json!("declared", r#"{"c":"Down"}"#, prints("Up")),
        // Single-variant types.
        json!("echo_only", r#"{"c":"red"}"#, prints(r#""red""#)),
        json!("echo_only", r#"{"c":"Red"}"#, refuses("unknown variant `Red` for enum `Color`")),
        json!("echo_only", r#"{"c":"Green"}"#, refuses("expected enum variant `Red`")),
        json!("echo_down", r#"{"c":"Up"}"#, prints(r#""Up""#)),
        json!("echo_down", r#"{"c":"Down"}"#, refuses("expected enum variant `Down`")),
        // Inside unions, map keys and classes.
        json!("echo_union", r#"{"c":"red"}"#, prints(r#""red""#)),
        json!("echo_union", r#"{"c":"Red"}"#, refuses("invalid value for parameter `c`")),
        json!("echo_map", r#"{"m":{"red":1,"Up":2}}"#, prints(r#"{"red":1,"Up":2}"#)),
        json!("echo_map", r#"{"m":{"Red":1}}"#, refuses("unknown variant `Red` for enum `Color`")),
        json!("echo_map", r#"{"m":{"azure":1}}"#, refuses("unknown variant `azure` for enum `Color`")),
        json!("echo_only_map", r#"{"m":{"red":1}}"#, prints(r#"{"red":1}"#)),
        json!("echo_only_map", r#"{"m":{"Red":1}}"#, refuses("unknown variant `Red` for enum `Color`")),
        json!("echo_paint", r#"{"p":{"color":"red","maybe":"red","either":"red","only":"red","by_color":{"red":1}}}"#, prints(r#"{"color":"red","maybe":"red","either":"red","only":"red","by_color":{"red":1}}"#)),
        // `baml.json` inside the program uses the same names.
        json!("stringify", r#"{"c":"red"}"#, prints(r#"["red"]"#)),
        json!("decode", r#"{"s":"\"red\""}"#, prints("Red")),
        json!("decode", r#"{"s":"\"Up\""}"#, prints("Down")),
    ],
};
