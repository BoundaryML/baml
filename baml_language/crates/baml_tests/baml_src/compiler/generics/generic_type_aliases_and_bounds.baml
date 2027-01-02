// Negative compile-error suite for generic type aliases and cross-parameter
// associated-type bounds.

test "generic alias wrong arity is rejected" {
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        class Response { id: int }
        class Event { kind: string }
        type Message<T> = Response | T;
        function f(x: Message<Event, int>) -> void throws never {}
    ` });
    assert.is_true(diags.length() > 0);
}

test "generic alias unused type parameter is rejected" {
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        type Tagged<T, Tag> = T;
    ` });
    assert.is_true(diags.length() > 0);
    assert.is_true(diags.some((d) -> bool { d.message.includes("Tag") }));
}

test "generic alias bound failure at declaration is rejected" {
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface Eq {
            function eq(self, other: Self) -> bool throws never;
        }
        class NeedsEq<T extends Eq> { value: T }
        type Bad<T> = NeedsEq<T>;
    ` });
    assert.is_true(diags.length() > 0);
}

test "generic alias bound failure at use site is rejected" {
    own diags1 = root.compiler.CompileDiagnostics({ "main.baml": `
        interface Iter {
            type Item;
        }
        type ElementPair<I extends Iter> = (I.Item, I.Item);
        function f(x: ElementPair<int>) -> void throws never {}
    ` });
    assert.is_true(diags1.length() > 0);

    own diags2 = root.compiler.CompileDiagnostics({ "main.baml": `
        class NotComparable { x: int }
        type ComparableList<T extends baml.ops.Compare> = T[];
        function f(xs: ComparableList<NotComparable>) -> void throws never {}
    ` });
    assert.is_true(diags2.length() > 0);
}

test "an alias bound its body repeats is reported once" {
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        class NotComparable { x: int }
        class Sorted<T extends baml.ops.Compare> { items: T[] }
        type SortedOf<T extends baml.ops.Compare> = Sorted<T>;
        function f(xs: SortedOf<NotComparable>[]) -> void throws never {}
    ` });
    assert.equal(diags.length(), 1);
}

test "generic alias missing bound on enclosing generic function is rejected" {
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        type ComparableList<T extends baml.ops.Compare> = T[];
        function f<T>(xs: ComparableList<T>) -> void throws never {}
    ` });
    assert.is_true(diags.length() > 0);
}

test "constructing union generic alias is rejected" {
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        class Response { id: int }
        class Event { kind: string }
        type Message<T> = Response | T;
        function f() -> void throws never {
            let _ = Message<Event> { id: 1 };
        }
    ` });
    assert.is_true(diags.length() > 0);
}

test "named associated type binding on non-interface generic alias is rejected" {
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        class Response { id: int }
        type Message<T> = Response | T;
        function f(x: Message<int, Item = int>) -> void throws never {}
    ` });
    assert.is_true(diags.length() > 0);
    assert.is_true(diags.some((d) -> bool { d.message.includes("Item") }));
}

test "implements for union generic alias is rejected" {
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        class Response { id: int }
        type Message<T> = Response | T;
        implements<T> baml.ToString for Message<T> {
            function to_string(self) -> string throws never { "msg" }
        }
    ` });
    assert.is_true(diags.length() > 0);
}

test "non-regular recursive generic alias is rejected with E0068" {
    root.compiler.AssertHasCode(
        { "main.baml": `
            type Bad<T> = T | Bad<T[]>;
        ` },
        "E0068",
    );
}

test "regular recursive generic alias is rejected with E0068" {
    root.compiler.AssertHasCode(
        { "main.baml": `
            type Tree<T> = T | Tree<T>[];
        ` },
        "E0068",
    );
}

test "a rejected recursive generic alias can be used in a body" {
    for (
        borrow source in [
            `
            type G<T> = T | G<T>[];
            function r() -> int throws never { let x: G<int> = [1]; 2 }
            `,
            `
            type G<T> = T | G<T[]>;
            function f(x: G<int>) -> G<int> throws never { x }
            `,
        ]
    ) {
        root.compiler.AssertHasCode({ "main.baml": source }, "E0068");
    }
}

