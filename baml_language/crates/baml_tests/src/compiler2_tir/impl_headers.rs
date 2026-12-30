//! What an `implement` header and its methods may say.

use super::support::make_db;
use crate::engine::TestDbExt;

/// Every diagnostic of `source`: its code and message.
fn messages(source: &str) -> Vec<String> {
    let mut db = make_db();
    db.file("test.baml", source);
    baml_db::collect_compiler2_diagnostics(&db)
        .into_iter()
        .map(|diagnostic| {
            format!(
                "{} {}",
                diagnostic.code(),
                diagnostic.message_with_primary_label()
            )
        })
        .collect()
}

#[test]
fn the_orphan_rule_judges_the_type_an_alias_denotes() {
    let messages = messages(
        r#"
class Local {}
class Generic<T> { v: T }
type Name = Local
type Applied<T> = Generic<T>
type Number = int
type Same<T> = T

implement baml.ops.Add<int> for Name {
    type Output = int
    function add(self, rhs: int) -> int throws never { rhs }
}
implement<T> baml.ops.Add<int> for Applied<T> {
    type Output = int
    function add(self, rhs: int) -> int throws never { rhs }
}
implement baml.ops.Add<Name> for int {
    type Output = int
    function add(self, rhs: Local) -> int throws never { self }
}
implement baml.ops.Add<string> for Number {
    type Output = int
    function add(self, rhs: string) -> int throws never { self }
}
implement<T> baml.ops.Add<Local> for Same<T> {
    type Output = int
    function add(self, rhs: Local) -> int throws never { 1 }
}
"#,
    );
    let orphans: Vec<&String> = messages
        .iter()
        .filter(|message| message.starts_with("E0139"))
        .collect();
    assert_eq!(orphans.len(), 2, "{messages:#?}");
    assert!(orphans[0].contains("can only be implemented for a local type"));
    assert!(orphans[1].contains("before the uncovered parameter `T`"));
}

#[test]
fn a_header_argument_meets_the_bound_of_the_parameter_it_fills() {
    let messages = messages(
        r#"
interface Show { function show(self) -> string throws never }
interface Named { function name(self) -> string throws never }
interface Conv<X extends Show> {
    function conv(self, x: X) -> string throws never { x.show() }
}
class Holder<T extends Show> { v: T }
class Plain<T> { v: T }
class Silent {}

implement Show for int { function show(self) -> string throws never { "int" } }

class Good { implements Conv<int> {} }
implement<T extends Show> Conv<T> for Holder<T> {}
implement<T extends Show> Named for Holder<T> {
    function name(self) -> string throws never { "holder" }
}

class Bad { implements Conv<string> {} }
class Many { implements Conv<int | bool> {} }
implement<T> Conv<T> for Plain<T> {}
implement Conv<int> for Holder<Silent> {}
"#,
    );
    let expected = [
        "expected Show, got string",
        "type argument `int | bool` is not concrete",
        "expected Show, got T",
        "expected Show, got Silent",
    ];
    assert_eq!(messages.len(), expected.len(), "{messages:#?}");
    for text in expected {
        assert!(
            messages
                .iter()
                .any(|message| message.starts_with("E0001") && message.contains(text)),
            "missing `{text}` in {messages:#?}"
        );
    }
}

#[test]
fn a_tuple_compares_only_when_its_elements_do_for_every_type_argument() {
    let source = |bound: &str| {
        format!(
            r#"
class Box<T> {{ v: T }}
implement<T extends baml.ops.Compare> baml.ops.Compare for Box<T> {{
    function cmp(self, other: Self) -> baml.ops.Ordering throws never {{ self.v.cmp(other.v) }}
}}
function less<T{bound}>(a: Box<T>, b: Box<T>) -> bool {{ (a, 1) < (b, 2) }}
"#
        )
    };
    assert_eq!(
        messages(&source(" extends baml.ops.Compare")),
        [] as [String; 0]
    );
    let unbounded = messages(&source(""));
    assert_eq!(unbounded.len(), 1, "{unbounded:#?}");
}

