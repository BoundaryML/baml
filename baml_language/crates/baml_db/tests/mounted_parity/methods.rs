//! Finding a method on a value of a library's class.
//!
//! In each consumer, `push` decides the element type of `app.empty()` only
//! after the member was looked up, so the lookup sees `Bag<_>`.

use super::{accepts, assert_same, rejects};

const BAG: &str = "
class Bag<T> { items: T[] }
function empty<T>() -> Bag<T> throws never { Bag<T> { items: [] } }";

/// `consumer` is rejected with exactly the errors `expected`: each a code and
/// a part of its message.
#[track_caller]
fn rejects_saying(library: &str, consumer: &str, expected: &[(&str, &str)]) {
    let shapes = assert_same(library, consumer);
    let found = &shapes.source.diagnostics;
    let codes: Vec<&str> = expected.iter().map(|(code, _)| *code).collect();
    assert_eq!(shapes.source.errors, codes, "{found:#?}");
    let errors = found.iter().filter(|line| line.starts_with("Error"));
    for (error, (_, words)) in errors.zip(expected) {
        assert!(error.contains(words), "`{words}` is not in {error}");
    }
}

#[test]
fn a_partly_inferred_receiver_finds_the_method_it_will_have() {
    let library = &format!(
        "{BAG}
function maybe<T>() -> Bag<T>? throws never {{ Bag<T> {{ items: [] }} }}
interface Size {{ function size(self) -> int throws never }}
implement<T> Size for Bag<T> {{ function size(self) -> int throws never {{ 1 }} }}
interface Strings {{ function size(self) -> int throws never }}
implement Strings for Bag<string> {{ function size(self) -> int throws never {{ 2 }} }}
interface Parent {{ function rank(self) -> int throws never }}
interface Child requires Parent {{ function rank(self) -> int throws never }}
implement<T> Parent for Bag<T> {{ function rank(self) -> int throws never {{ 1 }} }}
implement<T> Child for Bag<T> {{ function rank(self) -> int throws never {{ 2 }} }}"
    );
    accepts(
        library,
        "
// An impl for one element type does not clash with the general one.
function call() -> int throws never { let b = app.empty(); let n = b.size(); b.items.push(1); n }
function value() -> int throws never { let b = app.empty(); let g = b.size; b.items.push(1); g() }
// The most derived interface wins.
function derived() -> int throws never { let b = app.empty(); let n = b.rank(); b.items.push(1); n }
function optional() -> int? throws never { let b = app.maybe(); let n = b?.rank(); b?.items?.push(1); n }
function rigid<T>(b: app.Bag<T>) -> int throws never { b.size() + b.rank() }
function closed(b: app.Bag<int>) -> int throws never { b.size() + b.rank() }
function stdlib() -> int throws never { let s = baml.Set.new(); let g = s.iter; s.add(1); g().count() }",
    );
    // `string` is where the two impls do clash.
    rejects_saying(
        library,
        "function f(b: app.Bag<string>) -> int throws never { b.size() }",
        &[("E0121", "`app.Size`, `app.Strings`;")],
    );
}

