// ownership: checked
//
// Everyone may look at a global, and nothing ends it.

class Limits {
    mut most: int
    names: string[]

    implements baml.Drop {
        function drop(last self) -> void throws never {
            note(50001);
        }
    }
}

global LIMITS = Limits { most: 7, names: ["a", "b"] };
global CURRENCIES = ["USD", "EUR"];
global DOUBLE: (int) -> int throws never = (n: int) -> { n * 2 };

function currencies() -> string[] lends { } {
    lend CURRENCIES
}

function limit_names() -> string[] lends { } {
    defer { note(50002); }
    lend LIMITS.names
}

test "looks at a global" {
    assert.equal(LIMITS.most, 7);
    borrow names = LIMITS.names;
    assert.equal(names.length(), 2);
    borrow all = LIMITS;
    assert.equal(all.names[1], "b");
    for (borrow c in CURRENCIES) {
        assert.equal(c.length(), 3);
    }
    own found = match (LIMITS) {
        borrow Limits { most } => most,
    };
    assert.equal(found, 7);
}

test "a global that is lent" {
    borrow c = currencies();
    assert.equal(c[0], "USD");
    drop c;
    {
        borrow n = limit_names();
        assert.equal(n[0], "a");
        assert.equal(ended(50000), []);
    }
    assert.equal(ended(50000), [2]);
}

test "a clone of a global" {
    own mine = CURRENCIES.clone();
    mine.push("CHF");
    assert.equal(mine.length(), 3);
    assert.equal(CURRENCIES.length(), 2);
}

test "a global in closures and tasks" {
    own f = () -> { LIMITS.names.length() + CURRENCIES.length() };
    assert.equal(f(), 4);
    assert.equal(DOUBLE(4), 8);
    own total = 0;
    scope {
        own a = spawn { LIMITS.most };
        own b = spawn { DOUBLE(LIMITS.most) };
        total = await a + await b;
    }
    assert.equal(total, 21);
}
