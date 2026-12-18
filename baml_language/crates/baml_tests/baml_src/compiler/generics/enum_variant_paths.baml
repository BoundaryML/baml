// In an expression, `Turn.Left` is a value, so what follows it is a member of
// that value, as it is after a variable or a constant.

interface Steers {
    function degrees(self) -> int throws never;
    function same(self) -> Self throws never { self }
    function straight() -> Self throws never;
}

enum Turn {
    Left,
    Right,
}

implement Steers for Turn {
    function degrees(self) -> int throws never {
        match (self) {
            Turn.Left => -90,
            Turn.Right => 90,
        }
    }
    function straight() -> Turn throws never { Turn.Right }
}

const Left = 1;

const TURNED = Turn.Right.degrees();

class HasLeft {
    Left: string
}

function shadowed(Turn: HasLeft) -> int throws never {
    Turn.Left.length()
}

function with_local(Left: int) -> int throws never {
    Turn.Left.degrees() + Left
}

test "a method can be called on a variant, with or without parentheses" {
    assert.equal(Turn.Left.degrees(), -90);
    assert.equal((Turn.Left).degrees(), -90);
    assert.equal(Turn.Right.same().degrees(), 90);
    assert.equal(Turn.Left?.degrees(), -90);
    assert.equal(Turn.Left.to_string(), (Turn.Left).to_string());
    assert.equal(root.compiler.generics.Turn.Right.degrees(), 90);
    assert.equal(TURNED, 90);
}

test "a method of a variant is a function value" {
    let path = Turn.Right.degrees;
    let parenthesized = (Turn.Left).degrees;
    assert.equal([path(), parenthesized()], [90, -90]);
}

test "a variant is not confused with a variable of its name or its enum's" {
    assert.equal(Turn.Left.degrees() + Left, -89);
    assert.equal(with_local(100), 10);
    assert.equal(shadowed(HasLeft { Left: "abc" }), 3);
}

test "a path through the enum itself names the type" {
    assert.equal(Turn.straight(), Turn.Right);
    assert.equal(Turn.degrees(Turn.Left), -90);
    assert.equal((Turn as Steers).degrees(Turn.Right), 90);
}

test "a variant's members are its value's, not its type's" {
    let message = (body: string) -> string {
        let diags = root.compiler.CompileDiagnostics({ "main.baml": `
            interface Made { function make() -> Self throws never }
            enum Side { Left, Right }
            implement Made for Side { function make() -> Side throws never { Side.Right } }
            function f() -> Side throws never { ${body} }
        ` });
        assert.equal(diags.length(), 1);
        diags[0].message
    };
    assert.is_true(message("Side.Left.make()").includes("so it cannot be called on a value"));
    assert.is_true(message("(Side.Left).make()").includes("so it cannot be called on a value"));
    assert.is_true(message("Side.Left.nope()").includes("has no member `nope`"));
}

interface Named {
    function Up(self) -> string throws never;
    function name(self) -> string throws never;
}

enum Arrow {
    Up,
    Down,
}

implement Named for Arrow {
    function Up(self) -> string throws never { "the method" }
    function name(self) -> string throws never { "the variant" }
}

test "a variant comes before a method of the same name" {
    assert.equal(Arrow.Up.name(), "the variant");
    assert.equal((Arrow.Up).name(), "the variant");
    let up = Arrow.Up;
    assert.equal(up, Arrow.Up);
    assert.equal(Arrow.Down.Up(), "the method");
}

test "a method cannot be assigned to" {
    for (let target in ["Side.Left.turn", "(Side.Left).turn", "side.turn", "holder.side.turn"]) {
        let diags = root.compiler.CompileDiagnostics({ "main.baml": `
            interface Turns { function turn(self) -> int throws never }
            enum Side { Left, Right }
            implement Turns for Side { function turn(self) -> int throws never { 1 } }
            class Holder { side: Side }
            function f(side: Side, holder: Holder, g: () -> int throws never) -> null throws never {
                ${target} = g;
            }
        ` });
        assert.equal(diags.length(), 1);
        assert.is_true(diags[0].message.includes("invalid assignment target"));
    }
}