test "an alias that reaches itself through a generic alias is rejected" {
    root.compiler.AssertHasCode(
        { "main.baml": `
            type A = G<A>;
            type G<T> = T | A;
        ` },
        "E0068",
    );
}

test "an alias that reaches itself through an associated type default is rejected" {
    root.compiler.AssertHasCode(
        { "main.baml": `
            class Wrap<T> { v: T }
            type Boxed<T> = Wrap<T> | Node;
            interface Node { type Next = Boxed<int>; }
        ` },
        "E0068",
    );
}

test "an interface may bound its associated types by an alias of itself" {
    for (
        borrow source in [
            `
            interface Iter { type Item; type Rest extends IterOf<int>; }
            type IterOf<T> = Iter<Item = T>;
            function f<X extends IterOf<int>>(x: X) -> int throws never { 1 }
            `,
            `
            interface Shape { type Parent extends AnyShape; }
            type AnyShape = Shape;
            class C { implements Shape { type Parent = C; } }
            function f<X extends AnyShape>(x: X) -> int throws never { 1 }
            `,
        ]
    ) {
        own diags = root.compiler.CompileSuccessDiagnostics({ "main.baml": source });
        assert.equal(diags.length(), 0);
    }
}

test "an alias may project from an interface that does not lead back to it" {
    // `Item` is looked up in `J`. That says nothing about `I`, whose bound
    // names the alias.
    for (
        borrow source in [
            `
            interface J { type Item; }
            class Q { v: int, implements J { type Item = int; } }
            interface I<X> { type A extends G<Q>; }
            type G<T extends J> = I<T.Item>;
            `,
            `
            interface J { type Item; }
            class Q { v: int, implements J { type Item = int; } }
            interface I<X> { type A extends G<Q>; }
            type G<T extends J> = I<(T as J).Item>;
            `,
        ]
    ) {
        own diags = root.compiler.CompileSuccessDiagnostics({ "main.baml": source });
        assert.equal(diags.length(), 0);
    }
}

test "an alias that projects from a class is taken to look in every interface it names" {
    // A projection from a class is read coarsely, so `I` counts as searched.
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface J { type Item; }
        class Q { v: int, implements J { type Item = int; } }
        interface I<X> { type A extends G; }
        type G = I<(Q as J).Item>;
    ` });
    assert.equal(diags.map((diag) -> string { diag.code }), ["E0145", "E0001"]);
}

test "an alias that reaches itself through the interface of a projection is rejected" {
    for (
        borrow source in [
            // `Item` is found in what `J` requires, which names the alias.
            `
            class Q { v: int }
            interface K<X> { type Item; }
            interface J requires K<G<Q>> {}
            type G<T extends J> = T.Item[];
            `,
            // The same one step later, from the bound of `A`.
            `
            class Q { v: int }
            interface K<X> { type B; }
            interface L requires K<G<Q>> {}
            interface J { type A extends L; }
            type G<T extends J> = T.A.B[];
            `,
        ]
    ) {
        own diags = root.compiler.CompileDiagnostics({ "main.baml": source });
        assert.equal(diags.map((diag) -> string { diag.code }), ["E0068"]);
    }
}

test "an alias that reaches itself through what a defaulted interface requires is rejected" {
    // BUG: this program is valid. The default of `Item` does not depend on
    // what `J` requires, but the cycle check takes reading a default to read
    // the requirements too, so it reports a cycle that is not there.
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface K<X> {}
        interface J requires K<G<int>> { type Item = int; }
        type G<T> = T | J;
    ` });
    assert.equal(diags.map((diag) -> string { diag.code }), ["E0068"]);
}

test "a recursive alias may use a generic alias" {
    own diags = root.compiler.CompileSuccessDiagnostics({ "main.baml": `
        type Wrap<T> = T[];
        type Nested = int | Wrap<Nested>;
        function f(x: Nested) -> int | Nested[] throws never { x }
    ` });
    assert.equal(diags.length(), 0);
}