#[test]
fn an_override_accepts_every_error_a_callback_may_throw() {
    let with = |declared: &str, provided: &str| {
        messages(&format!(
            r#"
interface Runs {{ function run(self, cb: {declared}, other: (() -> int)?) -> int throws never }}
class A {{ implements Runs {{ function run(self, cb: {provided}, other: (() -> int)?, extra: (() -> int)? = null) -> int {{ BODY }} }} }}
"#
        )
        .replace("BODY", if provided.ends_with(')') { "1" } else { "cb()" }))
    };
    // A callback that writes no `throws` may throw anything.
    for (declared, provided) in [
        ("() -> int", "() -> int throws never"),
        ("() -> int", "() -> int throws string"),
        // The error reaches a caller the interface promises none.
        ("() -> int", "() -> int"),
        ("() -> int throws string", "() -> int"),
    ] {
        let messages = with(declared, provided);
        assert!(
            messages.iter().any(|message| message.starts_with("E0120")),
            "`{provided}` for `{declared}`: {messages:#?}"
        );
    }
    for (declared, provided) in [
        ("() -> int throws never", "() -> int"),
        ("() -> int throws never", "() -> int throws never"),
        ("(() -> int)", "(() -> int)"),
        ("(() -> int)", "(() -> int throws unknown)"),
    ] {
        assert_eq!(
            with(declared, provided),
            [] as [String; 0],
            "`{provided}` for `{declared}`"
        );
    }
}

#[test]
fn a_bound_in_an_implement_header_is_an_interface() {
    let messages = messages(
        "interface Marker {}\nclass Box<T> { v: T }\nimplement<T extends unknown> Marker for Box<T> {}\n",
    );
    assert_eq!(messages.len(), 1, "{messages:#?}");
    assert!(messages[0].starts_with("E0145"), "{messages:#?}");
}

#[test]
fn a_tuple_compares_its_literal_elements_as_their_base_type() {
    let messages = messages(
        r#"
enum Level { Low High }
implement baml.ops.Compare for Level {
    function cmp(self, other: Self) -> baml.ops.Ordering throws never { 1.cmp(2) }
}
class Box<T> { v: T }
implement<T extends baml.ops.Compare> baml.ops.Compare for Box<T> {
    function cmp(self, other: Self) -> baml.ops.Ordering throws never { self.v.cmp(other.v) }
}
type Tag = "tag"
type Nested = (int, Box<Nested>)

function literals(a: ("a", int), b: ("a", int)) -> bool { a < b }
function aliased(a: (Tag, int), b: (Tag, int)) -> bool { a < b }
function variants(a: (Level.Low, int), b: (Level.Low, int)) -> bool { a < b }
function nested(a: Box<(int, "x")>, b: Box<(int, "x")>) -> bool { a < b }
function endless(a: Nested, b: Nested) -> bool { a < b }
"#,
    );
    // Only `Nested` has no proof: it compares if it compares.
    assert_eq!(messages.len(), 1, "{messages:#?}");
    assert!(messages[0].starts_with("E0004"), "{messages:#?}");
}

#[test]
fn an_interface_is_required_through_the_argument_of_an_alias() {
    let messages = messages(
        r#"
type Id<T> = T
type Twice<T> = Id<Id<T>>
interface Named { function name(self) -> string throws never { "n" } }
interface Sub requires Id<Named> {}
interface Deep requires Twice<Id<Named>> {}

class Good { implements Named {} implements Sub {} implements Deep {} }
class NoSub { implements Sub {} }
class NoDeep { implements Deep {} }

function bound<T extends Sub>(t: T) -> string { t.name() }
function value(s: Deep) -> Named { s }
"#,
    );
    assert_eq!(messages.len(), 2, "{messages:#?}");
    assert!(
        messages.iter().all(|message| message.starts_with("E0125")),
        "{messages:#?}"
    );
}

#[test]
fn a_required_interface_at_self_is_met_by_the_type_parameter() {
    let messages = messages(
        r#"
interface Like<X> { function like(self) -> string throws never { "like" } }
interface Sub requires Like<Self> {}
interface Marked { function mark(self) -> string throws never { "mark" } }
interface Conv<X extends Like<X>> {}
class Box<T> { v: T }
class Strict<T extends Like<T>> { v: T }
implement<T extends Like<T>> Marked for Box<T> {}
implement<T extends Sub> Conv<T> for Box<T> {}

function through_impl<T extends Sub>(b: Box<T>) -> string throws never { b.mark() }
function through_class<T extends Sub>(b: Strict<T>) -> int throws never { 1 }
function too_weak<T>(b: Strict<T>) -> int throws never { 1 }
"#,
    );
    assert_eq!(messages.len(), 1, "{messages:#?}");
    assert!(
        messages[0].contains("expected `Like<T>`, found `T`"),
        "{messages:#?}"
    );
}

