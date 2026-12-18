// Associated type bindings that mention other bindings: which ones resolve,
// and which ones lead back to themselves.

interface Holds {
    type Held;
}

interface HoldsPair {
    type First;
    type Second;
}

class Leaf {
    v: int,
    implements Holds { type Held = int; }
    implements HoldsPair { type First = Self.Second[]; type Second = string; }
}

class ListOfLeaf {
    v: int,
    implements Holds { type Held = (Leaf as Holds).Held[]; }
    implements HoldsPair { type First = (Leaf as HoldsPair).Second; type Second = (Leaf as HoldsPair).First; }
}

class Around<C extends Holds> {
    c: C,
    implements Holds { type Held = C.Held[]; }
}

type HeldByList = (ListOfLeaf as Holds).Held;

class ThroughAlias {
    v: int,
    implements Holds { type Held = HeldByList[]; }
}

class HoldsLeaf {
    v: int,
    implements Holds { type Held = Leaf; }
}

class ThroughHeld {
    v: int,
    implements Holds { type Held = HoldsLeaf.Held.Second[]; }
}

type Nested = int | Nested[];

class HoldsNested {
    v: int,
    implements Holds { type Held = Nested; }
}

interface HoldsBoth requires Holds, HoldsPair<First = Self.Held[]> {}

class Both {
    v: int,
    implements Holds { type Held = int; }
    implements HoldsPair { type First = int[]; type Second = bool; }
    implements HoldsBoth {}
}

function held_list<T extends HoldsBoth>(x: T, first: T.First) -> T.Held[] throws never {
    first
}

test "a binding may mention another block's binding of the same interface" {
    let held: ListOfLeaf.Held = [1];
    assert.equal(held, [1]);
}

test "a binding may mention another member of a block that mentions this one" {
    let first: (Leaf as HoldsPair).First = ["a"];
    let second: (ListOfLeaf as HoldsPair).Second = first;
    assert.equal(second, ["a"]);
}

test "a binding may be used inside itself at smaller arguments" {
    let held: (Around<Around<Leaf>> as Holds).Held = [[1]];
    assert.equal(held, [[1]]);
}

test "a binding may mention another through an alias or another projection" {
    let through_alias: ThroughAlias.Held = [[1]];
    assert.equal(through_alias, [[1]]);
    let through_held: ThroughHeld.Held = ["a"];
    assert.equal(through_held, ["a"]);
}

test "a binding may be a recursive alias" {
    let held: HoldsNested.Held = [1, [2, []]];
    assert.equal(held, [1, [2, []]]);
}

test "a requires target may bind a member to one of another target" {
    assert.equal(held_list(Both { v: 1 }, [1, 2]), [1, 2]);
}

test "a binding that leads back to itself is rejected" {
    for (
        let declarations in [
            "class W { v: int, implements I { type A = Self.A; } }",
            "class W { v: int, implements I { type A = int | Self.A[]; } }",
            "class W { v: int, implements I { type A = (W as I).A[]; } }",
            "class W<T> { v: T, implements I { type A = Box<(W<T> as I).A>; } }",
            "class W<T> { v: T, implements I { type A = (W<int> as I).A[]; } }",
            "class W<T, U> { v: T, u: U, implements I { type A = (W<U, T> as I).A[]; } }",
            "implement<T extends Marker> I for T { type A = Self.A[]; }",
            "class W { v: int, implements I { type A = X[]; } } type X = (W as I).A;",
            "class W { v: int, implements I { type A = X<int>; } } type X<T> = T | (W as I).A[];",
            "class W<C extends I> { c: C, implements I { type A = C.A; } } class Q { v: int, implements I { type A = (W<Q> as I).A; } }",
        ]
    ) {
        let source = `
            interface I { type A; }
            interface Marker {}
            class Box<T> { value: T }
            ${declarations}
        `;
        let diags = root.compiler.CompileDiagnostics({ "main.baml": source });
        assert.equal(diags.length(), 1);
        root.compiler.AssertHasMessage(
            { "main.baml": source },
            "associated type `A` refers back to itself",
        );
    }
}

test "a binding that grows without end is rejected" {
    for (
        let binding in [
            "(W<T[]> as I).A",
            "W<T[]> | (W<T[]> as I).A",
            "(W<(T, T)> as I).A",
            "(W<T[]> as I).A | (W<(T, T)> as I).A",
        ]
    ) {
        let source = `
            interface I { type A; }
            class W<T> { v: T, implements I { type A = ${binding}; } }
            function f(x: (W<int> as I).A) -> int throws never { 1 }
        `;
        let diags = root.compiler.CompileDiagnostics({ "main.baml": source });
        assert.equal(diags.length(), 1);
        root.compiler.AssertHasMessage(
            { "main.baml": source },
            "associated type `A` refers back to itself",
        );
    }
}

