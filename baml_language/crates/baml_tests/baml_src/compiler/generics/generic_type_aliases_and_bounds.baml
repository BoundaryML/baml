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

test "non-generic recursive Json alias still compiles cleanly" {
    let diags = root.compiler.CompileSuccessDiagnostics({ "main.baml": `
        type Json = null | bool | int | float | string | Json[] | map<string, Json>;
        function id(j: Json) -> Json throws never { j.clone() }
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