test "a use of an alias that expands to too large a type is rejected" {
    own source = "type A0<T> = T[];\n";
    for (own i = 1; i <= 24; i += 1) {
        source += `type A${i}<T> = A${i - 1}<(T, T)>;\n`;
    }
    source += "function f(x: A24<int>) -> void throws never {}\n";
    root.compiler.AssertHasCode({ "main.baml": source }, "E0204");
}

test "a long chain of generic aliases is still transparent" {
    own source = "type A0<T> = T | null;\n";
    for (own i = 1; i <= 300; i += 1) {
        source += `type A${i}<T> = A${i - 1}<T>;\n`;
    }
    source += "function f(x: A300<int>) -> int? throws never { x }\n";
    own diags = root.compiler.CompileSuccessDiagnostics({ "main.baml": source });
    assert.equal(diags.length(), 0);
}

test "non-generic recursive Json alias still compiles cleanly" {
    own diags = root.compiler.CompileSuccessDiagnostics({ "main.baml": `
        type Json = null | bool | int | float | string | Json[] | map<string, Json>;
        function id(j: Json) -> Json throws never { j }
    ` });
    assert.equal(diags.length(), 0);
}

test "cross-param wrong writer reports concrete Writer<int, bool> without !error" {
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface Session {
            type Action;
            type State;
        }
        interface Writer<A, S> {
            function write(self, state: S, action: A) -> void throws never;
        }
        class MySession {
            implements Session {
                type Action = int;
                type State = bool;
            }
        }
        class WrongWriter {
            implements Writer<string, int> {
                function write(self, state: int, action: string) -> void throws never {}
            }
        }
        function run<
            S extends Session,
            W extends Writer<S.Action, S.State>,
        >(session: S, writer: W) -> void throws never {}
        function main() -> void throws never {
            run(MySession {}, WrongWriter {});
        }
    ` });
    assert.is_true(diags.length() > 0);
    assert.is_true(
        diags.some((d) -> bool { d.message.includes("Writer<int, bool>") }),
    );
    for (borrow d in diags) {
        assert.is_true(!d.message.includes("!error"));
    }
}

test "cross-param mismatched zip_same is rejected" {
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface Iter {
            type Item;
        }
        class IntIter {
            implements Iter { type Item = int; }
        }
        class StrIter {
            implements Iter { type Item = string; }
        }
        function zip_same<
            A extends Iter,
            B extends Iter<Item = A.Item>,
        >(a: A, b: B) -> void throws never {}
        function main() -> void throws never {
            zip_same(IntIter {}, StrIter {});
        }
    ` });
    assert.is_true(diags.length() > 0);
}

test "cross-param ambiguous bare projection reports ambiguity diagnostic" {
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface Iter { type Item; }
        interface Reader { type Item; }
        interface Sink<T> { function accept(self, v: T) -> void throws never; }
        function bad<
            S extends Iter & Reader,
            W extends Sink<S.Item>,
        >(s: S, w: W) -> void throws never {}
    ` });
    assert.is_true(diags.some((d) -> bool {
        d.message.includes("ambiguous associated type `Item`")
            && d.message.includes("qualify the projection")
    }));
}

test "cross-param cyclic non-interface bound is rejected" {
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        function cyc<A extends B.Out, B extends A.Out>() -> void throws never {}
    ` });
    assert.is_true(diags.length() > 0);
}

test "coherence detects overlapping impl through generic class alias" {
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface Marker {
            function mark(self) -> int throws never;
        }
        class Box<T> { value: T }
        type BoxAlias<T> = Box<T>;
        implements Marker for Box<int> {
            function mark(self) -> int throws never { self.value }
        }
        implements Marker for BoxAlias<int> {
            function mark(self) -> int throws never { self.value }
        }
    ` });
    assert.is_true(diags.length() > 0);
}

test "self-referential generic alias bound is rejected without stack overflow" {
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface I<T> {}
        type A<T extends I<A<T>>> = I<T>;
    ` });
    assert.is_true(diags.length() > 0);
}

