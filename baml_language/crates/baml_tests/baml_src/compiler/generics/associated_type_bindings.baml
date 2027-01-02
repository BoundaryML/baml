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

function held_list<T extends HoldsBoth>(x: T, own first: T.First) -> T.Held[] throws never {
    first
}

test "a binding may mention another block's binding of the same interface" {
    own held: ListOfLeaf.Held = [1];
    assert.equal(held, [1]);
}

test "a binding may mention another member of a block that mentions this one" {
    own first: (Leaf as HoldsPair).First = ["a"];
    own second: (ListOfLeaf as HoldsPair).Second = first;
    assert.equal(second, ["a"]);
}

test "a binding may be used inside itself at smaller arguments" {
    own held: (Around<Around<Leaf>> as Holds).Held = [[1]];
    assert.equal(held, [[1]]);
}

test "a binding may mention another through an alias or another projection" {
    own through_alias: ThroughAlias.Held = [[1]];
    assert.equal(through_alias, [[1]]);
    own through_held: ThroughHeld.Held = ["a"];
    assert.equal(through_held, ["a"]);
}

test "a binding may be a recursive alias" {
    own held: HoldsNested.Held = [1, [2, []]];
    assert.equal(held, [1, [2, []]]);
}

test "a requires target may bind a member to one of another target" {
    assert.equal(held_list(Both { v: 1 }, [1, 2]), [1, 2]);
}

test "a binding that leads back to itself is rejected" {
    for (
        borrow declarations in [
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
        own source = `
            interface I { type A; }
            interface Marker {}
            class Box<T> { value: T }
            ${declarations}
        `;
        own diags = root.compiler.CompileDiagnostics({ "main.baml": source });
        assert.equal(diags.length(), 1);
        root.compiler.AssertHasMessage(
            { "main.baml": source },
            "associated type `A` refers back to itself",
        );
    }
}

test "a binding that grows without end is rejected" {
    for (
        borrow binding in [
            "(W<T[]> as I).A",
            "W<T[]> | (W<T[]> as I).A",
            "(W<(T, T)> as I).A",
            "(W<T[]> as I).A | (W<(T, T)> as I).A",
        ]
    ) {
        own source = `
            interface I { type A; }
            class W<T> { v: T, implements I { type A = ${binding}; } }
            function f(x: (W<int> as I).A) -> int throws never { 1 }
        `;
        own diags = root.compiler.CompileDiagnostics({ "main.baml": source });
        assert.equal(diags.length(), 1);
        root.compiler.AssertHasMessage(
            { "main.baml": source },
            "associated type `A` refers back to itself",
        );
    }
}

test "every block on a cycle is reported, and one that only leads into it is not" {
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface I { type A; }
        class P { v: int, implements I { type A = (Q as I).A[]; } }
        class Q { v: int, implements I { type A = (P as I).A[]; } }
        class Into { v: int, implements I { type A = (P as I).A; } }
        function f(x: (Into as I).A) -> int throws never { 1 }
    ` });
    assert.equal(diags.length(), 2);
}

test "a binding too large to write out is rejected once" {
    own source = `
        interface I { type A; }
        class C0 { v: int, implements I { type A = int; } }
    `;
    for (own i = 1; i <= 40; i += 1) {
        source += `
            class C${i} {
                v: int,
                implements I { type A = ((C${i - 1} as I).A, (C${i - 1} as I).A); }
            }
        `;
    }
    own diags = root.compiler.CompileDiagnostics({ "main.baml": source });
    assert.equal(diags.length(), 1);
    root.compiler.AssertHasMessage({ "main.baml": source }, "too complex to resolve");
}

test "a default that leads back to itself is rejected" {
    own own = root.compiler.CompileDiagnostics({ "main.baml": `
        interface D { type A = Self.A[]; }
        class Q { v: int, implements D { type A = int; } }
        function f(x: D) -> int throws never { 1 }
    ` });
    assert.equal(own.length(), 1);
    own pair = root.compiler.CompileDiagnostics({ "main.baml": `
        interface D { type A = Self.B[]; type B = Self.A[]; type C = Self.A; }
    ` });
    assert.equal(pair.length(), 2);
    // BUG: a default that reaches itself through an alias is not reported at
    // the declaration. A block that leaves the member out reports it.
    own through_alias = root.compiler.CompileDiagnostics({ "main.baml": `
        interface D { type A = Pick<Self>[]; }
        type Pick<T extends D> = T.A;
        class Q { v: int, implements D {} }
    ` });
    assert.equal(through_alias.map((diag) -> string { diag.code }), ["E0205"]);
}

test "a requires target that binds a member to itself is rejected" {
    for (borrow binding in ["Self.X", "Self.X[]", "int | (Self as H).X[]"]) {
        own source = `
            interface H { type X; }
            interface K requires H<X = ${binding}> {}
            class Q { v: int, implements H { type X = int; } implements K {} }
            function f<T extends K>(x: T) -> int throws never { 1 }
        `;
        own diags = root.compiler.CompileDiagnostics({ "main.baml": source });
        assert.equal(diags.length(), 1);
        root.compiler.AssertHasMessage(
            { "main.baml": source },
            "associated type `X` refers back to itself",
        );
    }
}

test "a requires target may bind a member to the interface's own of the same name" {
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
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
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface G<T> { type A; }
        class P { v: int, implements G<(P as G<int>).A> { type A = int; } }
    ` });
    assert.equal(diags.length(), 1);
}

