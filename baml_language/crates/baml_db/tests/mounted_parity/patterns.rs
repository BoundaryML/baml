//! Destructure patterns and constructors whose class or interface is declared
//! by another package.

use super::{accepts, compile, rejects, shapes};

const LIBRARY: &str = r#"
class P { name: string, age: int }
class Plain { z: int }
class Priv { a: int }
class Box<T> { value: T, flag: bool }
class Pair<A, B> { a: A, b: Box<B> }
interface Named { name: string }
interface Titled requires Named { title: string }
class Q { title: string, implements Named { name as title } }
class Self2 { name: string, implements Named {} }
class Both { title: string, nick: string
  implements Named { name as nick }
  implements Titled {} }
interface Src<T> { value: T }
class IntSrc { v: int, implements Src<int> { value as v } }
class GenSrc<T> { inner: T, implements Src<T> { value as inner } }
class Two { i: int, s: string
  implements Src<int> { value as i }
  implements Src<string> { value as s } }
interface It { type Item
  item: Self.Item }
class SIt { it: string, implements It { type Item = string
  item as it } }
interface HasOn { on: bool }
class Sw { on: bool, implements HasOn {} }
class Sw2 { off: bool, implements HasOn { on as off } }
enum Color { Red  Green }
class Flag { on: bool, c: Color }
class E1 { m: string }
class E2 { m: string }
type AE = E1 | E2
type PA = P
type BoxInt = Box<int>
class Bounded<T extends Named> { t: T }
function t1() -> int throws E1 { throw E1 { m: "x" } }
function t2(b: bool) -> int throws E1 | E2 { if (b) { throw E1 { m: "x" } } throw E2 { m: "x" } }
"#;

#[test]
fn a_class_destructure_reads_the_class_wherever_it_is_declared() {
    accepts(
        LIBRARY,
        r#"
function plain(x: app.P | string) -> string { match (x) { app.P { name } => name, let s: string => s } }
function bind(x: app.P | null) -> int { match (x) { app.P { name: "a", age: let n } => n, app.P { age } => age, null => 0 } }
function named(x: unknown) -> int { match (x) { let p: app.P { age: 3 } => p.age, _ => 0 } }
function letp(p: app.P) -> int throws never { let app.P { age } = p; age }
function nested(x: app.Pair<int, app.P>) -> int { match (x) { app.Pair<int, app.P> { a, b: app.Box<app.P> { value: app.P { age: let g } } } => a + g } }
function gen(x: app.Box<int> | app.Box<string>) -> int { match (x) { app.Box<int> { value } => value, app.Box<string> { value } => 1 } }
function rigid<T>(x: T) -> int { match (x) { app.P { age } => age, _ => 2 } }
function own<T>(x: app.Box<T>) -> T { match (x) { app.Box<T> { value } => value } }
function flag(x: app.Flag) -> int { match (x) { app.Flag { on: true } => 1, app.Flag { on: false, c: app.Color.Red } => 2, app.Flag { on: false, c: app.Color.Green } => 3 } }
function empty(x: app.P | int) -> int { match (x) { app.P { } => 1, let i: int => i } }
function iflet(x: app.P | int) -> int { if let app.P { age } = x { age } else { 0 } }
function letelse(x: app.P | int) -> int { let app.P { age } = x else { return 0 }; age }
function isp(x: app.P | int) -> bool { x is app.P { age: 1 } }
"#,
    );
    accepts(
        LIBRARY,
        r#"
function list(x: app.P[]) -> int { match (x) { [app.P { age }, ..] => age, _ => 0 } }
function lists(x: app.P[] | app.Plain[]) -> string { match (x) { [app.P { name }, ..] => name, _ => "" } }
function listi(x: app.Self2[] | app.Plain[]) -> string { match (x) { [app.Named { name }, ..] => name, _ => "" } }
function tuple(x: (app.P, int) | (app.Plain, int)) -> int { match (x) { (app.P { age }, let n) => age + n, (app.Plain { z }, _) => z } }
function ors(x: app.E1 | app.E2 | null) -> string { match (x) { app.E1 { m } | app.E2 { m } => m, null => "" } }
function alias(x: app.AE) -> string { match (x) { app.E1 { m } => m, app.E2 { m: let k } => k } }
function infer() -> string { let xs = []; xs.push(app.P { name: "a", age: 1 }); let app.P { name } = xs[0]; name }
function fromempty() -> string { let xs = []; let app.P { name } = xs[0]; name }
"#,
    );
}