test "every block on a cycle is reported, and one that only leads into it is not" {
    let diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface I { type A; }
        class P { v: int, implements I { type A = (Q as I).A[]; } }
        class Q { v: int, implements I { type A = (P as I).A[]; } }
        class Into { v: int, implements I { type A = (P as I).A; } }
        function f(x: (Into as I).A) -> int throws never { 1 }
    ` });
    assert.equal(diags.length(), 2);
}

test "a binding too large to write out is rejected once" {
    let source = `
        interface I { type A; }
        class C0 { v: int, implements I { type A = int; } }
    `;
    for (let i = 1; i <= 40; i += 1) {
        source += `
            class C${i} {
                v: int,
                implements I { type A = ((C${i - 1} as I).A, (C${i - 1} as I).A); }
            }
        `;
    }
    let diags = root.compiler.CompileDiagnostics({ "main.baml": source });
    assert.equal(diags.length(), 1);
    root.compiler.AssertHasMessage({ "main.baml": source }, "too complex to resolve");
}

test "a default that leads back to itself is rejected" {
    let own = root.compiler.CompileDiagnostics({ "main.baml": `
        interface D { type A = Self.A[]; }
        class Q { v: int, implements D { type A = int; } }
        function f(x: D) -> int throws never { 1 }
    ` });
    assert.equal(own.length(), 1);
    let pair = root.compiler.CompileDiagnostics({ "main.baml": `
        interface D { type A = Self.B[]; type B = Self.A[]; type C = Self.A; }
    ` });
    assert.equal(pair.length(), 2);
}

test "a requires target that binds a member to itself is rejected" {
    for (let binding in ["Self.X", "Self.X[]", "int | (Self as H).X[]"]) {
        let source = `
            interface H { type X; }
            interface K requires H<X = ${binding}> {}
            class Q { v: int, implements H { type X = int; } implements K {} }
            function f<T extends K>(x: T) -> int throws never { 1 }
        `;
        let diags = root.compiler.CompileDiagnostics({ "main.baml": source });
        assert.equal(diags.length(), 1);
        root.compiler.AssertHasMessage(
            { "main.baml": source },
            "associated type `X` refers back to itself",
        );
    }
}

test "a requires target may bind a member to the interface's own of the same name" {
    let diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface H { type X; }
        interface K requires H<X = Self.X> { type X; }
        class Q {
            v: int,
            implements H { type X = int; }
            implements K { type X = int; }
        }
    ` });
    assert.equal(diags.length(), 0);
}

test "a block header that needs the block itself is an error" {
    let diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface G<T> { type A; }
        class P { v: int, implements G<(P as G<int>).A> { type A = int; } }
    ` });
    assert.equal(diags.length(), 1);
}

test "a requires binding that reaches itself through an alias is an error" {
    // The alias stands for a member of `Self`, which this binding is what
    // gives. Nothing in how the binding is written says so.
    for (let alias in ["T.X[]", "(T as H).X[]"]) {
        let diags = root.compiler.CompileDiagnostics({ "main.baml": `
            interface H { type X; }
            type G<T extends H> = ${alias};
            interface K requires H<X = G<Self>> {}
        ` });
        assert.equal(diags.length(), 1);
        assert.equal(diags[0].code, "E0118");
    }
}

test "bindings that read each other without a cycle are accepted" {
    for (
        let declarations in [
            // A chain, each binding reading one written after it.
            "class C { v: int, implements I { type M0 = Self.M1; type M1 = Self.M2; type M2 = int; } }",
            // The block's target written as an alias of the class.
            "class C { v: int } type CA = C; implement I for CA { type M0 = int; type M1 = Self.M2; type M2 = string; }",
            // The block's own interface with an associated type written on it.
            "class C { v: int } implement I for C { type M0 = int; type M1 = (C as I<M0 = int>).M2; type M2 = string; }",
            "class C<T> { v: T } implement<T> I for C<T> { type M0 = T; type M1 = Self.M0[]; type M2 = (C<T> as I<M0 = T>).M1; }",
        ]
    ) {
        let diags = root.compiler.CompileDiagnostics({ "main.baml": `
            interface I { type M0; type M1; type M2; }
            ${declarations}
        ` });
        assert.equal(diags.map((diag) -> string { diag.message }), []);
    }
}

test "an associated type written on a qualifier must be what the block binds" {
    let diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface I { type M0; type M1; type M2; }
        class C { v: int }
        implement I for C { type M0 = int; type M1 = (C as I<M0 = string>).M2; type M2 = string; }
    ` });
    assert.equal(diags.map((diag) -> string { diag.message }), ["type `C` does not implement interface `I<M0 = string>`"]);
}