test "bindings that read each other without a cycle are accepted" {
    for (
        borrow declarations in [
            // A chain, each binding reading one written after it.
            "class C { v: int, implements I { type M0 = Self.M1; type M1 = Self.M2; type M2 = int; } }",
            // The block's target written as an alias of the class.
            "class C { v: int } type CA = C; implement I for CA { type M0 = int; type M1 = Self.M2; type M2 = string; }",
            // The block's own interface with an associated type written on it.
            "class C { v: int } implement I for C { type M0 = int; type M1 = (C as I<M0 = int>).M2; type M2 = string; }",
            "class C<T> { v: T } implement<T> I for C<T> { type M0 = T; type M1 = Self.M0[]; type M2 = (C<T> as I<M0 = T>).M1; }",
        ]
    ) {
        own diags = root.compiler.CompileDiagnostics({ "main.baml": `
            interface I { type M0; type M1; type M2; }
            ${declarations}
        ` });
        assert.equal(diags.map((diag) -> string { diag.message }), []);
    }
}

test "an associated type written on a qualifier must be what the block binds" {
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface I { type M0; type M1; type M2; }
        class C { v: int }
        implement I for C { type M0 = int; type M1 = (C as I<M0 = string>).M2; type M2 = string; }
    ` });
    assert.equal(diags.map((diag) -> string { diag.message }), ["type `C` does not implement interface `I<M0 = string>`"]);
}

test "a binding that grows its interface's argument is rejected" {
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface I<T> { type A; }
        class C { v: int }
        implement<T> I<T> for C {
            type A = (C as I<(T, T)>).A;
        }
    ` });
    assert.equal(diags.length(), 1);
    assert.equal(diags[0].code, "E0205");
}