#[test]
fn a_destructured_error_class_handles_what_it_catches() {
    accepts(
        LIBRARY,
        r#"
function one() -> int throws never { app.t1() catch (e) { app.E1 { m } => 2 } }
function two() -> string | int throws never { app.t2(true) catch (e) { app.E1 { m } => m, app.E2 { m: let k } => k } }
function either() -> string | int throws never { app.t2(true) catch (e) { app.E1 { m } | app.E2 { m } => m } }
function rest() -> string | int throws app.E2 { app.t2(true) catch (e) { app.E1 { m } => m } }
function std(x: unknown) -> string { match (x) { baml.errors.InvalidArgument { message } => message, _ => "" } }
function stdu(e: baml.errors.ParseError | baml.errors.Io) -> string { match (e) { baml.errors.ParseError { message } => message, baml.errors.Io { message } => message } }
function own() -> string throws baml.errors.InvalidArgument { throw baml.errors.InvalidArgument { message: "a" } }
function caught() -> string throws never { own() catch (e) { baml.errors.InvalidArgument { message } => message } }
function parse() -> string { baml.Int.parse("1").to_string() catch (e) { baml.errors.ParseError { message: let m } => m } }
"#,
    );
}

#[test]
fn an_interface_destructure_reads_every_implementor() {
    accepts(
        LIBRARY,
        r#"
class Mine { nick: string, implements app.Named { name as nick } }
function unk(x: unknown) -> string { match (x) { app.Named { name } => name, _ => "" } }
function ren(x: app.Q) -> string { match (x) { app.Named { name } => name } }
function ex(x: app.Named) -> string { let app.Named { name } = x; name }
function req(x: app.Titled) -> string { match (x) { app.Titled { title } => title } }
function gene(x: app.Src<int>) -> int { match (x) { app.Src<int> { value } => value } }
function adopt(x: app.Src<int>) -> int { match (x) { app.Src { value } => value } }
function adoptc(x: app.IntSrc) -> int { match (x) { app.Src { value } => value } }
function adoptg(x: app.GenSrc<string>) -> string { match (x) { app.Src { value } => value } }
function two(x: app.Two) -> string { match (x) { app.Src<string> { value } => value } }
function pin(x: app.It<Item = string>) -> string { match (x) { app.It { item } => item } }
function pinc(x: app.SIt) -> string { match (x) { app.It { item } => item } }
function pinw(x: unknown) -> string { match (x) { app.It<Item = string> { item } => item, _ => "" } }
"#,
    );
    // An interface arm and a class arm cover one class together, whatever
    // class field backs the interface's.
    accepts(
        LIBRARY,
        r#"
class My { off: bool, implements app.HasOn { on as off } }
class MySrc { v: bool, implements app.Src<bool> { value as v } }
function h(x: app.Sw) -> int { match (x) { app.HasOn { on: true } => 1, app.Sw { on: false } => 2 } }
function i(x: app.Sw2) -> int { match (x) { app.HasOn { on: true } => 1, app.Sw2 { off: false } => 2 } }
function j(x: app.HasOn) -> int { match (x) { app.HasOn { on: true } => 1, app.HasOn { on: false } => 2 } }
function k(x: My) -> int { match (x) { app.HasOn { on: true } => 1, My { off: false } => 2 } }
function l(x: MySrc) -> int { match (x) { app.Src<bool> { value: true } => 1, MySrc { v: false } => 2 } }
function m(x: app.GenSrc<bool>) -> int { match (x) { app.Src<bool> { value: true } => 1, app.GenSrc<bool> { inner: false } => 2 } }
"#,
    );
}

