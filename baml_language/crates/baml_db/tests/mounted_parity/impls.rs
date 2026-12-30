//! `implements` blocks: which interface they name, whether they conform to it,
//! and whether two of them overlap.

use std::fmt::Write as _;

use baml_bcu::{
    FuncKey,
    mir::{Constant, MirFunctionKind, Operand, OptLevel, Terminator, TyTemplate},
};
use baml_db::{CheckedWorld, testing::setup_test_db};

use super::{Report, accepts, rejects, shapes};

/// `rejects` for a consumer impl that overlaps an impl of a package served from
/// its interface. That impl has no span to point at, so the message says which
/// one it is; everything else is the same in every shape.
#[track_caller]
fn overlaps(library: &str, consumer: &str, partner: &str, codes: &[&str]) {
    let shapes = shapes(library, consumer);
    let suffix = format!(" (conflicts with the mounted dependency's `{partner}`)");
    let without_partner = |report: Report| Report {
        diagnostics: report
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.replace(&suffix, ""))
            .collect(),
        ..report
    };
    assert_eq!(shapes.source.errors, codes, "{:#?}", shapes.source);
    assert!(
        shapes
            .runtime
            .diagnostics
            .iter()
            .any(|d| d.contains(&suffix)),
        "no diagnostic names `{partner}`: {:#?}",
        shapes.runtime
    );
    assert_eq!(shapes.source, without_partner(shapes.mounted), "{consumer}");
    assert_eq!(shapes.source, without_partner(shapes.runtime), "{consumer}");
}

const TRAITS: &str = r#"
interface Marker { function m(self) -> int throws never }
interface Other { function o(self) -> int throws never }
interface Show { function show(self) -> int throws never }
interface Dflt { function d(self) -> int throws never }
default implements<T> Dflt for T { function d(self) -> int throws never { 1 } }
class C { x: int
    implements Marker { function m(self) -> int throws never { 1 } } }
class Box<T> { v: T }
type Boxed<T> = Box<T>
implement<T extends Marker> Marker for T[] { function m(self) -> int throws never { 1 } }
implement<T extends Marker> Show for Box<T> { function show(self) -> int throws never { 1 } }
implement Marker for int { function m(self) -> int throws never { 1 } }
interface Conv<A> { function conv(self) -> int throws never }
implement<T extends Dflt> Conv<T> for Box<T> { function conv(self) -> int throws never { 1 } }
"#;

#[test]
fn own_impls_that_overlap_are_rejected() {
    // Two own impls of a library interface.
    rejects(
        TRAITS,
        r#"
class L { x: int
    implements app.Other { function o(self) -> int throws never { 1 } }
    implements app.Other { function o(self) -> int throws never { 2 } } }
class G<T> { x: T }
implement<T> app.Other for G<T> { function o(self) -> int throws never { 1 } }
implement app.Other for G<int> { function o(self) -> int throws never { 2 } }
class S { x: int
    implements baml.ToString { function to_string(self) -> string throws never { "a" } } }
implement baml.ToString for S { function to_string(self) -> string throws never { "b" } }
"#,
        &["E0132", "E0132", "E0132"],
    );
    // A blanket bound the other impl's type satisfies through a library impl,
    // through an own impl of a library interface, through a stdlib impl.
    rejects(
        TRAITS,
        r#"
class L { x: int
    implements app.Marker { function m(self) -> int throws never { 1 } } }
interface I { function i(self) -> int throws never }
implement<T extends app.Marker> I for T { function i(self) -> int throws never { 1 } }
implement I for app.C { function i(self) -> int throws never { 2 } }
implement I for app.C[] { function i(self) -> int throws never { 3 } }
implement I for L { function i(self) -> int throws never { 4 } }
interface J { function j(self) -> int throws never }
implement<T extends baml.Sortable> J for T { function j(self) -> int throws never { 1 } }
implement J for int[] { function j(self) -> int throws never { 2 } }
"#,
        &["E0132", "E0132", "E0132", "E0132"],
    );
    // The same shapes, disjoint: a bound nothing satisfies, other arguments.
    accepts(
        TRAITS,
        r#"
class L { x: int }
interface I { function i(self) -> int throws never }
implement<T extends app.Other> I for T { function i(self) -> int throws never { 1 } }
implement I for app.C { function i(self) -> int throws never { 2 } }
implement I for L[] { function i(self) -> int throws never { 3 } }
class G<T> { x: T }
implement app.Other for G<int> { function o(self) -> int throws never { 1 } }
implement app.Other for G<string> { function o(self) -> int throws never { 2 } }
implement app.Conv<int> for G<int> { function conv(self) -> int throws never { 1 } }
implement app.Conv<string> for G<int> { function conv(self) -> int throws never { 2 } }
interface K { function k(self) -> int throws never }
implement<T extends reflect.AnyClass> K for T { function k(self) -> int throws never { 1 } }
implement K for int { function k(self) -> int throws never { 2 } }
function main() -> int throws never { app.C { x: 1 }.i() + G<int> { x: 1 }.o() }
"#,
    );
}

