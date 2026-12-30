//! `default.member` delegation, and associated types reached through a
//! `requires` chain that crosses into the library.

use super::{accepts, rejects};

#[test]
fn default_reaches_the_interface_body() {
    let library = r#"
interface Fielded {
    label: string
    function up(self) -> string throws never { self.label }
    function same<T>(self, t: T) -> T throws never { t }
    function required(self) -> int throws never
}
interface Conv<K> {
    type Out = K
    function id(self, k: K) -> K throws never { k }
    function none(self) -> Self.Out[] throws never { [] }
}
interface Fails { function run(self) -> int throws string { throw "no" } }
interface Static { function make() -> int throws never { 1 } }
"#;
    accepts(
        library,
        r#"
class A {
    label: string
    implements app.Fielded {
        function up(self) -> string throws never {
            let f = default.up
            f() + default.label + default.up()
        }
        function same<T>(self, t: T) -> T throws never { default.same<T>(default.same(t)) }
        function required(self) -> int throws never { 1 }
    }
}
class B<X> { x: X }
implements<X> app.Conv<X[]> for B<X> {
    type Out = int
    function id(self, k: X[]) -> X[] throws never { default.id(k) }
    function none(self) -> int[] throws never { default.none() }
}
class C { implements app.Fails { function run(self) -> int throws string { default.run() + 1 } } }
class D {
    implements app.Static {
        function make() -> int throws never {
            let f = default.make
            f() + default.make()
        }
    }
}
function main(a: A) -> string throws never { a.up() }
"#,
    );
    // The standard library's interfaces are served too in a runtime compile.
    accepts(
        library,
        r#"
class S { implements baml.ToString { function to_string(self) -> string throws never { default.to_string() } } }
class R {
    implements baml.random.Rng {
        function random(self, bytes: int) -> uint8array throws never { baml.random.SystemRandom.get().random(bytes) }
        function random_int(self) -> int throws never { default.random_int() }
    }
}
"#,
    );
    // A required method has no body to delegate to, and a mistyped call of
    // one that does is still checked.
    rejects(
        library,
        r#"
class A {
    label: string
    implements app.Fielded {
        function up(self) -> string throws never { default.nope() }
        function same<T>(self, t: T) -> T throws never { default.same(1) }
        function required(self) -> int throws never { default.required() }
    }
}
class C { implements app.Fails { function run(self) -> int throws never { default.run() } } }
"#,
        &["E0003", "E0001", "E0003", "E0096"],
    );
}

const CHAIN: &str = r#"
interface It { type Item function one(self) -> Self.Item throws never }
interface It2 requires It { }
interface Shadow requires It { type Item function two(self) -> Self.Item throws never }
interface ItB { type Item function b(self) -> Self.Item throws never }
"#;

#[test]
fn an_associated_type_resolves_through_a_local_interface() {
    accepts(
        CHAIN,
        r#"
interface L requires app.It2 { function l(self) -> Self.Item throws never { self.one() } }
interface Q requires app.It2 { function q(self) -> (Self as app.It).Item throws never { self.one() } }
function f<T extends L>(t: T) -> T.Item throws never { t.one() }
function g<T extends Q>(t: T) -> (T as app.It).Item throws never { t.one() }

interface Pinned requires app.It<Item = int> { function p(self) -> Self.Item throws never { 1 } }
function h<T extends Pinned>(t: T) -> T.Item throws never { t.one() + 1 }
function i(t: (Pinned as app.It).Item) -> int throws never { t }
"#,
    );
    // The nearest declaration shadows the one it builds on.
    accepts(
        CHAIN,
        r#"
interface L requires app.Shadow { function l(self) -> Self.Item throws never { self.two() } }
function f<T extends L>(t: T) -> T.Item throws never { t.two() }
function g<T extends app.Shadow>(t: T) -> T.Item throws never { t.two() }
"#,
    );
    // One declarer reached twice is one declarer; two are an ambiguity, and
    // each mistake is reported once.
    accepts(
        CHAIN,
        "function f<T extends app.It & app.It2>(t: T) -> T.Item throws never { t.one() }",
    );
    rejects(
        CHAIN,
        r#"
interface Both requires app.It2, app.ItB { function l(self) -> Self.Item throws never }
function f<T extends Both>(t: T, x: T.Item) -> int throws never { 1 }
function g<T extends app.It & app.ItB>(t: T) -> T.Item { t.one() }
function h<T extends Both>(t: T) -> int throws T.Nope { 1 }
function i<T extends Both>(t: T) -> (T as app.ItB).Item throws never { t.one() }
"#,
        &["E0001", "E0001", "E0001", "E0002", "E0001"],
    );
}

#[test]
fn a_required_default_stays_open_under_a_bound() {
    let library = r#"
interface Er { type Err = never function go(self) -> int throws Self.Err }
interface Er2 requires Er { }
interface Es { type Err = string function z(self) -> Self.Err throws never }
interface Es2 requires Es { }
interface Eg<T> { type Err = T }
interface Eg2<T> requires Eg<T> { function z(self) -> Self.Err throws never }
"#;
    accepts(
        library,
        r#"
interface L requires app.Es2 { }
function a<T extends app.Er2>(t: T) -> int throws T.Err { t.go() }
function b<T extends app.Es2>(t: T) -> T.Err throws never { t.z() }
function c<T extends app.Eg2<string>>(t: T) -> T.Err throws never { t.z() }
function d<T extends L>(t: T) -> T.Err throws never { t.z() }
"#,
    );
    // An implementor may pick another type, so the default is not a fact.
    rejects(
        library,
        r#"
function a<T extends app.Er2>(t: T) -> int throws never { t.go() }
function b<T extends app.Es2>(t: T) -> string throws never { t.z() }
"#,
        &["E0096", "E0001"],
    );
    // The bound's subject, not the bound itself, is what the required
    // interface's pins project from.
    accepts(
        library,
        r#"
function a<T extends baml.iter.Iterator>(t: T) -> T.Item[] throws never { [] }
function q<T extends baml.iter.Iterator>(t: T) -> unknown throws (T as baml.iter.Iterable).Error { t.next() }
interface Itr requires baml.iter.Iterator { function k(self) -> Self.Item[] throws never }
function b<T extends Itr>(t: T) -> T.Item[] throws never { t.k() }
interface Ints requires baml.iter.Iterable<Item = int> { }
function k<T extends Ints>(t: T) -> (T as baml.iter.Iterable).Item throws never { 1 }
"#,
    );
}

#[test]
fn a_requires_clause_may_name_a_sibling_targets_member() {
    let library = r#"
interface It { type Item function one(self) -> Self.Item throws never }
interface P<X> { function p(self) -> X throws never }
interface Q { type R function q(self) -> Self.R throws never }
"#;
    accepts(
        library,
        r#"
interface A requires app.It, app.P<Self.Item> { function a(self) -> Self.Item throws never { self.p() } }
interface B requires app.Q<R = Self.Item>, app.It { function b(self) -> Self.Item throws never { self.q() } }
interface C<T extends app.P<Self.Item>> requires app.It { function c(self, t: T) -> Self.Item throws never { t.p() } }
function f<T extends B>(t: T) -> T.Item throws never { t.q() }
"#,
    );
    rejects(
        library,
        "interface Loop requires app.It<Item = Self.Item[]> { function l(self) -> int throws never }",
        &["E0147"],
    );
    rejects(
        library,
        "interface Loop requires app.It<Item = Self.Item> { function l(self) -> int throws never }",
        &["E0147"],
    );
    // A clause already reported for what it spells is reported once.
    rejects(library, "interface Hole requires _ { }", &["E0147"]);
}