test "associated type pin inherited through generic alias validates bound" {
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface Marker {
            function mark(self) -> int throws never;
        }
        interface Iter {
            type Item extends Marker;
        }
        type Pinned<T> = Iter<Item = T>;
        function f<X extends Pinned<int>>(x: X) -> void throws never {}
    ` });
    assert.is_true(diags.length() > 0);
    assert.is_true(diags.some((d) -> bool {
        d.message.includes("int") && d.message.includes("Marker")
    }));
}

test "a wildcard in an argument of a generic alias is rejected once, where it is written" {
    for (
        borrow body in [
            "let x: Pair<_> = (1, \"x\"); 1",
            "let x: Pair<int[] | _> = (1, \"x\"); 1",
            "let x: Id<Id<_>> = 1; 1",
            "let x: RealBox<Id<_>>[] = [RealBox { value: 1 }]; 1",
            "let x: ViewOf<_> = view; 1",
            "let x: Bounded<_> = [1]; 1",
            "match (1) { let y: Id<_> => y }",
            "identity<Id<_>>(1)",
        ]
    ) {
        own source = `
            type Id<T> = T;
            type Pair<T> = (T, T);
            type Bounded<T extends baml.ops.Compare> = T[];
            class RealBox<T> { value: T }
            interface View<T> { type Item = T; }
            type ViewOf<T> = View<T>;
            function identity<T>(x: T) -> T throws never { x }
            function f(view: View<int, Item = int>) -> int throws never { ${body} }
        `;
        own diags = root.compiler.CompileDiagnostics({ "main.baml": source });
        assert.equal(diags.length(), 1);
        root.compiler.AssertHasMessage(
            { "main.baml": source },
            "not allowed in an argument of a generic type alias",
        );
    }
}

test "a wildcard outside the arguments of a generic alias is still inferred" {
    own diags = root.compiler.CompileSuccessDiagnostics({ "main.baml": `
        class RealBox<T> {
            value: T
            function new(x: T) -> RealBox<T> throws never { RealBox { value: x } }
        }
        type Box<T> = RealBox<T>;
        interface View<T> { type Item = T; }
        type ViewOf<T> = View<T>;
        function f(view: View<int, Item = int>) -> int throws never {
            let written: RealBox<_> = RealBox { value: 1 };
            let literal = Box { value: 2 };
            let called = Box.new(3);
            let direct: View<_> = view;
            let pinned: ViewOf<int, Item = _> = view;
            written.value + literal.value + called.value
        }
    ` });
    assert.equal(diags.length(), 0);
}

test "overlapping blocks are found when a union hides the overlap" {
    // With `W` as `unknown`, `(U | W)[]` is `unknown[]`, so both blocks are
    // for `Triple<unknown, unknown[], unknown[]>`.
    root.compiler.AssertHasMessage(
        { "main.baml": `
            interface I {}
            class Triple<A, B, C> { a: A, b: B, c: C }
            implement<T> I for Triple<unknown, T, T> {}
            implement<W, U> I for Triple<W, U, (U | W)[]> {}
        ` },
        "overlapping interface implementations",
    );
}

test "a class listed twice in a union is one member of it" {
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        class Known { kind: "known", v: int }
        class Other { kind: "other", @baml.json.Fallback raw: map<string, json> }
        type Either = Known | Other;
        class Holder { a: Either | Other, b: Known | Other | Other }
    ` });
    assert.equal(diags.length(), 0);
}

test "an argument of a generic alias is checked as it is written" {
    // `Out<..>` stands for a member of its argument, so the argument is gone
    // from the type the alias is replaced by.
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface Iter { type Item; }
        interface Marker {}
        class Needs<V extends Marker> { v: V }
        class Holder<U> { u: U }
        implement<U> Iter for Holder<U> { type Item = int; }
        class Bad { n: int }
        type Out<T extends Iter> = T.Item
        type Wrap<T> = Holder<T>
        function through_member(x: Out<Holder<Needs<Bad>>>) -> int throws never { x }
        function kept(x: Wrap<Needs<Bad>>) -> int throws never { 1 }
        type Id<T> = T
        function nested(x: Id<Id<Needs<Bad>>>) -> int throws never { 1 }
    ` });
    // One error for each function: an argument that is itself a use of an
    // alias is not judged again by the alias around it.
    assert.equal(diags.map((diag) -> string { diag.code }), ["E0001", "E0001", "E0001"]);
}

test "blocks whose common instance fails a bound do not overlap" {
    // The two meet only at `Pair<int, int[]>`, where `U` is `int[]`, which
    // does not implement `Marker`. `U` is found as `T[]` with `T` being `int`.
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface Marker {}
        class Pair<A, B> { a: A, b: B }
        interface D { function d(self) -> string throws never; }
        implement<U extends Marker> D for Pair<int, U> { function d(self) -> string throws never { "first" } }
        implement<T> D for Pair<T, T[]> { function d(self) -> string throws never { "second" } }
    ` });
    assert.equal(diags.map((diag) -> string { diag.message }), []);
}

