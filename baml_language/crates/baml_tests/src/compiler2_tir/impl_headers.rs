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