#[test]
fn a_partly_inferred_receiver_is_typed_by_the_impl_not_the_interface() {
    let library = &format!(
        "{BAG}
interface Throwing {{ function quiet(self) -> int throws string
    function loud(self) -> int throws string }}
implement<T> Throwing for Bag<T> {{ function quiet(self) -> int throws never {{ 1 }}
    function loud(self) -> int throws string {{ throw \"x\" }} }}
interface Wide {{ function narrow(self) -> int | string throws never }}
implement<T> Wide for Bag<T> {{ function narrow(self) -> int throws never {{ 1 }} }}
interface First<T> {{ function first(self) -> T? throws never }}
implement<T> First<T> for Bag<T> {{ function first(self) -> T? throws never {{ self.items.at(0) }} }}
interface Pair {{ function pair<U>(self, other: U) -> U throws never }}
implement<T> Pair for Bag<T> {{ function pair<U>(self, other: U) -> U throws never {{ other }} }}
interface Defaulted {{ function fixed(self) -> int throws never {{ 3 }} }}
implement<T> Defaulted for Bag<T> {{ }}
type Alias<T> = Bag<T>
function aliased<T>() -> Alias<T> throws never {{ Bag<T> {{ items: [] }} }}
class Two<A, B> {{ a: A[], b: B[] }}
function two<A, B>() -> Two<A, B> throws never {{ Two<A, B> {{ a: [], b: [] }} }}
interface Second<X> {{ type Out
    function second(self) -> Self.Out throws never
    function same(self) -> Self throws never }}
implement<A, B> Second<B> for Two<A, B> {{ type Out = B[]
    function second(self) -> B[] throws never {{ self.b }}
    function same(self) -> Two<A, B> throws never {{ self }} }}"
    );
    accepts(
        library,
        "
function quiet() -> int throws never { let b = app.empty(); let n = b.quiet(); b.items.push(1); n }
function narrow() -> int throws never { let b = app.empty(); let n = b.narrow(); b.items.push(1); n }
function first() -> int? throws never { let b = app.empty(); let n = b.first(); b.items.push(1); n }
function pair() -> string throws never { let b = app.empty(); let n = b.pair(\"x\"); b.items.push(1); n }
function fixed() -> int throws never { let b = app.empty(); let n = b.fixed(); b.items.push(1); n }
function alias() -> int throws never { let b = app.aliased(); let n = b.quiet(); b.items.push(1); n }
function second() -> string[] throws never { let t = app.two(); let n = t.second(); t.a.push(1); t.b.push(\"s\"); n }
function same() -> app.Two<int, string> throws never { let t = app.two(); let n = t.same(); t.a.push(1); t.b.push(\"s\"); n }",
    );
    rejects(
        library,
        "
function loud() -> int throws never { let b = app.empty(); let n = b.loud(); b.items.push(1); n }
function first() -> string? throws never { let b = app.empty(); let n = b.first(); b.items.push(1); n }",
        &["E0096", "E0001"],
    );
}

#[test]
fn a_bounded_or_pinned_impl_types_a_partly_inferred_receiver_too() {
    let library = &format!(
        "{BAG}
function maybe<T>() -> Bag<T>? throws never {{ Bag<T> {{ items: [] }} }}
interface Label {{ function label(self) -> string throws never }}
implement Label for int {{ function label(self) -> string throws never {{ \"i\" }} }}
interface Wide {{ function narrow(self) -> int | string throws string }}
implement<T extends Label> Wide for Bag<T> {{ function narrow(self) -> int throws never {{ 1 }} }}
interface Pinned {{ function pinned(self) -> int | string throws never }}
implement Pinned for Bag<int> {{ function pinned(self) -> int throws never {{ 1 }} }}
interface First<T> {{ function first(self) -> T? throws never }}
implement<T extends Label> First<T> for Bag<T> {{ function first(self) -> T? throws never {{ self.items.at(0) }} }}
interface Pair {{ function pair<U>(self, other: U) -> U? throws never }}
implement<T extends Label> Pair for Bag<T> {{ function pair<V>(self, other: V) -> V throws never {{ other }} }}
interface Defaulted {{ function fixed(self) -> int throws never {{ 3 }} }}
implement<T extends Label> Defaulted for Bag<T> {{ }}
interface Contents {{ type Out
    function contents(self) -> Self.Out[] throws never
    function same(self) -> Self throws never }}
implement<T extends Label> Contents for Bag<T> {{ type Out = T
    function contents(self) -> Self.Out[] throws never {{ self.items }}
    function same(self) -> Self throws never {{ self }} }}
interface Each {{ function each<E>(self, f: (int) -> int throws E) -> int throws E }}
implement<T extends Label> Each for Bag<T> {{ function each<E>(self, f: (int) -> int throws E) -> int throws E {{ f(1) }} }}"
    );
    accepts(
        library,
        "
function narrow() -> int throws never { let b = app.empty(); let n = b.narrow(); b.items.push(1); n }
function optional() -> int? throws never { let b = app.maybe(); let n = b?.narrow(); b?.items?.push(1); n }
function pinned() -> int throws never { let b = app.empty(); let n = b.pinned(); b.items.push(1); n }
function first() -> int? throws never { let b = app.empty(); let n = b.first(); b.items.push(1); n }
function pair() -> string throws never { let b = app.empty(); let n = b.pair(\"x\"); b.items.push(1); n }
function written() -> string throws never { let b = app.empty(); let n = b.pair<string>(\"x\"); b.items.push(1); n }
function fixed() -> int throws never { let b = app.empty(); let n = b.fixed(); b.items.push(1); n }
function contents() -> int[] throws never { let b = app.empty(); let n = b.contents(); b.items.push(1); n }
function same() -> app.Bag<int> throws never { let b = app.empty(); let n = b.same(); b.items.push(1); n }
function each() -> int throws never { let b = app.empty(); let n = b.each((x: int) -> int { x + 1 }); b.items.push(1); n }",
    );
    // The impl's bound still holds for the element type found later.
    rejects_saying(
        library,
        "
function unlabeled() -> int throws never { let b = app.empty(); let n = b.narrow(); b.items.push(\"s\"); n }
function narrow() -> string throws never { let b = app.empty(); let n = b.narrow(); b.items.push(1); n }",
        &[
            ("E0001", "type `string` does not implement interface"),
            ("E0001", "mismatched types"),
        ],
    );
}

#[test]
fn several_interfaces_with_one_method_are_ambiguous() {
    // Declared in an order that is not the one reports list them in.
    let library = &format!(
        "{BAG}
interface Size {{ function size(self) -> int throws never }}
interface Size2 {{ function size(self) -> int throws never }}
implement<T> Size2 for Bag<T> {{ function size(self) -> int throws never {{ 2 }} }}
implement<T> Size for Bag<T> {{ function size(self) -> int throws never {{ 1 }} }}
class Own<T> {{ items: T[]
    function size(self) -> int throws never {{ 0 }} }}
function own<T>() -> Own<T> throws never {{ Own<T> {{ items: [] }} }}
implement<T> Size2 for Own<T> {{ function size(self) -> int throws never {{ 2 }} }}
implement<T> Size for Own<T> {{ function size(self) -> int throws never {{ 1 }} }}
interface Conv<T> {{ function conv(self) -> T throws never }}
class C {{
    implements Conv<string> {{ function conv(self) -> string throws never {{ \"\" }} }}
    implements Conv<int> {{ function conv(self) -> int throws never {{ 1 }} }}
}}
interface Zed {{ function m(self) -> int throws never }}
interface Abc {{ function m(self) -> int throws never }}
interface Both requires Zed, Abc {{ }}
class P {{
    implements Zed {{ function m(self) -> int throws never {{ 1 }} }}
    implements Abc {{ function m(self) -> int throws never {{ 2 }} }}
}}
class Q {{
    implements Zed {{ function m(self) -> int throws never {{ 1 }} }}
    implements Abc {{ function m(self) -> int throws never {{ 2 }} }}
}}"
    );
    let sizes = ("E0121", "`app.Size`, `app.Size2`;");
    let by_name = ("E0121", "`app.Abc`, `app.Zed`;");
    rejects_saying(
        library,
        "
function call() -> int throws never { let b = app.empty(); let n = b.size(); b.items.push(1); n }
function value() -> unknown throws never { let b = app.empty(); let n = b.size; b.items.push(1); n }
// The class's own method does not settle it.
function own() -> int throws never { let b = app.own(); let n = b.size(); b.items.push(1); n }
function twice(c: app.C) -> unknown throws never { c.conv() }
function required(b: app.Both) -> unknown throws never { b.m() }
function bounded<T extends app.Both>(b: T) -> unknown throws never { b.m() }
function union(b: app.P | app.Q) -> unknown throws never { b.m() }
// Bounds are listed as they are written.
function bounds<T extends app.Zed & app.Abc>(b: T) -> unknown throws never { b.m() }",
        &[
            sizes,
            sizes,
            sizes,
            (
                "E0121",
                "`app.Conv<int>`, `app.Conv<string>`; unqualified calls will be ambiguous — \
                 use obj.upcast<app.Conv<int>>().conv() or obj.upcast<app.Conv<string>>().conv()",
            ),
            by_name,
            by_name,
            by_name,
            ("E0121", "`app.Zed`, `app.Abc`;"),
        ],
    );
    accepts(
        library,
        "function f() -> int throws never { let b = app.own(); let n = b.upcast<app.Size>().size(); b.items.push(1); n }",
    );
}

#[test]
fn a_default_implementation_competes_with_the_written_ones() {
    let library = &format!(
        "{BAG}
interface Chk {{ function check(self) -> int | string throws never }}
default implements<T> Chk for T {{ function check(self) -> int | string throws never {{ 1 }} }}
class Written<T> {{ items: T[] }}
function written<T>() -> Written<T> throws never {{ Written<T> {{ items: [] }} }}
implement<T> Chk for Written<T> {{ function check(self) -> int throws never {{ 2 }} }}
class Clash<T> {{ items: T[] }}
function clash<T>() -> Clash<T> throws never {{ Clash<T> {{ items: [] }} }}
interface Alt {{ function check(self) -> int throws never }}
implement<T> Alt for Clash<T> {{ function check(self) -> int throws never {{ 2 }} }}"
    );
    accepts(
        library,
        "
function default() -> int | string throws never { let b = app.empty(); let n = b.check(); b.items.push(1); n }
// The class's own impl of the same interface replaces the default.
function written() -> int throws never { let b = app.written(); let n = b.check(); b.items.push(1); n }",
    );
    // Another interface's impl does not.
    let both = ("E0121", "`app.Alt`, `app.Chk`;");
    rejects_saying(
        library,
        "
function open() -> int throws never { let b = app.clash(); let n = b.check(); b.items.push(1); n }
function rigid<T>(b: app.Clash<T>) -> int throws never { b.check() }",
        &[both, both],
    );
}

#[test]
fn a_method_without_self_is_not_called_on_a_value() {
    let library = &format!(
        "{BAG}
interface Make {{ function make() -> int throws never }}
implement<T> Make for Bag<T> {{ function make() -> int throws never {{ 1 }} }}
interface Defaulted {{ function fixed() -> int throws never {{ 2 }} }}
class Widget {{
    v: int
    function own() -> int throws never {{ 1 }}
    implements Make {{ function make() -> int throws never {{ 1 }} }}
    implements Defaulted {{ }}
}}"
    );
    let named = (
        "E0001",
        "method `make` on interface `Make` has no `self` receiver",
    );
    rejects_saying(
        library,
        "
// Another interface than the library's.
interface Make { }
function open() -> int throws never { let b = app.empty(); let n = b.make(); b.items.push(1); n }
function rigid<T>(b: app.Bag<T>) -> int throws never { b.make() }
function call(w: app.Widget) -> int throws never { w.make() }
function value(w: app.Widget) -> unknown throws never { w.make }
function default(w: app.Widget) -> int throws never { w.fixed() }
// The class's own static names no interface.
function own(w: app.Widget) -> int throws never { w.own() }",
        &[
            named,
            named,
            named,
            named,
            (
                "E0001",
                "method `fixed` on interface `Defaulted` has no `self` receiver",
            ),
            ("E0001", "method `own` has no `self` receiver"),
        ],
    );
    // Nor does a consumer without a `Make` of its own lose the name.
    rejects_saying(
        library,
        "function call(w: app.Widget) -> int throws never { w.make() }",
        &[named],
    );
    accepts(
        library,
        "function f() -> int throws never { app.Widget.own() + (app.Widget as app.Make).make() }",
    );
}

#[test]
fn an_interface_field_is_read_through_its_interface() {
    let library = "
interface Named { name: string }
class Bag<T> { items: T[], title: string,
    implements Named { name as title } }
function empty<T>() -> Bag<T> throws never { Bag<T> { items: [], title: \"x\" } }
class Mixed<T> { items: T[], title: string,
    implements Named { name as title } }
function mixed<T>() -> Mixed<T> throws never { Mixed<T> { items: [], title: \"x\" } }
interface Namer { function name(self) -> string throws never }
implement<T> Namer for Mixed<T> { function name(self) -> string throws never { \"y\" } }
interface Aka { name: string }
class Two<T> { items: T[], title: string,
    implements Named { name as title }
    implements Aka { name as title } }
function two<T>() -> Two<T> throws never { Two<T> { items: [], title: \"x\" } }";
    let hint = ("E0007", "use obj.upcast<app.Named>().name");
    rejects_saying(
        library,
        "
function read() -> string throws never { let b = app.empty(); let n = b.name; b.items.push(1); n }
function call() -> string throws never { let b = app.empty(); let n = b.name(); b.items.push(1); n }
function rigid<T>(b: app.Bag<T>) -> string throws never { b.name }
function method_too() -> string throws never { let b = app.mixed(); let n = b.name; b.items.push(1); n }
function two() -> string throws never { let b = app.two(); let n = b.name; b.items.push(1); n }",
        &[
            hint,
            hint,
            hint,
            hint,
            ("E0131", "`app.Aka`, `app.Named`;"),
        ],
    );
    accepts(
        library,
        "function f() -> string throws never { let b = app.empty(); let n = b.upcast<app.Named>().name; b.items.push(1); n }",
    );
}

#[test]
fn an_associated_types_bound_provides_its_members() {
    let library = "
interface Labeled { function label(self) -> string throws never }
interface Holder<K> { type Item extends Labeled
    type Free
    function item(self) -> Self.Item throws never
    function free(self) -> Self.Free throws never }
class Tag { implements Labeled { function label(self) -> string throws never { \"t\" } } }
class Box { implements Holder<int> { type Item = Tag
    type Free = int
    function item(self) -> Tag throws never { Tag {} }
    function free(self) -> int throws never { 1 } } }";
    accepts(
        library,
        "
function symbolic<H extends app.Holder<int>>(h: H) -> string throws never { h.item().label() }
function concrete(b: app.Box) -> string throws never { b.item().label() }",
    );
    rejects(
        library,
        "function f<H extends app.Holder<int>>(h: H) -> string throws never { h.free().label() }",
        &["E0007"],
    );
}

#[test]
fn a_method_without_self_is_not_called_on_a_partly_known_value() {
    let library = &format!(
        "{BAG}
interface Label {{ function label(self) -> string throws never }}
implement Label for int {{ function label(self) -> string throws never {{ \"i\" }} }}
interface Make {{ function make() -> int throws never }}
implement<T extends Label> Make for Bag<T> {{ function make() -> int throws never {{ 1 }} }}
interface Give {{ function give(n: int) -> int throws never }}
implement Give for Bag<int> {{ function give(n: int) -> int throws never {{ n }} }}"
    );
    rejects(
        library,
        "
function path() -> int throws never { let b = app.empty(); let n = b.make() + b.give(4); b.items.push(1); n }
function member() -> int throws never { let b = app.empty(); let n = [b][0].make() + [b][0].give(4); b.items.push(1); n }",
        &["E0001", "E0001", "E0001", "E0001"],
    );
}

/// A default's result can go straight to a variable a lambda captures, or to
/// a field.
#[test]
fn a_default_call_writes_to_any_destination() {
    accepts(
        "interface F { function make() -> int throws never { 7 }
  function use(self) -> int throws never { 8 } }",
        "
class Out { n: int }
class A { implements app.F {
  function make() -> int throws never { 9 }
  function use(self) -> int throws never {
    let x: int = 0; let run = () -> int { x = default.use(); x }; run();
    let y: int = 0; let get = () -> int { y }; y = default.use();
    let out = Out { n: 0 }; out.n = default.use(); get() + out.n } } }",
    );
}