test "blocks that meet at more than one type overlap if any of them meets the bounds" {
    // The second block's argument covers the first's union two ways. `X` is
    // `Wrap<int>` one way, which fails `Marker`, and `Wrap<string>` the other,
    // which meets it.
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface Marker {}
        interface I {}
        class Box<T> { value: T }
        class Wrap<T> { value: T }
        class Pair<A, B> { a: A, b: B }
        implement Marker for Wrap<string> {}
        implement<X extends Marker> I for Pair<X, Box<int> | Box<string>> {}
        implement<T, U> I for Pair<Wrap<T>, Box<T> | Box<U>> {}
    ` });
    assert.equal(diags.map((diag) -> string { diag.code }), ["E0132"]);
}

test "a recursive alias of an interface is that interface as a type" {
    // A use of `Rec` stays a reference by name, so the alias is what fills
    // in the default `B = string`: `D` binds `B` to `int` and is no `Rec`.
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface Two { type A; type B = string; function b(self) -> Self.B throws never; }
        type Rec = Two<A = Rec[]>;
        class D { v: int }
        implement Two for D { type A = Rec[]; type B = int; function b(self) -> int throws never { 7 } }
        class S { v: int }
        implement Two for S { type A = Rec[]; function b(self) -> string throws never { "s" } }
        function read(x: Rec) -> string throws never { x.b() }
        function good() -> string throws never { read(S { v: 1 }) }
        function bad() -> string throws never { read(D { v: 1 }) }
    ` });
    assert.equal(diags.map((diag) -> string { diag.code }), ["E0001"]);
}

test "a recursive alias of an interface has to bind what has no default" {
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface Two { type A; type B; }
        type Rec = Two<A = Rec>;
        function read(x: Rec) -> int throws never { 1 }
    ` });
    assert.equal(diags.map((diag) -> string { diag.code }), ["E0001"]);
}

test "a recursive alias of an interface is a bound and a requires and implements target" {
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface Node { type Kids; }
        type AnyNode = Node<Kids = AnyNode[]>;
        type Renamed = AnyNode;
        interface Sub requires AnyNode {}
        class Q { v: int }
        implements AnyNode for Q { type Kids = AnyNode[]; }
        implements Sub for Q {}
        function want<N extends Node>(n: N) -> int throws never { 1 }
        function bounded<N extends Renamed>(n: N) -> int throws never { want(n) }
        function use(q: Q) -> int throws never { want(q) + bounded(q) }
    ` });
    assert.equal(diags.map((diag) -> string { diag.code }), []);
}

test "a recursive alias of an interface means the same from another package" {
    // As a bound `dep.Rec` is what is written, which leaves `B` open, and
    // as a type it has the default `B = string`.
    own dep = root.compiler.CompileFixturePackage({ "main.baml": `
        interface Two { type A; type B = string; function b(self) -> Self.B throws never; }
        type Rec = Two<A = Rec[]>;
        function first(all: Rec[]) -> Rec throws never { all[0] }
    ` });
    own diags = root.compiler.CompileDiagnostics(
        {
            "main.baml": `
                class D { v: int }
                implement dep.Two for D {
                    type A = dep.Rec[];
                    type B = int;
                    function b(self) -> int throws never { 7 }
                }
                function bounded<T extends dep.Rec>(x: T) -> int throws never { 1 }
                function meets_the_bound() -> int throws never { bounded(D { v: 1 }) }
                function typed(x: dep.Rec) -> string throws never { x.b() }
                function is_no_rec() -> string throws never { typed(D { v: 1 }) }
                function nor_an_element() -> string throws never { dep.first([D { v: 1 }]).b() }
            `,
        },
        packages = { "dep": dep },
    );
    assert.equal(diags.map((diag) -> string { diag.code }), ["E0001", "E0001"]);
}

