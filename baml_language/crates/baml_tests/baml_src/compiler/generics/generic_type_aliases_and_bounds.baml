// Negative compile-error suite for generic type aliases and cross-parameter
// associated-type bounds.

test "generic alias wrong arity is rejected" {
    let diags = root.compiler.CompileDiagnostics({ "main.baml": `
        class Response { id: int }
        class Event { kind: string }
        type Message<T> = Response | T;
        function f(x: Message<Event, int>) -> void throws never {}
    ` });
    assert.is_true(diags.length() > 0);
}

test "generic alias unused type parameter is rejected" {
    let diags = root.compiler.CompileDiagnostics({ "main.baml": `
        type Tagged<T, Tag> = T;
    ` });
    assert.is_true(diags.length() > 0);
    assert.is_true(diags.some((d) -> bool { d.message.includes("Tag") }));
}

test "generic alias bound failure at declaration is rejected" {
    let diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface Eq {
            function eq(self, other: Self) -> bool throws never;
        }
        class NeedsEq<T extends Eq> { value: T }
        type Bad<T> = NeedsEq<T>;
    ` });
    assert.is_true(diags.length() > 0);
}

test "generic alias bound failure at use site is rejected" {
    let diags1 = root.compiler.CompileDiagnostics({ "main.baml": `
        interface Iter {
            type Item;
        }
        type ElementPair<I extends Iter> = (I.Item, I.Item);
        function f(x: ElementPair<int>) -> void throws never {}
    ` });
    assert.is_true(diags1.length() > 0);

    let diags2 = root.compiler.CompileDiagnostics({ "main.baml": `
        class NotComparable { x: int }
        type ComparableList<T extends baml.ops.Compare> = T[];
        function f(xs: ComparableList<NotComparable>) -> void throws never {}
    ` });
    assert.is_true(diags2.length() > 0);
}

test "an alias bound its body repeats is reported once" {
    let diags = root.compiler.CompileDiagnostics({ "main.baml": `
        class NotComparable { x: int }
        class Sorted<T extends baml.ops.Compare> { items: T[] }
        type SortedOf<T extends baml.ops.Compare> = Sorted<T>;
        function f(xs: SortedOf<NotComparable>[]) -> void throws never {}
    ` });
    assert.equal(diags.length(), 1);
}

test "generic alias missing bound on enclosing generic function is rejected" {
    let diags = root.compiler.CompileDiagnostics({ "main.baml": `
        type ComparableList<T extends baml.ops.Compare> = T[];
        function f<T>(xs: ComparableList<T>) -> void throws never {}
    ` });
    assert.is_true(diags.length() > 0);
}

test "constructing union generic alias is rejected" {
    let diags = root.compiler.CompileDiagnostics({ "main.baml": `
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
    let diags = root.compiler.CompileDiagnostics({ "main.baml": `
        class Response { id: int }
        type Message<T> = Response | T;
        function f(x: Message<int, Item = int>) -> void throws never {}
    ` });
    assert.is_true(diags.length() > 0);
    assert.is_true(diags.some((d) -> bool { d.message.includes("Item") }));
}

test "implements for union generic alias is rejected" {
    let diags = root.compiler.CompileDiagnostics({ "main.baml": `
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
        let source in [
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
        let source in [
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
        let diags = root.compiler.CompileSuccessDiagnostics({ "main.baml": source });
        assert.equal(diags.length(), 0);
    }
}

test "a recursive alias may use a generic alias" {
    let diags = root.compiler.CompileSuccessDiagnostics({ "main.baml": `
        type Wrap<T> = T[];
        type Nested = int | Wrap<Nested>;
        function f(x: Nested) -> int | Nested[] throws never { x }
    ` });
    assert.equal(diags.length(), 0);
}

test "a use of an alias that expands to too large a type is rejected" {
    let source = "type A0<T> = T[];\n";
    for (let i = 1; i <= 24; i += 1) {
        source += `type A${i}<T> = A${i - 1}<(T, T)>;\n`;
    }
    source += "function f(x: A24<int>) -> void throws never {}\n";
    root.compiler.AssertHasCode({ "main.baml": source }, "E0198");
}

test "a long chain of generic aliases is still transparent" {
    let source = "type A0<T> = T | null;\n";
    for (let i = 1; i <= 300; i += 1) {
        source += `type A${i}<T> = A${i - 1}<T>;\n`;
    }
    source += "function f(x: A300<int>) -> int? throws never { x }\n";
    let diags = root.compiler.CompileSuccessDiagnostics({ "main.baml": source });
    assert.equal(diags.length(), 0);
}

test "non-generic recursive Json alias still compiles cleanly" {
    let diags = root.compiler.CompileSuccessDiagnostics({ "main.baml": `
        type Json = null | bool | int | float | string | Json[] | map<string, Json>;
        function id(j: Json) -> Json throws never { j }
    ` });
    assert.equal(diags.length(), 0);
}

test "cross-param wrong writer reports concrete Writer<int, bool> without !error" {
    let diags = root.compiler.CompileDiagnostics({ "main.baml": `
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
    for (let d in diags) {
        assert.is_true(!d.message.includes("!error"));
    }
}

test "cross-param mismatched zip_same is rejected" {
    let diags = root.compiler.CompileDiagnostics({ "main.baml": `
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
    let diags = root.compiler.CompileDiagnostics({ "main.baml": `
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
    let diags = root.compiler.CompileDiagnostics({ "main.baml": `
        function cyc<A extends B.Out, B extends A.Out>() -> void throws never {}
    ` });
    assert.is_true(diags.length() > 0);
}

test "coherence detects overlapping impl through generic class alias" {
    let diags = root.compiler.CompileDiagnostics({ "main.baml": `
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
    let diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface I<T> {}
        type A<T extends I<A<T>>> = I<T>;
    ` });
    assert.is_true(diags.length() > 0);
}

test "associated type pin inherited through generic alias validates bound" {
    let diags = root.compiler.CompileDiagnostics({ "main.baml": `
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
        let body in [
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
        let source = `
            type Id<T> = T;
            type Pair<T> = (T, T);
            type Bounded<T extends baml.ops.Compare> = T[];
            class RealBox<T> { value: T }
            interface View<T> { type Item = T; }
            type ViewOf<T> = View<T>;
            function identity<T>(x: T) -> T throws never { x }
            function f(view: View<int, Item = int>) -> int throws never { ${body} }
        `;
        let diags = root.compiler.CompileDiagnostics({ "main.baml": source });
        assert.equal(diags.length(), 1);
        root.compiler.AssertHasMessage(
            { "main.baml": source },
            "not allowed in an argument of a generic type alias",
        );
    }
}

test "a wildcard outside the arguments of a generic alias is still inferred" {
    let diags = root.compiler.CompileSuccessDiagnostics({ "main.baml": `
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
    let diags = root.compiler.CompileDiagnostics({ "main.baml": `
        class Known { kind: "known", v: int }
        class Other { kind: "other", raw: map<string, json> @baml.json.Fallback }
        type Either = Known | Other;
        class Holder { a: Either | Other, b: Known | Other | Other }
    ` });
    assert.equal(diags.length(), 0);
}