#[test]
fn an_impl_that_overlaps_a_dependency_impl_is_rejected() {
    // The library impl's bound holds through a `default implements`.
    overlaps(
        TRAITS,
        r#"
class L { x: int }
implement app.Conv<L> for app.Box<L> { function conv(self) -> int throws never { 2 } }
"#,
        "implement app.Conv<T> for app.Box<T>",
        &["E0132"],
    );
    // The library's own alias spells the same class.
    overlaps(
        TRAITS,
        r#"
class L { x: int }
implement app.Conv<L> for app.Boxed<L> { function conv(self) -> int throws never { 2 } }
"#,
        "implement app.Conv<T> for app.Box<T>",
        &["E0132"],
    );
    overlaps(
        TRAITS,
        "implement app.Marker for app.C { function m(self) -> int throws never { 2 } }",
        "implement app.Marker for app.C",
        &["E0132", "E0139"],
    );
    // Against a stdlib impl.
    overlaps(
        TRAITS,
        r#"
class L { x: int }
implement baml.iter.Iterable for L[] {
    type Item = L
    type Error = never
    function iter(self) -> baml.iter.Iterator<Item = L, Error = never> throws never { self.iter() }
}
"#,
        "implement baml.iter.Iterable for T[]",
        &["E0132", "E0139"],
    );
    accepts(
        TRAITS,
        r#"
class L { x: int }
class M { x: int }
implement app.Conv<L> for app.Box<M> { function conv(self) -> int throws never { 2 } }
implement app.Show for L { function show(self) -> int throws never { 2 } }
function main() -> int throws never { app.Box<int> { v: 1 }.show() + L { x: 1 }.show() }
"#,
    );
}

/// Whether an implementor pattern is the blanket `Box<T>`, not one `Box<int>`.
fn is_blanket(pattern: &TyTemplate) -> bool {
    matches!(pattern, TyTemplate::Class(_, args) if matches!(args[..], [TyTemplate::TypeArgRef(_)]))
}

