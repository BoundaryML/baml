// A literal type, `3` or the variant `Coin.Heads`, belongs to one concrete type,
// `int` or `Coin` (TYPE_SYSTEM.md, "Literal Types"). Its values have that type's
// methods and can be used as the interfaces it implements, and it is that type
// that fills a type parameter with a bound.

interface Weighs {
    type Unit;
    function weight(self) -> int throws never;
    function heavier(self, other: Self) -> Self throws never;
    function same(self) -> Self throws never { self }
}

enum Coin {
    Heads,
    Tails,
}

implement Weighs for Coin {
    type Unit = string;
    function weight(self) -> int throws never {
        match (self) {
            Coin.Heads => 1,
            Coin.Tails => 2,
        }
    }
    function heavier(self, other: Coin) -> Coin throws never { other }
}

implement Weighs for int {
    type Unit = string;
    function weight(self) -> int throws never { self }
    function heavier(self, other: int) -> int throws never { other }
}

class Scale<S extends Weighs> {
    on: S,
    function add<A extends Weighs>(self, other: A) -> int throws never {
        self.on.weight() + other.weight()
    }
}

function weight_of(x: Weighs<Unit = string>) -> int throws never {
    x.weight()
}

function weigh<S extends Weighs>(x: S) -> int throws never {
    x.weight()
}

function weigh_two<S extends Weighs>(a: S, b: S) -> int throws never {
    a.weight() + b.weight()
}

function weigh_all<S extends Weighs>(xs: S[]) -> int[] throws never {
    xs.map((x) -> int throws never { x.weight() })
}

function keep_bounded<S extends Weighs>(x: S) -> S throws never {
    x
}

function keep<T>(x: T) -> T throws never {
    x
}

function weigh_literals(three: 3, small: 1 | 2, coin: Coin.Heads | Coin.Tails) -> int throws never {
    weigh(three) + weigh(small) + weigh(coin)
}

function weigh_variant(x: Coin.Tails) -> int throws never {
    let used: Weighs<Unit = string> = x;
    used.weight() + x.weight()
}

function weigh_either(x: Coin.Heads | Weighs<Unit = string>) -> int throws never {
    x.weight()
}

test "a variant can be used as an interface its enum implements" {
    let x: Weighs<Unit = string> = Coin.Tails;
    assert.equal(x.weight(), 2);
    assert.equal(weight_of(Coin.Heads), 1);
    assert.equal(weigh_variant(Coin.Tails), 4);
    assert.equal(weigh_either(Coin.Heads), 1);
    let all: Weighs<Unit = string>[] = [Coin.Heads, Coin.Tails];
    assert.equal(all.map((c) -> int { c.weight() }), [1, 2]);
}

test "a variant has its enum's methods, with Self the enum" {
    let heads = Coin.Heads;
    assert.equal(heads.weight(), 1);
    assert.equal(heads.heavier(Coin.Tails), Coin.Tails);
    assert.equal(heads.same(), Coin.Heads);
}

test "a bounded type parameter is filled by the arguments' concrete type" {
    assert.equal(weigh(3) + weigh(Coin.Tails), 5);
    assert.equal(weigh_two(3, 4) + weigh_two(Coin.Heads, Coin.Tails), 10);
    assert.equal(weigh_all([3, 4]), [3, 4]);
    assert.equal(weigh_all([Coin.Heads, Coin.Tails]), [1, 2]);
    assert.equal(Scale { on: Coin.Tails }.add(3), 5);
    assert.equal(Scale { on: 3 }.add(Coin.Tails), 5);
    assert.equal(weigh_literals(3, 2, Coin.Heads), 6);
    let kept = keep_bounded(Coin.Heads);
    kept = Coin.Tails;
    assert.equal(kept, Coin.Tails);
}

test "an unbounded type parameter is filled by the exact type" {
    let kept: Coin.Heads = keep(Coin.Heads);
    assert.equal(kept, Coin.Heads);
    let three: 3 = keep(3);
    assert.equal(three, 3);
}

function heavier_of_two(x: 1 | 2, y: Coin.Heads | Coin.Tails) -> int throws never {
    let number: int = x.heavier(10);
    let coin: Coin = y.heavier(Coin.Tails);
    number + coin.weight() + x.same() + y.same().weight()
}

test "a union of literals of one type has that type's methods, with Self that type" {
    assert.equal(heavier_of_two(1, Coin.Heads), 14);
}

interface Grows {
    function grow(self) -> Self throws never
}

implement Grows for int {
    function grow(self) -> int throws never { self + 1 }
}

implement Grows for string {
    function grow(self) -> string throws never { self + "!" }
}

test "a union of literals of several types has Self the union of those types" {
    let grow = (x: 1 | "a") -> int | string throws never { x.grow() };
    assert.equal(grow(1), 2);
    assert.equal(grow("a"), "a!");
}

test "a value passed as Self through the interface is used as its concrete type" {
    let three: 3 = 3;
    let tails: Coin.Tails = Coin.Tails;
    assert.equal(Weighs.weight(three) + Weighs.weight(tails), 5);
    let same: Coin = Weighs.same(tails);
    assert.equal(same, Coin.Tails);
}

function literal_type_errors(declaration: string) -> string[] {
    root.compiler
        .CompileDiagnostics({ "main.baml": `
            interface Flip {
                function make() -> Self throws never
                function flip(self) -> Self throws never
            }
            enum Side { Left, Right }
            implement Flip for Side {
                function make() -> Side throws never { Side.Right }
                function flip(self) -> Side throws never { Side.Right }
            }
            implement Flip for int {
                function make() -> int throws never { 0 }
                function flip(self) -> int throws never { self + 1 }
            }
            interface Bag { type Item extends Flip; }
            type Left = Side.Left;
            type Small = 1 | 2;
            ${declaration}
        ` })
        .map((diag) -> string { diag.code })
}