#[test]
fn a_wrong_destructure_is_reported_alike() {
    rejects(
        LIBRARY,
        r#"
class My { off: bool, implements app.HasOn { on as off } }
function a(x: app.HasOn) -> int { match (x) { app.Sw2 { off: true } => 1, app.HasOn { on: false } => 2 } }
function b(x: app.Sw2) -> int { match (x) { app.HasOn { on: true } => 1, app.Sw2 { off: true } => 2 } }
function c(x: My) -> int { match (x) { app.HasOn { on: true } => 1 } }
function d(x: app.Flag) -> int { match (x) { app.Flag { on: true } => 1, app.Flag { on: false, c: app.Color.Red } => 2 } }
function e(x: app.Box<int>) -> int { match (x) { app.Box { value } => value } }
function f(x: app.P) -> int { match (x) { app.P { nome } => 1 } }
function g(x: app.P | app.Plain) -> int { match (x) { app.P { age } => age } }
function h(x: app.P | app.E1) -> int { match (x) { app.P { age: let s } => s, app.Plain { z } => z, _ => 1 } }
function i(x: int) -> int { match (x) { app.P { age } => age, _ => 1 } }
function j(p: app.P) -> int { let app.P { age: 1 } = p; 1 }
function k(x: app.E1 | app.P) -> int { match (x) { app.E1 { m } | app.P { age: let m } => 1 } }
function l() -> int throws never { app.t2(true) catch (e) { app.E1 { m } => 2 } }
function m(x: app.P) -> string { match (x) { app.P { age } => age } }
function n(x: unknown) -> int { match (x) { app.Src { value } => 1, app.It { item } => 2, _ => 3 } }
function o(x: app.Two) -> int { match (x) { app.Src { value } => 1, _ => 2 } }
function p(x: app.P) -> int { match (x) { app.P { age } => 1, app.P { name } => 2 } }
function q(x: app.Box<string>) -> int { match (x) { app.Box<int, int> { value } => 1, _ => 2 } }
function r(x: unknown) -> int { match (x) { app.Nope { value } => 1, app.t1 { value } => 1, _ => 2 } }
function s(x: app.Pair<int, string>) -> int { match (x) { app.Pair<int, string> { b: app.Box<string> { value: 3 } } => 1, _ => 2 } }
"#,
        &[
            "E0062", "E0062", "E0063", "E0062", "E0062", "E0001", "E0007", "E0062", "E0111",
            "E0001", "E0096", "E0001", "E0002", "E0002", "E0002", "E0063", "E0063", "E0002",
            "E0002", "E0001",
        ],
    );
}

#[test]
fn a_constructor_names_the_field_behind_an_interface_field() {
    accepts(
        LIBRARY,
        r#"
function a() -> app.Q { app.Q { title: "x" } }
function b() -> app.Box<int> { app.Box { value: 1, flag: true } }
function c() -> app.Bounded<app.Q> { app.Bounded { t: app.Q { title: "a" } } }
function d(p: app.P) -> app.P { app.P { age: 1, ...p } }
function e() -> app.BoxInt { app.BoxInt { value: 1, flag: false } }
function f() -> app.Box<int?> { app.Box { value: null, flag: false } }
"#,
    );
    rejects(
        LIBRARY,
        r#"
class Mine { nick: string, implements app.Named { name as nick } }
class Same { name: string, implements app.Named {} }
class Gen<T> { inner: T, implements app.Src<T> { value as inner } }
function a() -> Mine { Mine { name: "x" } }
function b() -> Mine { Mine { name: 1 } }
function c() -> app.Q { app.Q { name: "x" } }
function d() -> app.Q { app.Q { name: 1 } }
function e() -> app.GenSrc<int> { app.GenSrc<int> { value: "s" } }
function f() -> Gen<int> { Gen<int> { value: "s" } }
function g() -> app.Both { app.Both { name: "a", title: "t" } }
function h() -> app.Q { let name = "s"; app.Q { name } }
function i() -> app.Q { app.Q { titel: "s" } }
function j() -> app.P { app.PA { nam: "s" } }
function k() -> app.BoxInt { app.BoxInt { value: "s", flag: true } }
function l() -> unknown { app.Bounded { t: 3 } }
function m() -> app.P { app.P { ...app.Plain { z: 1 } } }
function n() -> unknown { app.Bounded<app.Plain> { t: app.Plain { z: 1 } } }
function o() -> unknown { baml.media.Image { } }
"#,
        &[
            "E0001", "E0007", "E0001", "E0007", "E0001", "E0001", "E0007", "E0001", "E0007",
            "E0001", "E0001", "E0007", "E0001", "E0001", "E0007", "E0001", "E0001", "E0007",
            "E0001", "E0007", "E0001", "E0007", "E0001", "E0007", "E0001", "E0001", "E0001",
            "E0001",
        ],
    );
}