#[test]
fn linking_calls_the_impl_that_the_checker_selects() {
    // `held` does not satisfy `bound`, so the impl for `Box<held>` overlaps no
    // blanket impl and is the one to call, whichever is written first; with a
    // `default implements` in its place, that is. A class that satisfies the
    // bound calls the blanket impl.
    let cases = [
        ("reflect.AnyClass", "int", "1"),
        ("reflect.AnyClass", "reflect.AnyClass", "any"),
        ("Marker", "Marker", "marker"),
    ];
    let mut source = String::from(
        r#"
interface Marker { function m(self) -> int throws never { 1 } }
class Box<T> { v: T }
class N { x: int
    implements Marker {} }
"#,
    );
    let mut expected = Vec::new();
    for (i, (bound, held, value)) in cases.into_iter().enumerate() {
        for other in ["First", "Last", "Default"] {
            let j = format!("J{other}{i}");
            let body = "{ function j(self) -> int throws never { 1 } }";
            let blanket = format!("implement<T extends {bound}> {j} for Box<T> {body}");
            let own = format!("implement {j} for Box<{held}> {body}");
            let impls = match other {
                "First" => [own, blanket],
                "Last" => [blanket, own],
                _ => [blanket, format!("default implements<T> {j} for T {body}")],
            };
            writeln!(
                source,
                "interface {j} {{ function j(self) -> int throws never }}"
            )
            .unwrap();
            source += &impls.join("\n");
            for (kind, held, value) in [("own", held, value), ("blanket", "N", "N { x: 1 }")] {
                write!(
                    source,
                    r#"
function {kind}_{j}() -> int throws never {{
    let any: reflect.AnyClass = N {{ x: 1 }};
    let marker: Marker = N {{ x: 1 }};
    let b: {j} = Box<{held}> {{ v: {value} }};
    b.j()
}}
"#
                )
                .unwrap();
                expected.push((format!("{kind}_{j}"), kind == "blanket"));
            }
        }
    }

    let db = setup_test_db(&source);
    let root = db.workspace_root().expect("a workspace root");
    let program = CheckedWorld::collect(&db, root)
        .unwrap_or_else(|refused| panic!("{:#?}\n{source}", refused.errors()))
        .compile_linked_mir(OptLevel::One)
        .expect("the program links");
    for (function, blanket) in expected {
        let (_, linked) = program
            .funcs
            .iter()
            .find(|(package, func)| {
                *package == program.root_package
                    && matches!(&func.key, FuncKey::Free(name) if name.name().as_str() == function)
            })
            .expect("the function is linked");
        let MirFunctionKind::Bytecode(body) = &linked.body.kind else {
            panic!("`{function}` has a body");
        };
        let called: Vec<_> = body
            .blocks
            .iter()
            .filter_map(|block| match &block.terminator {
                Some(Terminator::Call {
                    callee: Operand::Constant(Constant::Function(id)),
                    ..
                }) => match &program.func(*id).1.key {
                    FuncKey::ImplMethod { impl_key, .. } => {
                        Some(is_blanket(&impl_key.for_ty_pattern))
                    }
                    FuncKey::DefaultImplMethod { .. } => Some(false),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        // The linker may leave a call that falls back to the default to the run
        // time; it must not decide it wrongly.
        let undecided = called.is_empty() && function.starts_with("own_JDefault");
        assert!(
            undecided || called == [blanket],
            "`{function}`: is each impl called the blanket one? {called:?}\n{source}"
        );
    }
}

const PROJECTIONS: &str = r#"
interface P { type Item
    type Two = Self.Item[] }
interface K requires P { function k(self) -> (Self as P).Item throws never
    v: (Self as P).Item }
interface R requires P { type Q = (Self as P).Item }
"#;

#[test]
fn a_required_interface_keeps_the_implementors_associated_types() {
    accepts(
        PROJECTIONS,
        r#"
class A { v: int
    implements app.P { type Item = int }
    implements app.K { function k(self) -> int throws never { self.v } }
    implements app.R {} }
class S { v: string
    implements app.P { type Item = string
        type Two = int }
    implements app.K { function k(self) -> string throws never { self.v } } }
class B { x: int
    implements app.P { type Item = (A as app.R).Q
        type Two = (Self as app.P).Item[] } }
function main() -> int throws never {
    let two: (B as app.P).Two = [1];
    A { v: 1 }.k() + S { v: "" }.k().length() + two.length()
}
"#,
    );
    rejects(
        PROJECTIONS,
        r#"
class A { v: string
    implements app.P { type Item = int }
    implements app.K { function k(self) -> string throws never { "" } } }
"#,
        &["E0116", "E0120"],
    );
}

#[test]
fn an_impl_that_projects_through_itself_is_rejected() {
    rejects(
        PROJECTIONS,
        r#"
class A { x: int
    implements app.P { type Item = (A as app.P).Item } }
class B { x: int }
class C { x: int }
implement app.P for B { type Item = (C as app.P).Item }
implement app.P for C { type Item = (B as app.P).Item }
class E { x: int
    implements app.P { type Item = int } }
function main() -> int throws never { let e: (E as app.P).Item = 1; e }
"#,
        &["E0205", "E0205", "E0205"],
    );
    // One binding may read another of its own block.
    accepts(
        PROJECTIONS,
        r#"
class D { x: int
    implements app.P { type Item = int
        type Two = (D as app.P).Item[] } }
function main() -> int throws never { let two: (D as app.P).Two = [1]; two.length() }
"#,
    );
}

const REQUIRES: &str = r#"
interface Grand { function gr(self) -> int throws never { 1 } }
interface Parent requires Grand { function p(self) -> int throws never { 1 } }
interface Kid requires Parent { function k(self) -> int throws never { 1 } }
interface Both requires Grand, Parent { function b(self) -> int throws never { 1 } }
interface Marker { function m(self) -> int throws never { 1 } }
interface Solo { function s(self) -> int throws never { 1 } }
interface SoloKid requires Solo { function sk(self) -> int throws never { 1 } }
interface It { type Item
    function one(self) -> Self.Item throws never }
interface Ints requires It<Item = int> { function i(self) -> int throws never { 1 } }
interface Pull<T> { function pull(self) -> int throws never { 1 } }
interface Pulls<T> requires Pull<T[]> { function pulls(self) -> int throws never { 1 } }
class C { x: int
    implements Marker {} }
class Box<T> { v: T }
implement<T extends Marker> Solo for Box<T> {}
"#;

#[test]
fn a_required_interface_is_found_wherever_it_is_implemented() {
    accepts(
        REQUIRES,
        r#"
interface Child requires app.Marker { function c(self) -> int throws never { self.m() } }
class K { x: int
    implements app.Marker {}
    implements Child {} }
implement Child for app.C {}
interface Boxy requires app.Solo { function bx(self) -> int throws never { 1 } }
implement<T extends app.Marker> Boxy for app.Box<T> {}
interface Seq requires baml.iter.Iterable { function seq(self) -> int throws never { 1 } }
implement<T> Seq for T[] {}
interface Ordered requires baml.Sortable { function ord(self) -> int throws never { 1 } }
implement Ordered for int[] {}
interface Num requires baml.ops.Compare, baml.ToString { function num(self) -> int throws never { 1 } }
implement Num for int {}
interface Mine requires app.It<Item = int> { function mine(self) -> int throws never { 1 } }
class A { x: int
    implements app.It { type Item = int
        function one(self) -> int throws never { self.x } }
    implements app.Ints {}
    implements Mine {} }
class L<T> { x: T }
implement<T extends app.Marker> app.Solo for L<T> {}
implement<T extends app.Marker> app.SoloKid for L<T> {}
class P<T> { x: T
    implements app.Pull<T[]> {}
    implements app.Pulls<T> {} }
class All { x: int
    implements app.Grand {}
    implements app.Parent {}
    implements app.Kid {}
    implements app.Both {} }
function main() -> int throws never { K { x: 1 }.c() + app.C { x: 1 }.c() + [1].seq() + All { x: 1 }.k() }
"#,
    );
    rejects(
        REQUIRES,
        r#"
interface Child requires app.Solo { function c(self) -> int throws never { 1 } }
class K { x: int
    implements Child {} }
implement Child for app.C {}
implement<T> Child for app.Box<T> {}
interface Mine requires app.It<Item = int> { function mine(self) -> int throws never { 1 } }
class A { x: int
    implements app.It { type Item = string
        function one(self) -> string throws never { "" } }
    implements app.Ints {}
    implements Mine {} }
class L<T> { x: T }
implement<T extends app.Marker> app.Solo for L<T> {}
implement<T> app.SoloKid for L<T> {}
class P<T> { x: T
    implements app.Pull<T> {}
    implements app.Pulls<T> {} }
interface Ordered requires baml.Sortable { function ord(self) -> int throws never { 1 } }
class N { x: int }
implement Ordered for N[] {}
"#,
        &["E0125"; 8],
    );
    // Only the interfaces an impl itself owes, not what those owe in turn.
    rejects(
        REQUIRES,
        r#"
class X { x: int
    implements app.Kid {} }
class Y { x: int
    implements app.Parent {}
    implements app.Kid {} }
class Z { x: int
    implements app.Both {} }
"#,
        &["E0125", "E0125", "E0125"],
    );
}

const MEMBERS: &str = r#"
interface Named { name: string
    age: int }
interface Make { type Out
    type Err = never
    function out(self) -> Self.Out throws Self.Err }
interface Two { function a(self) -> int throws never
    function b(self) -> int throws never { 1 } }
interface Lists { type Item
    type Items = Self.Item[]
    items: Self.Items }
interface Sized { type Item extends Two
    function size(self) -> int throws never { 1 } }
class Foreign { x: int }
"#;

#[test]
fn members_of_a_library_interface_are_checked_by_name() {
    rejects(
        MEMBERS,
        r#"
class F1 { age: int
    implements app.Named {} }
class F2 { n: string
    age: int
    implements app.Named { name as zz } }
class F3 { n: string
    name: string
    age: int
    implements app.Named { nam as n } }
class F4 { n: string
    age: int
    implements app.Named { name as n
        name as n } }
"#,
        &["E0124", "E0129", "E0128", "E0130", "E0130"],
    );
    rejects(
        MEMBERS,
        r#"
class M { x: int
    implements app.Two { function c(self) -> int throws never { 1 } } }
class N { x: int }
implement app.Named for N {}
class B { x: int
    implements reflect.AnyFunction {} }
"#,
        &["E0113", "E0115", "E0126", "E0153"],
    );
    // Associated types: missing, unknown, bound twice, unresolved, on the
    // target, out of bounds.
    rejects(
        MEMBERS,
        r#"
class A1 { x: int
    implements app.Make { type Zed = int
        function out(self) -> int throws never { 1 } } }
"#,
        &["E0001", "E0001", "E0120"],
    );
    rejects(
        MEMBERS,
        r#"
class A2 { x: int
    implements app.Make { type Out = int
        type Out = int
        function out(self) -> int throws never { 1 } } }
class A3 { x: int
    implements app.Make { type Out = Nope
        function out(self) -> int throws never { 1 } } }
class A4 { x: int
    implements app.Make<Out = int> { type Out = int
        function out(self) -> int throws never { 1 } } }
class A5 { x: int
    implements app.Sized { type Item = int } }
class A6 { x: int
    implements baml.ops.Negate { function neg(self) -> int throws never { 1 } } }
default implements<T> app.Make for T { function out(self) -> int throws never { 1 } }
"#,
        &[
            "E0001", "E0001", "E0002", "E0001", "E0001", "E0001", "E0120", "E0198", "E0198",
            "E0139", "E0120",
        ],
    );
    accepts(
        MEMBERS,
        r#"
class Ok1 { n: string
    age: int
    implements app.Named { name as n } }
class Ok2 { x: int
    implements app.Make { type Out = int
        function out(self) -> int throws never { self.x } } }
class Ok3 { x: int
    implements app.Make { type Out = string
        type Err = string
        function out(self) -> Self.Out throws Self.Err { throw "x" } } }
class Ok4 { items: int[]
    implements app.Lists { type Item = int } }
class Ok5 { x: int
    implements app.Two { function a(self) -> int throws never { 1 } }
    implements app.Sized { type Item = Ok5 } }
function age(n: app.Named) -> int throws never { n.age }
function main() -> int throws never { age(Ok1 { n: "", age: 1 }) + Ok2 { x: 1 }.out() + Ok4 { items: [1] }.items.length() }
"#,
    );
}

const SIGNATURES: &str = r#"
type Alias<T> = T
interface Marker {}
interface Make { type Out
    function make(self, idx: int) -> Self.Out throws never }
interface Gen<A> { function gen<T extends Marker>(self, x: T, a: A) -> Alias<int> throws never }
interface Apply { function apply(self, f: (int) -> int) -> int throws never
    function twice(self, f: ((int) -> int)?) -> int throws never { 1 } }
interface Lists { type Item
    items: Self.Item[] }
class N { x: int }
"#;

#[test]
fn member_types_of_a_library_interface_are_checked() {
    rejects(
        SIGNATURES,
        r#"
class A { x: int
    implements app.Make { type Out = string
        function make(self, idx: int) -> int throws never { 1 } } }
class B { x: int
    implements app.Gen<string> { function gen<T extends app.Marker>(self, x: T) -> int throws never { 1 } } }
class C { x: int
    implements app.Gen<string> { function gen<T extends baml.Sortable>(self, x: T, a: string) -> int throws never { 1 } } }
class D { x: int
    implements app.Apply { function apply(self, f: (int) -> int) -> string throws never { "" }
        function twice(self, f: ((int) -> int)?) -> string throws never { "" } } }
class E { items: string[]
    implements app.Lists { type Item = int } }
class F { x: int
    implements baml.ops.Compare { function cmp(self, other: Self) -> int throws never { 1 } } }
"#,
        &[
            "E0120", "E0120", "E0120", "E0120", "E0120", "E0116", "E0120",
        ],
    );
    // A callback parameter written without `throws` is the same parameter in
    // the override.
    accepts(
        SIGNATURES,
        r#"
class A { x: int
    implements app.Apply { function apply(self, f: (int) -> int) -> int throws never { 1 }
        function twice(self, f: ((int) -> int)?) -> int throws never { 1 } } }
class C { x: int
    implements app.Gen<string> { function gen<T extends app.Marker>(self, x: T, a: string) -> int throws never { 1 } } }
class D<T> { items: T[]
    implements app.Lists { type Item = T } }
function main() -> int throws never { A { x: 1 }.apply((x: int) -> int { x + 1 }) }
"#,
    );
    // A header that is wrong on its own is still judged by the orphan rule.
    rejects(
        SIGNATURES,
        r#"
implement<T> app.Marker for app.N {}
implement app.Marker for int | string {}
class L { x: int }
implement app.L for L {}
implement app.N for L {}
"#,
        &["E0135", "E0139", "E0139", "E0138", "E0002", "E0119"],
    );
}

const BLANKETS: &str = r#"
interface Marker { function m(self) -> int throws never }
interface Show { function show(self) -> int throws never }
class Wrap<T> { v: T }
type Alias<T> = Wrap<T>
implement<T extends Marker> Show for Wrap<T> { function show(self) -> int throws never { 1 } }
interface Loud { function loud(self) -> int throws never }
implement<T extends Show> Loud for T { function loud(self) -> int throws never { self.show() } }
class N { n: int }
"#;

#[test]
fn a_failed_blanket_bound_is_named() {
    let codes: &[&str] = &["E0001"; 6];
    rejects(
        BLANKETS,
        r#"
class L<T> { x: T }
class M { x: int }
implement<T extends app.Marker> app.Show for L<T> { function show(self) -> int throws never { 1 } }
function a(w: app.Wrap<int>) -> app.Show { w }
function b(w: app.Alias<int>) -> app.Show { w }
function c(l: L<int>) -> app.Show { l }
function d(n: app.N) -> app.Loud { n }
function e() -> baml.Sortable { [M { x: 1 }] }
function need(s: app.Show) -> int throws never { s.show() }
function f() -> int { need(L<string> { x: "" }) }
"#,
        codes,
    );
    // The words, not only that every shape agrees on them.
    let report = shapes(BLANKETS, "function a(w: app.Wrap<int>) -> app.Show { w }").runtime;
    assert!(
        report.diagnostics[0].contains(
            "type `app.Wrap<int>` does not satisfy the bound `app.Marker` required by the blanket"
        ),
        "{report:#?}"
    );
}
