enum Color {
    Red,
    Green,
    Blue,
}

class Box1 {
    c: Color,
    implements baml.Clone {}
}

class Box2 {
    pair: (int, string),
    mut nested: (int[], Color),
    implements baml.Clone {}
}

function clone_generic<T extends baml.Clone>(x: T) -> T throws never {
    x.clone()
}

function color_name(c: Color) -> string throws never {
    match (c) {
        Color.Red => "Red",
        Color.Green => "Green",
        Color.Blue => "Blue",
    }
}

function run_case() -> string throws never {
    own b1 = Box1 { c: Color.Green };
    own b1_c = b1.clone();

    own b2 = Box2 {
        pair: (7, "hi"),
        nested: ([1, 2], Color.Blue),
    };
    own b2_c = b2.clone();
    b2_c.nested.0.push(99);

    own g_color = clone_generic(Color.Red);
    own tup: (int[], Color) = ([10, 20], Color.Green);
    own tup_c = clone_generic(tup);
    tup_c.0.push(30);

    `${color_name(b1.c)},${color_name(b1_c.c)}|${b2.pair.0}:${b2.pair.1}:${b2.nested.0.length()}:${b2_c.nested.0.length()}:${color_name(b2_c.nested.1)}|${color_name(g_color)}:${tup.0.length()}:${tup_c.0.length()}:${color_name(tup_c.1)}`
}

test "enum_and_tuple_clone" {
    assert.equal(run_case(), "Green,Green|7:hi:2:3:Blue|Red:2:3:Green")
}