#[test]
fn an_associated_type_that_selects_its_own_implementation_is_an_error() {
    let own_default = messages(
        r#"
interface Conv<X> { type R }
interface Has requires Conv<Self.Out> { type Out = (Self as Conv<Self.Out>).R }
implement<T extends Has> Conv<T.Out> for T { type R = int }
implement Has for int {}
"#,
    );
    let own_binding = messages(
        r#"
interface Conv<X> { type R }
interface Has requires Conv<Self.Out> { type Out }
implement<X> Conv<X> for int { type R = X }
implement Has for int { type Out = (Self as Conv<Self.Out>).R }
"#,
    );
    for messages in [own_default, own_binding] {
        assert_eq!(messages.len(), 1, "{messages:#?}");
        assert!(
            messages[0].starts_with("E0205 associated type `Out` refers back to itself"),
            "{messages:#?}"
        );
    }
    let another_member = messages(
        r#"
interface Conv<X> { type R }
interface Has requires Conv<Self.K> { type K  type Out = (Self as Conv<Self.K>).R[] }
implement<X> Conv<X> for int { type R = X }
implement Has for int { type K = string }
"#,
    );
    assert_eq!(another_member, [] as [String; 0]);
}

/// Selection does not see through `T.Out` in a header, so a union member must
/// not either: the call would have no implementation to run.
#[test]
fn a_union_provides_only_implementations_that_can_be_selected() {
    let messages = messages(
        r#"
interface Has { type Out }
implement Has for int { type Out = string }
interface Conv<X> { function conv(self) -> X throws never }
class A { implements Conv<string> { function conv(self) -> string throws never { "A" } } }
class B<T> { v: T }
implement<T extends Has> Conv<T.Out> for B<T> { function conv(self) -> T.Out throws never { self.conv() } }
function f(x: A | B<int>) -> string throws never { x.conv() }
"#,
    );
    assert_eq!(messages.len(), 1, "{messages:#?}");
    assert!(messages[0].starts_with("E0007"), "{messages:#?}");
}

#[test]
fn a_parameter_bound_naming_self_is_judged_where_the_interface_is_implemented() {
    let source = |other: &str| {
        format!(
            r#"
interface Cmp<T> {{ function cmp(self, other: T) -> bool throws never }}
interface Only<U extends Cmp<Self>> {{ function only(self, other: U) -> bool throws never }}
class C {{
    implements Cmp<C> {{ function cmp(self, other: C) -> bool throws never {{ true }} }}
    implements Only<{other}> {{ function only(self, other: {other}) -> bool throws never {{ true }} }}
}}
function call<T extends Only<{other}>>(x: T, other: {other}) -> bool throws never {{ x.only(other) }}
"#
        )
    };
    assert_eq!(messages(&source("C")), [] as [String; 0]);
    let rejected = messages(&source("int"));
    assert_eq!(rejected.len(), 1, "{rejected:#?}");
    assert!(
        rejected[0].contains("expected Cmp<C>, got int"),
        "{rejected:#?}"
    );
}

#[test]
fn defaults_that_select_each_other_are_an_error_unless_one_is_overridden() {
    let source = |bindings: &str| {
        format!(
            r#"
interface Conv<X> {{ type R }}
interface Has requires Conv<Self.A>, Conv<Self.B> {{
    type A = (Self as Conv<Self.B>).R[]
    type B = (Self as Conv<Self.A>).R[]
}}
implement<X> Conv<X> for int {{ type R = X }}
implement Has for int {{ {bindings} }}
"#
        )
    };
    let rejected = messages(&source(""));
    assert_eq!(rejected.len(), 2, "{rejected:#?}");
    for (message, name) in rejected.iter().zip(["A", "B"]) {
        assert!(
            message.starts_with(&format!(
                "E0205 associated type `{name}` refers back to itself"
            )),
            "{rejected:#?}"
        );
    }
    assert_eq!(messages(&source("type B = int")), [] as [String; 0]);
}

/// An associated type's default may name its own interface as long as the
/// reference pins every member: no default is needed to complete it.
#[test]
fn an_associated_default_may_name_its_own_interface() {
    let messages = messages(
        r#"
interface Node {
    type Value
    type Peer = Node<Value = int, Peer = int>
}
"#,
    );
    assert_eq!(messages, [] as [String; 0]);
}