#[test]
fn a_constructor_hint_does_not_depend_on_the_order_of_implementations() {
    // Each class reaches one interface field name through two class fields;
    // the hint names the one declared first, and the value is checked against
    // that one alone.
    for (first, second) in [
        (
            "implements Named { name as a }",
            "implements Aged { name as b }",
        ),
        (
            "implements Src<bool> { name as a }",
            "implements Src<int> { name as b }",
        ),
    ] {
        for (one, two) in [(first, second), (second, first)] {
            let library = format!(
                "interface Named {{ name: bool }}\n\
                 interface Aged {{ name: int }}\n\
                 interface Src<T> {{ name: T }}\n\
                 class Two {{ a: bool, b: int\n{one}\n{two} }}"
            );
            let consumer = "function f() -> unknown { app.Two { name: true } }";
            // The missing fields and the hint; no mismatch for `true`.
            rejects(&library, consumer, &["E0001", "E0007"]);
            let hint = format!("{:?}", shapes(&library, consumer).source);
            assert!(hint.contains("use class field `a`"), "{hint}");
        }
    }
}

#[test]
fn an_interface_destructure_counts_its_type_arguments() {
    rejects(
        r#"
interface Src<T> { value: T }
interface Duo<A, B> { a: A
  b: B }
interface N0 { a: int }
interface It<T> { type Item
  item: Self.Item }
"#,
        r#"
interface Local<T> { value: T }
function a(x: unknown) -> int { match (x) { app.Src<int, int> { value } => value, _ => 2 } }
function b(x: app.Src<int>) -> int { match (x) { app.Src<int, int> { } => 1, _ => 2 } }
function c(x: unknown) -> int { match (x) { app.N0<int> { a } => a, _ => 2 } }
function d(x: unknown) -> int { match (x) { app.Duo<int> { a, b } => a, _ => 2 } }
function e(x: unknown) -> int { match (x) { app.It<int, int, Item = string> { item } => 1, _ => 2 } }
function f(x: unknown) -> int { match (x) { Local<int, int> { value } => value, _ => 2 } }
"#,
        // `b`'s head reads as `app.Src<int>`, so its fallback is unreachable.
        &[
            "E0001", "E0001", "E0063", "E0001", "E0001", "E0001", "E0001",
        ],
    );
}

/// An enum or alias at a destructure's head has no meaning, and the program
/// compiles nowhere. The checker says so only for a served declaration.
#[test]
fn an_enum_or_alias_head_does_not_compile() {
    for head in ["Color", "PA", "BoxInt"] {
        let consumer = format!(
            "function main(x: app.P) -> int {{ match (x) {{ app.{head} {{ name }} => 1, _ => 2 }} }}"
        );
        let shapes = shapes(LIBRARY, &consumer);
        assert_eq!(shapes.source.errors, [""; 0], "{consumer}");
        assert_eq!(shapes.mounted.errors, ["E0002"], "{consumer}");
        assert_eq!(shapes.runtime, shapes.mounted, "{consumer}");
        assert!(compile(LIBRARY, &consumer).is_err(), "{consumer}");
    }
}

/// Two interface fields linked to one class field both constrain it.
#[test]
fn fields_linked_to_one_class_field_all_constrain_it() {
    let library = "
interface I { a: bool
  b: bool }
class X { v: bool
  implements I { a as v
    b as v } }
interface P { function p(self) -> int throws never }
interface Q { function q(self) -> int throws never }
interface Two { l: unknown
  r: unknown }
class Any { v: unknown
  implements Two { l as v
    r as v } }";
    for arm in [
        "app.I { a: true }",
        "app.I { b: true }",
        "app.I { a: true, b: true }",
        "app.I { a: true, b: false }",
    ] {
        rejects(
            library,
            &format!("function f(x: app.X) -> int throws never {{ match (x) {{ {arm} => 1 }} }}"),
            &["E0062"],
        );
    }
    accepts(
        library,
        "
function each(x: app.X) -> int throws never { match (x) { app.I { a: true } => 1, app.I { b: false } => 2 } }
function both(x: app.X) -> int throws never { match (x) { app.I { a: true | false, b: true } => 1, app.X { v: false } => 2 } }
function overlap(x: app.Any) -> int throws never { match (x) { app.Two { l: let l: app.P, r: let r: app.Q } => 1, _ => 2 } }",
    );
}
