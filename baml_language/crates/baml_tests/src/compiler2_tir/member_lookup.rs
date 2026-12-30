//! Member accesses that are rejected, one test per rule. What a member access
//! that is accepted resolves to is pinned by the caret fixtures in
//! `type_spec/fixtures/`.

use super::support::make_db;
use crate::engine::TestDbExt;

/// Checks that `source` is rejected with exactly `expected`, each a
/// diagnostic's code and message.
#[track_caller]
fn assert_rejected(source: &str, expected: &[&str]) {
    let mut db = make_db();
    db.file("test.baml", source);
    let actual: Vec<String> = baml_db::collect_compiler2_diagnostics(&db)
        .iter()
        .map(|diag| format!("{} {}", diag.id.code(), diag.message_with_primary_label()))
        .collect();
    assert_eq!(actual, expected);
}

const SELFLESS_MAKE: &str = "E0001 method `make` on interface `Maker` has no `self` receiver, so \
     it cannot be called on a value — qualify the type instead: \
     `(SomeImplementor as Maker).make(...)`";

/// The receiver's type is settled only after the call, by `x.push`.
#[test]
fn selfless_method_on_a_receiver_still_being_inferred() {
    assert_rejected(
        r#"
interface Maker { function make(n: int) -> int throws never }
implement<T> Maker for T[] { function make(n: int) -> int throws never { n } }
function f() -> int throws never {
    let x = [];
    let made = x.make(7);
    x.push("a");
    made
}
"#,
        &[SELFLESS_MAKE],
    );
}

#[test]
fn selfless_method_on_default() {
    assert_rejected(
        r#"
interface Maker {
    function make() -> string throws never { "made" }
    function describe(self) -> string throws never
}
class Box {
    implements Maker {
        function describe(self) -> string throws never { default.make() }
    }
}
"#,
        &[SELFLESS_MAKE],
    );
}

/// `default` is `self` seen as the interface, so a method without one has no
/// `default` either.
#[test]
fn default_in_a_selfless_method() {
    assert_rejected(
        r#"
interface Shape {
    function label(self) -> string throws never { "shape" }
    function kind() -> string throws never
}
class Box {
    implements Shape {
        function kind() -> string throws never { default.label() }
    }
}
"#,
        &["E0003 unresolved name: `default.label`"],
    );
}

#[test]
fn calling_a_field_an_interface_also_declares() {
    assert_rejected(
        r#"
interface Shape { x: () -> int throws never }
class Box {
    x: () -> int throws never
    implements Shape {}
}
function read(c: Box) -> int throws never { (c.x)() }
function call(c: Box) -> int throws never { c.x() }
"#,
        &[
            "E0001 calling a function-valued member requires parentheses: use `(obj.f)(...)` or `(t.0)(...)`",
        ],
    );
}

/// The interface fields are out of the running, the interface methods are not:
/// a class's own method does not settle a clash between two of those.
#[test]
fn own_method_with_two_interface_methods_and_fields() {
    assert_rejected(
        r#"
interface M1 { function x(self) -> int throws never }
interface M2 { function x(self) -> int throws never }
interface F1 { x: int }
interface F2 { x: int }
class Box {
    y: int
    function x(self) -> int throws never { 0 }
    implements M1 { function x(self) -> int throws never { 1 } }
    implements M2 { function x(self) -> int throws never { 2 } }
    implements F1 { x as y }
    implements F2 { x as y }
}
function f(a: Box) -> int throws never { a.x() }
"#,
        &[
            "E0121 method `x` on class `Box` is declared by multiple interfaces: `M1`, `M2`; \
             unqualified calls will be ambiguous — use obj.upcast<M1>().x() or obj.upcast<M2>().x()",
        ],
    );
}

/// `2.bump()` is `3`, which is not a `1 | 2`.
#[test]
fn self_of_a_literal_union_is_its_base_type() {
    assert_rejected(
        r#"
interface Bump { function bump(self) -> Self throws never }
implement Bump for int { function bump(self) -> int throws never { self + 1 } }
function f(x: 1 | 2) -> int throws never { x.bump() }
function g(x: 1 | 2) -> 1 | 2 throws never { x.bump() }
"#,
        &["E0001 mismatched types: expected `1 | 2`, found `int`"],
    );
}

/// Arms that pin an associated type differently share no view.
#[test]
fn union_arms_with_conflicting_pins() {
    assert_rejected(
        r#"
interface Source { type Item  function item(self) -> Self.Item throws never }
function f(x: Source<Item = int> | Source<Item = string>) -> int | string throws never {
    x.item()
}
"#,
        &[
            "E0007 type `Source<Item = int> | Source<Item = string>` has no member `item`: its \
             members implement no common interface that declares `item`",
        ],
    );
}
