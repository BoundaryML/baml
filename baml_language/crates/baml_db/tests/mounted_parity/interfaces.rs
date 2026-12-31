//! `default.member` delegation, and associated types reached through a
//! `requires` chain that crosses into the library.

use super::{accepts, assert_same, rejects};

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
    // `default` is `self` seen as the interface: without one it means nothing.
    rejects(
        library,
        "class D { implements app.Static { function make() -> int throws never { let f = default.make\n f() + default.make() } } }",
        &["E0003", "E0003"],
    );
}

const RECEIVER: &str = r#"
interface F {
    n: int
    function use(self) -> int throws never { 1 }
    function gen<T>(self, t: T) -> T throws never { t }
    function pick(self, d: int = 1) -> int throws never { d }
    function make() -> int throws never { 1 }
    function text(self) -> string throws never { "" }
}
"#;

#[test]
fn default_in_a_lambda_captures_the_methods_self() {
    accepts(
        RECEIVER,
        r#"
class C {
    n: int
    implements app.F {
        function use(self) -> int throws never {
            let call = () -> { default.use() }
            let value = () -> { let v = default.use
                v() }
            let field = () -> { default.n }
            let nested = () -> { let inner = () -> { default.gen(default.n) }
                inner() }
            let both = () -> { default.n + self.n }
            call() + value() + field() + nested() + both()
        }
        function pick(self, d: int = default.use() + default.n) -> int throws never { d }
        function make() -> int throws never { 2 }
        function text(self) -> string throws never { (() -> { `${default.n} ${default.use()}` })() }
    }
}
"#,
    );
    // Neither name has to mean the receiver where the lambda is written.
    accepts(
        RECEIVER,
        r#"
class C {
    n: int
    implements app.F {
        function use(self) -> int throws never {
            let self = "x"
            let receiver = () -> int { default.n + default.use() + self.length() }
            let default = "abc"
            let local = () -> { default.length() }
            receiver() + local()
        }
    }
}
"#,
    );
}

#[test]
fn default_field_reads_the_interfaces_field_not_the_classs() {
    accepts(
        RECEIVER,
        r#"
class C {
    n: string
    m: int
    implements app.F {
        n as m
        function use(self) -> int throws never { default.n + (() -> { default.n })() }
    }
}
"#,
    );
}