test "a default that claims a binding its type does not have is rejected where it is declared" {
    // No block takes the default, so nothing else reads the claim.
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface I { type A; }
        class C { v: int }
        implement I for C { type A = int; }
        interface D { type X = (C as I<A = string>).A; }
    ` });
    assert.equal(diags.map((diag) -> string { diag.code }), ["E0001"]);
}

test "a binding may choose a block by another binding of its own block" {
    for (
        borrow members in [
            "type A; type Z;",
            "type Z; type A;",
        ]
    ) {
        for (borrow projection in ["(C as J).B", "C.B", "(Self as I<A = int>).A"]) {
            own diags = root.compiler.CompileDiagnostics({ "main.baml": `
                interface I { ${members} }
                interface J { type B; }
                class C { v: int }
                implement<T extends I<A = int>> J for T { type B = int; }
                implement I for C { type A = int; type Z = ${projection}; }
                function f(x: (C as I).Z) -> int throws never { x }
            ` });
            assert.equal(diags.map((diag) -> string { diag.message }), []);
        }
    }
}

test "a binding that chooses a block by itself is rejected, and its neighbour is not" {
    own source = `
        interface I { type A; type Z; }
        interface J { type B; }
        class C { v: int }
        implement<T extends I<Z = int>> J for T { type B = int; }
        implement I for C { type A = int; type Z = (C as J).B; }
        function f(x: (C as I).Z) -> int throws never { x }
    `;
    own diags = root.compiler.CompileDiagnostics({ "main.baml": source });
    assert.equal(diags.map((diag) -> string { diag.code }), ["E0205"]);
    root.compiler.AssertHasMessage(
        { "main.baml": source },
        "associated type `Z` refers back to itself",
    );
}

test "a binding of a block that does not apply says so" {
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface I { type A; type Z; }
        interface J { type B; }
        class C { v: int }
        implement<T extends I<A = string>> J for T { type B = string; }
        implement I for C { type A = int; type Z = (C as J).B; }
        function f(x: (C as I).Z) -> string throws never { x }
    ` });
    assert.equal(diags.map((diag) -> string { diag.code }), ["E0001"]);
    assert.equal(diags[0].message, "type `C` does not implement interface `J`");
}

test "a binding may make a claim about Self that another member settles" {
    for (borrow members in ["type A; type Z;", "type Z; type A;"]) {
        for (
            borrow block in [
                "class C { v: int } implement I for C",
                "class C<T> { v: T } implement<T extends M> I for C<T>",
                // Nothing finds this block by its target.
                "implement<T extends M> I for T",
            ]
        ) {
            for (borrow binding in ["Need<Self>", "(Self as I<A = Leaf>).A", "Marked<Self.A>", "Self.A.P"]) {
                own diags = root.compiler.CompileDiagnostics({ "main.baml": `
                    interface I { ${members} }
                    interface M {}
                    interface W { type P; }
                    class Leaf { v: int, implements M {} implements W { type P = string; } }
                    type Need<T extends I<A = Leaf>> = T[];
                    type Marked<T extends M> = T[];
                    ${block} { type A = Leaf; type Z = ${binding}; }
                ` });
                assert.equal(diags.map((diag) -> string { diag.message }), []);
            }
        }
    }
}

test "a claim about Self that another member contradicts is an error" {
    for (borrow block in ["class C { v: int } implement I for C", "implement<T extends M> I for T"]) {
        for (borrow binding in ["Need<Self>", "(Self as I<A = string>).A"]) {
            own diags = root.compiler.CompileDiagnostics({ "main.baml": `
                interface I { type A; type Z; }
                interface M {}
                type Need<T extends I<A = string>> = T[];
                ${block} { type A = int; type Z = ${binding}; }
            ` });
            assert.equal(diags.map((diag) -> string { diag.code }), ["E0001"]);
        }
    }
}

test "in a block for a parameter, Self and the parameter keep their own members" {
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface I { type A; type Z; }
        interface K { type A; }
        implement<T extends K> I for T { type A = T.A[]; type Z = Self.A[]; }
        class C { v: int, implements K { type A = string; } }
        function f(x: (C as I).Z) -> string[][] throws never { x }
    ` });
    assert.equal(diags.map((diag) -> string { diag.message }), []);
}

test "a binding may name another interface's member of Self" {
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface I { type A; type Z; }
        interface J { type A; }
        class C {
            v: int,
            implements J { type A = string; }
            implements I { type A = int; type Z = (Self as J).A; }
        }
        function f(x: (C as I).Z) -> string throws never { x }
    ` });
    assert.equal(diags.map((diag) -> string { diag.message }), []);
}

test "a binding that reads a rejected one of its own block stays quiet" {
    own diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface I { type A; type Y; type Z; }
        class C { v: int }
        implement I for C { type A = Self.A[]; type Y = (Self.A, int); type Z = (Self as I<A = int>).Y; }
    ` });
    assert.equal(diags.map((diag) -> string { diag.code }), ["E0205"]);
}
