//! Equality of values that carry their type arguments, however each type was
//! spelled. `is` checks and `baml.reflect` can make wasm link the canonical type
//! comparison by another path, so this program must not use them.

use crate::{Program, argv, json, prints};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
class Box<T> { value: T }
function mk<T>(value: T) -> Box<T> { Box<T> { value: value } }

function union_order(a: int, b: int) -> bool { mk<int | string>(a) == mk<string | int>(b) }
function same_type(a: int, b: int) -> bool { mk<int | string>(a) == mk<int | string>(b) }

class Tag<T> { n: int }
function tag<T>() -> Tag<T> { Tag<T> { n: 1 } }

interface Shape { function area(self) -> int throws never; }
class Sq {
    s: int,
    implements Shape { function area(self) -> int throws never { self.s } }
}
enum Color { Red, Blue }
type A = int | A[];
type B = int | B[];

function check(a: unknown, b: unknown) -> string {
    let m: map<unknown, int> = {};
    m[a] = 1;
    m[b] = 2;
    `${a == b} ${m.length()}`
}
function same<T>(x: T) -> T { x }

function nested_union_order() -> string { check(tag<(int | string)[]>(), tag<(string | int)[]>()) }
function bool_literals() -> string { check(tag<true | false>(), tag<bool>()) }
function literal_in_its_base() -> string { check(tag<"a" | string>(), tag<string>()) }
function enum_variants() -> string { check(tag<Color.Red | Color.Blue>(), tag<Color>()) }
function class_in_its_interface() -> string { check(tag<Sq | Shape>(), tag<Shape>()) }
function alias_and_body() -> string { check(tag<A>(), tag<int | A[]>()) }
function alias_and_alias() -> string { check(tag<A>(), tag<B>()) }
function different() -> string { check(tag<int>(), tag<string>()) }
function different_unions() -> string { check(tag<int | string>(), tag<int | bool>()) }
function functions() -> string { check(same<int | string>, same<string | int>) }
function different_functions() -> string { check(same<int | string>, same<int | bool>) }
"#,
    own_hooks: false,
    rows: &[
        json!("union_order", r#"{"a":1,"b":1}"#, prints("true")),
        json!("union_order", r#"{"a":1,"b":2}"#, prints("false")),
        json!("same_type", r#"{"a":1,"b":1}"#, prints("true")),
        // Whether two values are equal, and how many map entries they make.
        argv("nested_union_order", &[], prints("true 1")),
        argv("bool_literals", &[], prints("true 1")),
        argv("literal_in_its_base", &[], prints("true 1")),
        argv("enum_variants", &[], prints("true 1")),
        argv("class_in_its_interface", &[], prints("true 1")),
        argv("alias_and_body", &[], prints("true 1")),
        argv("alias_and_alias", &[], prints("true 1")),
        argv("different", &[], prints("false 2")),
        argv("different_unions", &[], prints("false 2")),
        argv("functions", &[], prints("true 1")),
        argv("different_functions", &[], prints("false 2")),
    ],
};
