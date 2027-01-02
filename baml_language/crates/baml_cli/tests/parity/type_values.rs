//! `reflect.Type` values: equality, hash and printed name.

use crate::{Program, argv, prints};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
type A = int | A[];
type B = int | B[];

function hash_of(x: unknown) -> int {
    let h = baml.hash.DefaultHasher.new();
    baml.ops.Equals.hash(x, h);
    h.finish()
}
function check(a: unknown, b: unknown) -> string {
    let m: map<unknown, int> = {};
    m[a] = 1;
    m[b] = 2;
    `${a == b} ${m.length()} ${hash_of(a) == hash_of(b)}`
}

function union_order() -> string { check(reflect.Type.of<int | string>(), reflect.Type.of<string | int>()) }
function alias_and_alias() -> string { check(reflect.Type.of<A>(), reflect.Type.of<B>()) }
function alias_and_body() -> string { check(reflect.Type.of<A>(), reflect.Type.of<int | A[]>()) }
function different() -> string { check(reflect.Type.of<int[]>(), reflect.Type.of<string[]>()) }
function hash_number() -> int { hash_of(reflect.Type.of<int[]>()) }
function bigint_hash_number() -> int { hash_of(reflect.Type.of<5n>()) }
function filled<T extends baml._CloneInto<T>>(v: T) -> T[] { baml.Array.filled(2, v) }
function filled_types() -> string {
    let a: int[] = baml.Array.filled(3, 0);
    `${reflect.Type.of_value(a)} ${reflect.Type.of_value(filled("x"))}`
}
function names() -> string { `${reflect.Type.of<string | int>()}, ${reflect.Type.of<A>()}` }
"#,
    rows: &[
        // Whether two types are equal, how many map entries they make, and
        // whether they hash alike.
        argv("union_order", &[], prints("true 1 true")),
        argv("alias_and_alias", &[], prints("true 1 true")),
        argv("alias_and_body", &[], prints("true 1 true")),
        argv("different", &[], prints("false 2 false")),
        // The number itself is arbitrary, but every target must agree on it.
        argv("hash_number", &[], prints("-8613074145708461765")),
        argv("bigint_hash_number", &[], prints("1940518864407010442")),
        argv("filled_types", &[], prints("int[] string[]")),
        // A type prints as it was written.
        argv("names", &[], prints("string | int, type_values.A")),
    ],
};
