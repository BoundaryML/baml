// An interface implemented for a tuple.

interface Describe {
    function describe(self) -> string throws never;
}

implement Describe for int {
    function describe(self) -> string throws never {
        "int"
    }
}

implement Describe for string {
    function describe(self) -> string throws never {
        "string"
    }
}

implement<A extends Describe, B extends Describe> Describe for (A, B) {
    function describe(self) -> string throws never {
        `(${self.0.describe()}, ${self.1.describe()})`
    }
}

// More exact than the generic one of three would be, and there is none.
implement Describe for (int, int, int) {
    function describe(self) -> string throws never {
        `sum ${self.0 + self.1 + self.2}`
    }
}

function describe_any<T extends Describe>(value: T) -> string throws never {
    value.describe()
}

function describe_unknown(value: unknown) -> string {
    match (value) {
        own described: Describe => described.describe(),
        _ => "can't",
    }
}

test "a method of a tuple" {
    assert.equal((1, "a").describe(), "(int, string)");
    assert.equal((1, 2, 3).describe(), "sum 6");
    assert.equal(((1, "a"), 2).describe(), "((int, string), int)");
}

test "through a type parameter and through the interface" {
    assert.equal(describe_any(("a", "b")), "(string, string)");
    own described: Describe[] = [1, (1, "a"), (1, 2, 3)];
    own texts: string[] = [];
    for (own d in described) {
        texts.push(d.describe());
    }
    assert.equal(texts, ["int", "(int, string)", "sum 6"]);
}

test "found at run time only for the tuples that have it" {
    assert.equal(describe_unknown((1, 2)), "(int, int)");
    assert.equal(describe_unknown((1, 2, 3)), "sum 6");
    assert.equal(describe_unknown((1, true)), "can't");
    assert.equal(describe_unknown((1, 2, "a")), "can't");
    assert.equal(describe_unknown((1, 2, 3, 4)), "can't");
}