#[test]
fn default_needs_a_receiver_for_what_reads_self() {
    rejects(
        RECEIVER,
        r#"
class A { n: int implements app.F { function make() -> int throws never { default.use() } } }
class B { n: int implements app.F { function make() -> int throws never { default.n } } }
class C { n: int implements app.F { function make() -> int throws never { (() -> { default.n })() } } }
class D {
    n: int
    implements app.F { function make() -> int throws never { let f = default.use
        f() } }
}
"#,
        &["E0003", "E0003", "E0003", "E0003"],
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
fn a_required_interfaces_default_is_a_fact_only_when_pinned() {
    let library = r#"
interface Er { type Err = never function go(self) -> int throws Self.Err }
interface Er2 requires Er { }
interface Es { type Err = string function z(self) -> Self.Err throws never }
interface Es2 requires Es { function y(self) -> Self.Err throws never }
interface Eg<T> { type Err = T }
interface Eg2<T> requires Eg<T> { function z(self) -> Self.Err throws never }
"#;
    // An implementor of the required interface may bind another type, so its
    // default is no fact here.
    rejects(
        library,
        r#"
interface L requires app.Es2 { function l(self) -> Self.Err throws never { "" } }
interface M requires app.Es { function m(self) -> (Self as app.Es).Err throws never { "" } }
function a<T extends app.Es2>(t: T, x: T.Err) -> string throws never { x + t.y() }
function b<T extends app.Eg2<string>>(t: T) -> string throws never { t.z() }
function c<T extends L>(t: T, x: (T as app.Es).Err) -> T.Err throws never { x + t.l() }
function d(l: L, m: M) -> string throws never { l.l() + m.m() }
"#,
        &["E0001", "E0001", "E0004", "E0001", "E0004", "E0004"],
    );
    // Written out, it is.
    accepts(
        library,
        r#"
interface L requires app.Es<Err = string> { function l(self) -> (Self as app.Es).Err throws never { "" } }
function a<T extends L>(t: T, x: (T as app.Es).Err) -> string throws never { x + t.l() + t.z() }
function b(l: L) -> string throws never { l.l() + l.z() }
"#,
    );
    // Nor is it one under a bound on the declaring interface.
    rejects(
        library,
        r#"
function a<T extends app.Er2>(t: T) -> int throws never { t.go() }
function b<T extends app.Es>(t: T, x: T.Err) -> string throws never { x }
function c<T extends app.Es2>(t: T) -> string throws never { t.z() }
"#,
        &["E0096", "E0001", "E0001"],
    );
    accepts(
        library,
        r#"
class C {
    implements app.Es { type Err = int  function z(self) -> int throws never { 1 } }
    implements app.Es2 { function y(self) -> int throws never { 1 } }
}
"#,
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
        &["E0205"],
    );
    rejects(
        library,
        "interface Loop requires app.It<Item = Self.Item> { function l(self) -> int throws never }",
        &["E0205"],
    );
    // The cycle can run through two targets, or through an argument.
    rejects(
        library,
        "interface Loop requires app.It<Item = Self.R>, app.Q<R = Self.Item> { function l(self) -> int throws never }",
        &["E0205", "E0205"],
    );
    // A clause already reported for what it spells is reported once.
    rejects(library, "interface Hole requires _ { }", &["E0147"]);
}

#[test]
fn an_existentials_default_reads_the_required_default_only_when_pinned() {
    let declarations = r#"
interface G { type Out = int }
interface G1 requires G { type Mid = Self.Out? }
interface G2 requires G1 { type Q = Self.Mid[] }
interface S requires G<Out = string> { type Q = Self.Out[] }
"#;
    // An implementor of the required interface may bind another type than its
    // default. Declared in the consumer, then in the library.
    rejects(
        "",
        &format!(
            r#"{declarations}
interface P requires G {{ type Q = Self.Out }}
function f(x: (G2 as G2).Q) -> (int?)[] throws never {{ x }}
function g(x: (G2 as G1).Mid) -> int? throws never {{ x }}
function h(x: (P as P).Q) -> int throws never {{ x + 1 }}
function main() -> int throws never {{ h(1) }}
"#
        ),
        &["E0001", "E0001", "E0004", "E0001"],
    );
    rejects(
        declarations,
        r#"
interface L requires app.G2 { type Z = float }
interface M requires app.S<Q = Self.Z[]> { type Z = float }
function f(x: (L as app.G2).Q) -> (int?)[] throws never { x }
function g(x: (app.G2 as app.G2).Q) -> (int?)[] throws never { x }
function h(x: (app.S as app.S).Q) -> string[] throws never { x }
function i(x: (app.G2<Q = bool> as app.G).Out) -> int throws never { x }
function j(x: (M as app.S).Q) -> float[] throws never { x }
"#,
        &["E0001", "E0001"],
    );
    // Under a bound, too.
    rejects(
        declarations,
        r#"
interface L requires app.G2 { }
function f<T extends L>(t: T, x: T.Q) -> (int?)[] throws never { x }
"#,
        &["E0001"],
    );
    // With or without a qualifier.
    accepts(
        declarations,
        r#"
interface L requires app.G2 { }
function g<T extends L>(t: T, x: T.Q) -> (T as app.G2).Q throws never { x }
"#,
    );
}

/// `I0` declares `Item`, and each of `I1..=depth` requires the one before it.
fn chain(depth: usize, last_body: &str) -> String {
    let link = |i: usize| {
        let body = if i == depth { last_body } else { "" };
        format!("interface I{i} requires I{} {{ {body} }}\n", i - 1)
    };
    std::iter::once("interface I0 { type Item }\n".to_owned())
        .chain((1..=depth).map(link))
        .collect()
}

#[test]
fn a_long_requires_chain_is_followed_to_its_end() {
    let consumer = |depth: usize| {
        format!(
            r#"
interface L requires app.I{depth} {{ }}
function f<T extends L>(t: T, x: T.Item) -> T.Item throws never {{ x }}
"#
        )
    };
    // The redeclared member shadows the first one, however far apart.
    accepts(&chain(9, "type Item"), &consumer(9));
    accepts(&chain(70, ""), &consumer(70));
    accepts(&chain(70, "type Item"), &consumer(70));
    // Two members neither of which shadows the other: the whole chain is
    // searched to say so.
    rejects(
        &format!("{}interface Other {{ type Item }}", chain(30, "type Item")),
        "function f<T extends app.I30 & app.Other>(t: T, x: T.Item) -> int throws never { 1 }",
        &["E0001"],
    );
    // A cycle whose arguments grow still ends.
    rejects(
        "",
        r#"
interface A requires B<int> { type X }
interface B<T> requires C<T[]> { type Y }
interface C<T> requires B<T[]> { }
function f<T extends A>(t: T, y: T.Y) -> T.Y throws never { y }
"#,
        &["E0118", "E0118"],
    );
}

#[test]
fn an_ambiguous_projection_says_so_and_how_to_resolve_it() {
    let shapes = assert_same(
        "interface Iter { type Item } interface Reader { type Item }",
        "function bad<S extends app.Iter & app.Reader>(s: S, x: S.Item) -> int throws never { 1 }",
    );
    let [message] = shapes.source.diagnostics.as_slice() else {
        panic!("{:#?}", shapes.source.diagnostics);
    };
    for phrase in [
        "ambiguous associated type `Item`",
        "qualify the projection with one of: `(S as app.Iter).Item`, `(S as app.Reader).Item`",
    ] {
        assert!(message.contains(phrase), "{message}");
    }
    // Two instantiations of one interface are told apart by their arguments.
    let shapes = assert_same(
        "interface Of<T> { type Out }",
        "function bad<S extends app.Of<int> & app.Of<string>>(s: S, x: S.Out) -> int throws never { 1 }",
    );
    let messages = &shapes.source.diagnostics;
    assert!(
        messages.iter().any(
            |message| message.contains("`(S as app.Of<int>).Out`, `(S as app.Of<string>).Out`")
        ),
        "{messages:#?}"
    );
}

#[test]
fn every_required_interface_gives_its_members() {
    // A long chain: a value, a type parameter, and a bound all reach the end.
    let link = |i: usize| {
        let base = i - 1;
        format!("interface I{i} requires I{base} {{ }}\nimplement I{i} for C {{ }}\n")
    };
    let links: String = (1..=12).map(link).collect();
    accepts(
        &format!(
            r#"
interface I0 {{ function deep(self) -> int throws never }}
class C {{ }}
implement I0 for C {{ function deep(self) -> int throws never {{ 1 }} }}
{links}"#
        ),
        r#"
function a(x: app.I12) -> int throws never { x.deep() }
function b<T extends app.I12>(x: T) -> int throws never { x.deep() }
function need<T extends app.I0>(x: T) -> int throws never { x.deep() }
function c<T extends app.I12>(x: T) -> int throws never { need(x) }
function main() -> int throws never { a(app.C {}) + b(app.C {}) + c(app.C {}) }
"#,
    );
    // Many of them, each requiring one more.
    let pair = |i: usize| {
        format!(
            "interface D{i} {{ function m{i}(self) -> int throws never }}\ninterface R{i} requires D{i} {{ }}\n"
        )
    };
    let wide: String = (0..12).map(pair).collect();
    let all: Vec<String> = (0..12).map(|i| format!("R{i}")).collect();
    accepts(
        &format!("{wide}interface Top requires {} {{ }}", all.join(", ")),
        r#"
function a(x: app.Top) -> int throws never { x.m0() + x.m11() }
function b<T extends app.Top>(x: T) -> int throws never { x.m0() + x.m11() }
"#,
    );
}

#[test]
fn a_default_over_a_required_default_stays_open() {
    // Each default reads one that the required interface only defaults, which
    // an implementor may bind to another type.
    let library = r#"
interface Src<T> { type Item = T  function get(self) -> Self.Item throws never }
interface Mid<T> requires Src<T> {
    type Wrapped = Self.Item[]
    type Twice = Self.Wrapped[]
    function many(self) -> Self.Wrapped throws never
}
class G<T> {
    v: T
    implements Src<T> { function get(self) -> T throws never { self.v } }
    implements Mid<T> { function many(self) -> T[] throws never { [self.v] } }
}
interface Has { type V = int  v: Self.V }
interface Has2 requires Has { type U = Self.V?  u: Self.U  function both(self) -> Self.U throws never { self.u } }
class F { a: int, b: int?, implements Has { v as a } implements Has2 { u as b } }
"#;
    rejects(
        library,
        r#"
function up<T>(g: app.G<T>) -> app.Mid<T> throws never { g }
function many(x: app.Mid<int>) -> int[] throws never { x.many() }
function same(x: app.Mid<int>) -> app.Mid<int, Wrapped = int[], Twice = int[][]> throws never { x }
function written(x: app.Mid<int, Wrapped = string>) -> app.Mid<int, Wrapped = string, Twice = string[]> throws never { x }
function in_a_body() -> int throws never {
    let all: app.Mid<int>[] = [app.G<int> { v: 1 }]
    all.length() + many(app.G<int> { v: 1 }).length()
}
function a(f: app.F) -> int? throws never { f.both() }
function b(f: app.F) -> int? throws never { f.upcast<app.Has2>().u }
"#,
        &[
            "E0001", "E0001", "E0001", "E0001", "E0001", "E0001", "E0001",
        ],
    );
    rejects(
        library,
        r#"
interface Local requires app.Mid<int> { type L = Self.Item?  function l(self) -> Self.L throws never }
class C {
    implements app.Src<int> { function get(self) -> int throws never { 1 } }
    implements app.Mid<int> { function many(self) -> int[] throws never { [1] } }
    implements Local { function l(self) -> int? throws never { null } }
}
function up(c: C) -> Local throws never { c }
function l(x: Local) -> int? throws never { x.l() }
"#,
        &["E0001", "E0001"],
    );
}

#[test]
fn a_required_default_is_no_fact_for_the_interface_that_requires_it() {
    rejects(
        r#"
interface Src { type Item = int  function get(self) -> Self.Item throws never }
interface Top requires Src { function top(self) -> Self.Item throws never }
class S {
    implements Src { function get(self) -> int throws never { 1 } }
    implements Top { function top(self) -> int throws never { 2 } }
}
"#,
        r#"
function up(s: app.S) -> app.Top throws never { s }
function a(t: app.Top) -> int throws never { t.top() }
function b<T extends app.Top>(t: T) -> int throws never { t.top() }
"#,
        &["E0001", "E0001"],
    );
}

#[test]
fn a_generic_alias_of_a_package_is_its_body() {
    let library = r#"
interface It { type Item function one(self) -> Self.Item throws never }
interface Needs { function n(self) -> int throws never }
class Ints { v: int
    implements It { type Item = int function one(self) -> int throws never { self.v } }
    implements Needs { function n(self) -> int throws never { 1 } } }
type Pair<T> = (T, T)
type Id<T> = T
type Out<T extends It> = T.Item
type Bound<T extends Needs> = T[]
type Its<T> = It<Item = T>
"#;
    accepts(
        library,
        r#"
class Own { v: string
    implements app.It { type Item = app.Id<app.Id<string>> function one(self) -> string throws never { self.v } } }
implement app.Needs for app.Id<Own> { function n(self) -> int throws never { 2 } }
function a(p: app.Pair<int>) -> int { p.0 + p.1 }
function b(x: app.Out<app.Ints>, y: app.Out<Own>) -> string { y + x.to_string() }
function c(x: app.Bound<Own>) -> int { x.length() }
function d(x: app.Its<string>) -> string { x.one() }
function e() -> string { d(Own { v: "" }) }
"#,
    );
    rejects(
        library,
        r#"
class Bad { x: int }
function a(x: app.Bound<Bad>) -> int { 1 }
function b(x: app.Pair<int, int>) -> int { 1 }
"#,
        &["E0001", "E0001"],
    );
}