test "an alias with parameters in a throws clause is one shared set of errors" {
    // Throwing one member covers the alias, as it does for an alias without
    // parameters.
    root.compiler.AssertSuccessLacksMessage(
        { "main.baml": `
            type Errors<T> = T | string
            function throws_one() -> int throws Errors<int> { throw 1 }
        ` },
        "extraneous throws",
    );
    root.compiler.AssertSuccessHasMessage(
        { "main.baml": `
            type Errors<T> = T | string
            function throws_none() -> int throws Errors<int> | bool { throw true }
        ` },
        "extraneous throws declaration: Errors<int>",
    );
    // An alias that the used alias's body names is part of that use. One
    // the clause writes as well is a declaration of its own.
    root.compiler.AssertSuccessLacksMessage(
        { "main.baml": `
            type Base = int | string
            type Errors<T> = Base | T
            function throws_one() -> int throws Errors<bool> { throw true }
        ` },
        "extraneous throws",
    );
    root.compiler.AssertSuccessHasMessage(
        { "main.baml": `
            type Base = int | string
            type Errors<T> = Base | T
            function throws_one() -> int throws Base | Errors<bool> { throw true }
        ` },
        "extraneous throws declaration: Base",
    );
    // `Errors<int>?` is `Errors<int> | null`.
    root.compiler.AssertSuccessLacksMessage(
        { "main.baml": `
            type Errors<T> = T | string
            function throws_one() -> int throws Errors<int>? { throw 1 }
        ` },
        "string",
    );
}

test "a bound an alias argument fails is one error in an annotation with an inference hole" {
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        class Bad { x: int }
        class Sorted<T extends baml.ops.Compare> { items: T[] }
        type SortedOf<T extends baml.ops.Compare> = Sorted<T>;
        class Two<A, B> { a: A?, b: B }
        function f() -> void throws never {
            let x: Two<SortedOf<Bad>, _> = Two { a: null, b: 1 };
        }
    ` });
    assert.equal(diags.map((diag) -> string { diag.code }), ["E0001"]);
}

test "a class's associated type may be in the header of its block for another interface" {
    // `Foo.Item` is found among the blocks of the interfaces that declare
    // `Item`. A block of `Conv` is not one, so its header is not read.
    for (
        borrow declarations in [
            "implement Conv<Foo.Item> for Foo {}",
            "implement Conv<A> for Foo {} type A = Foo.Item | string;",
            "type A = Foo.Item | string; implement Conv<A> for Foo {}",
            // The alias is lowered before any block is asked about.
            "type A = Foo.Item | string; implement Conv<A> for Foo {} function f(x: A) -> int throws never { 1 }",
            "type A = Foo.Item | string; implement Conv<A> for Foo {} class Holder { a: A }",
            "implement<T extends Conv<Foo.Item>> Conv<string> for Box<T> {}",
        ]
    ) {
        own diags = root.compiler.CompileDiagnostics({ "main.baml": `
            interface Iter { type Item; }
            interface Conv<T> {}
            class Foo { n: int }
            class Box<T> { v: T }
            implement Iter for Foo { type Item = int; }
            ${declarations}
        ` });
        assert.equal(diags.map((diag) -> string { diag.code }), []);
    }

    // BUG: the block that binds `Item` may not mention it in its own header,
    // though `Lexer.Item` is `int` whatever `Streams<S>` is:
    //
    //     interface Streams<T> { type Item; }
    //     class Lexer { n: int }
    //     type S = Lexer.Item | string
    //     implement Streams<S> for Lexer { type Item = int; }
    //
    // That is E0002 and E0001, and with `function f(x: S)` beside it the
    // compiler panics on a query cycle, so it cannot be a case here.
}
