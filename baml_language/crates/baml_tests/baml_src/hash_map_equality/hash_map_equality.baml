class CollisionKey {
    id: int

    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            self.id == other.id
        }

        function hash(self, state: baml.hash.Hasher) -> void throws never {
            0.hash(state)
        }
    }
}

function digest<T extends baml.ops.Equals>(value: T) -> int throws never {
    let state = baml.hash.DefaultHasher.new();
    value.hash(state);
    state.finish()
}

test "map equality and hashing ignore insertion order with colliding keys" {
    let first: map<CollisionKey, string> = {};
    first.set(CollisionKey { id: 1 }, "one");
    first.set(CollisionKey { id: 2 }, "two");
    let second: map<CollisionKey, string> = {};
    second.set(CollisionKey { id: 2 }, "two");
    second.set(CollisionKey { id: 1 }, "one");
    assert.is_true(first == second);
    assert.equal(digest(first), digest(second));
    second.set(CollisionKey { id: 2 }, "different");
    assert.is_true(first != second)
}

class IdentityKey {
    id: int,
    label: string

    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            self.id == other.id
        }

        function hash(self, state: baml.hash.Hasher) -> void throws never {
            self.id.hash(state)
        }
    }
}

test "map equality and hashing honor custom key equality" {
    let first: map<IdentityKey, int> = {};
    first.set(IdentityKey { id: 1, label: "first" }, 10);
    let second: map<IdentityKey, int> = {};
    second.set(IdentityKey { id: 1, label: "second" }, 10);
    assert.is_true(first == second);
    assert.equal(digest(first), digest(second));
    let outer: map<map<IdentityKey, int>, string> = {};
    outer.set(move first, "found");
    assert.equal(outer[second], "found")
}

// Cyclic mutable map values/keys and reentrant mutation of a map from inside
// its own key's `eq` are statically prevented by single-ownership move semantics.

class NestedKey {
    children: map<NestedKey, int>

    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            self.children == other.children
        }

        function hash(self, state: baml.hash.Hasher) -> void throws never {
            0.hash(state)
        }
    }
}

test "deep map key equality uses an iterative worklist" {
    let first: map<NestedKey, int> = {};
    let second: map<NestedKey, int> = {};
    let i = 0;
    while (i < 2048) {
        let a: map<NestedKey, int> = {};
        let b: map<NestedKey, int> = {};
        a.set(NestedKey { children: first }, i);
        b.set(NestedKey { children: second }, i);
        first = a;
        second = b;
        i += 1;
    }
    assert.is_true(first == second)
}

class YieldingKey {
    id: int

    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            baml.sys.collect_garbage();
            self.id == other.id
        }

        function hash(self, state: baml.hash.Hasher) -> void throws never {
            0.hash(state)
        }
    }
}

test "failed yielding key candidates preserve later comparisons across GC" {
    let first: map<YieldingKey, int> = {};
    first.set(YieldingKey { id: 1 }, 10);
    first.set(YieldingKey { id: 2 }, 20);
    let second: map<YieldingKey, int> = {};
    second.set(YieldingKey { id: 2 }, 20);
    second.set(YieldingKey { id: 1 }, 10);
    assert.is_true(first == second);
    second.set(YieldingKey { id: 2 }, 99);
    assert.is_true(first != second)
}