test "a literal type does not implement its concrete type's interfaces" {
    // Each of these would give a value outside the literal type: `flip` and
    // `make` return any `Side`, or any `int`.
    for (
        let declaration in [
            "function f() -> Side.Left throws never { (Side.Left as Flip).make() }",
            "function f() -> Side.Left throws never { Flip.make() }",
            "function f() -> Left throws never { Flip.make() }",
            "function f() -> Small throws never { Flip.make() }",
            "function f() -> Left[] throws never { [Flip.make()] }",
            "function f() -> Left throws never { let make = Flip.make; make() }",
            "function f(x: Left) -> Left throws never { Flip.flip(x) }",
            "function f(x: Small) -> Small throws never { x.flip() }",
            "function f(x: Side.Left | Side.Right) -> Side.Left throws never { x.flip() }",
            "function f(x: 1 | Side.Left) -> 1 | Side.Left throws never { x.flip() }",
            "class B { implements Bag { type Item = Side.Left; } }",
            "class B { implements Bag { type Item = 3; } }",
            "class B { implements Bag { type Item = Small; } }",
            "class B { implements Bag { type Item = Flip; } }",
            "interface DefaultBag { type Item extends Flip = Side.Left; }",
        ]
    ) {
        assert.equal(literal_type_errors(declaration), ["E0001"]);
    }
    // An alias of a literal type has no static functions either.
    assert.equal(
        literal_type_errors("function f() -> Left throws never { Left.make() }"),
        ["E0003"],
    );
    for (
        let declaration in [
            "function f() -> Side throws never { Side.make() }",
            "function f(x: Small) -> int throws never { x.flip() }",
            "function f(x: Left) -> Side throws never { Flip.flip(x) }",
            "class B { implements Bag { type Item = Side; } }",
            "interface DefaultBag { type Item extends Flip = int; }",
        ]
    ) {
        assert.equal(literal_type_errors(declaration), []);
    }
}

test "a bounded type parameter takes no type that is not concrete" {
    for (
        let declaration in [
            "function f() -> Side.Left throws never { keep_show(Side.Left) }",
            "function f() -> 3 throws never { keep_show(3) }",
            "function f(x: Side.Left) -> int throws never { needs_show<Side.Left>(x) }",
            "function f() -> int throws never { needs_show<3>(3) }",
            "function f(x: 3 | Side.Left) -> int throws never { needs_show(x) }",
            "function f(x: Show) -> int throws never { needs_show(x) }",
            "function f(xs: Side.Left[]) -> int throws never { need_shows(xs) }",
        ]
    ) {
        let diags = root.compiler.CompileDiagnostics({ "main.baml": `
            interface Show {}
            enum Side { Left, Right }
            implement Show for Side {}
            implement Show for int {}
            function needs_show<S extends Show>(s: S) -> int throws never { 1 }
            function need_shows<S extends Show>(s: S[]) -> int throws never { 1 }
            function keep_show<S extends Show>(s: S) -> S throws never { s }
            ${declaration}
        ` });
        assert.equal(diags.map((diag) -> string { diag.code }), ["E0001"]);
    }
}

test "only the variant's own enum is considered, and only at the top of a type" {
    for (
        let declaration in [
            "function f() -> Show throws never { Other.A }",
            "function f(x: Box<Side.Left>) -> Box<Side> throws never { x }",
            "function f(x: Box<Side.Left>) -> Show throws never { x }",
        ]
    ) {
        let diags = root.compiler.CompileDiagnostics({ "main.baml": `
            interface Show {}
            enum Side { Left, Right }
            enum Other { A }
            class Box<T> { v: T }
            implement Show for Side {}
            implement<T extends Show> Show for Box<T> {}
            ${declaration}
        ` });
        assert.equal(diags.map((diag) -> string { diag.code }), ["E0001"]);
    }
}

type Word = "ab" | "cd"

test "a loop over a literal yields its concrete type's items" {
    let word: Word = "cd";
    let out = "";
    for (let c in "xy") {
        out += c;
    }
    for (let c in word) {
        out += c;
    }
    assert.equal(out, "xycd");
}

test "a loop over a literal type that is inferred yields its concrete type's items" {
    let word: "xy" = "xy";
    let out = "";
    for (let c in keep(word)) {
        out += c;
    }
    assert.equal(out, "xy");
}

enum Countdown {
    Two,
    One,
}

implement baml.iter.Iterable for Countdown {
    type Item = int;
    type Error = never;
    function iter(self) -> baml.iter.Iterator<Item = int, Error = never> throws never {
        match (self) {
            Countdown.Two => [2, 1].iter(),
            Countdown.One => [1].iter(),
        }
    }
}

test "a loop over a variant yields its enum's items" {
    let two: Countdown.Two = Countdown.Two;
    let total = 0;
    for (let n in two) {
        total += n;
    }
    for (let n in Countdown.One) {
        total += n;
    }
    assert.equal(total, 4);
}

type Three = 3
type Few = Three | 2

function weigh_aliases(three: Three, few: Few) -> int throws never {
    weigh(three) + weigh(few) + three.weight() + few.weight()
}

test "an alias of a literal type is that type" {
    assert.equal(weigh_aliases(3, 2), 10);
}
