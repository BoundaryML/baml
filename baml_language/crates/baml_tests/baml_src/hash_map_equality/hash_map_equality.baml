class CollisionKey {
    id: int,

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
    own state = baml.hash.DefaultHasher.new();
    value.hash(state);
    state.finish()
}

test "map equality and hashing ignore insertion order with colliding keys" {
    own first: map<CollisionKey, string> = {};
    first.set(CollisionKey { id: 1 }, "one");
    first.set(CollisionKey { id: 2 }, "two");
    own second: map<CollisionKey, string> = {};
    second.set(CollisionKey { id: 2 }, "two");
    second.set(CollisionKey { id: 1 }, "one");
    assert.is_true(first == second);
    assert.equal(digest(first), digest(second));
    second.set(CollisionKey { id: 2 }, "different");
    assert.is_true(first != second)
}

class IdentityKey {
    id: int,
    label: string,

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
    own first: map<IdentityKey, int> = {};
    first.set(
        IdentityKey {
            id: 1,
            label: "first",
        },
        10,
    );
    own second: map<IdentityKey, int> = {};
    second.set(
        IdentityKey {
            id: 1,
            label: "second",
        },
        10,
    );
    assert.is_true(first == second);
    assert.equal(digest(first), digest(second));
    own outer: map<map<IdentityKey, int>, string> = {};
    outer.set(own first, "found");
    assert.equal(outer[second], "found")
}

function assert_map_compile_error(source: string, expected_code: string) -> void throws never {
    own _ = reflect.Package._compile({ "main.baml": source }, {}, {}) catch (err) {
        reflect.errors.CompilationError => {
            assert.is_true(err.diagnostics.length() > 0);
            for (borrow d in err.diagnostics) {
                if (d.code == expected_code) {
                    return;
                }
            }
            baml.sys.panic(`expected diagnostic ${expected_code}`)
        },
    };
    baml.sys.panic(`expected compilation error ${expected_code}`)
}

test "map value equality retains cycle detection" {
    assert_map_compile_error(
        `
            class RecursiveValue {
                mut children: map<int, RecursiveValue>,
            }
            function bad() -> bool {
                own first = RecursiveValue { children: {} };
                first.children.set(1, own first);
                first == first
            }
        `,
        "E0215",
    )
}

test "map key equality retains ancestor cycle detection" {
    assert_map_compile_error(
        `
            class CyclicKey {
                mut owner: map<CyclicKey, int>?,
            }
            function bad() -> bool {
                own first: map<CyclicKey, int> = {};
                own k1 = CyclicKey { owner: null };
                first.set(own k1, 1);
                k1.owner = first;
                first == first
            }
        `,
        "E0206",
    )
}

test "value updates from key equality do not restart lookup" {
    assert_map_compile_error(
        `
            class UpdatingKey {
                id: int,
                mut owner: map<UpdatingKey, int>,

                implements baml.ops.Equals {
                    function eq(self, other: Self) -> bool throws never {
                        self.owner.set(own self, 1);
                        self.id == other.id
                    }

                    function hash(self, state: baml.hash.Hasher) -> void throws never {
                        self.id.hash(state)
                    }
                }
            }
            function bad() -> int? {
                own entries: map<UpdatingKey, int> = {};
                own stored = UpdatingKey { id: 1, owner: entries };
                entries.set(own stored, 0);
                own query = UpdatingKey { id: 1, owner: entries };
                entries.get(query)
            }
        `,
        "E0206",
    )
}

class NestedKey {
    children: map<NestedKey, int>,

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
    own first: map<NestedKey, int> = {};
    own second: map<NestedKey, int> = {};
    own i = 0;
    while (i < 2048) {
        own a: map<NestedKey, int> = {};
        own b: map<NestedKey, int> = {};
        a.set(
            NestedKey {
                children: first.take_all(),
            },
            i,
        );
        b.set(
            NestedKey {
                children: second.take_all(),
            },
            i,
        );
        first = a;
        second = b;
        i += 1;
    }
    assert.is_true(first == second)
}

class YieldingKey {
    id: int,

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
    own first: map<YieldingKey, int> = {};
    first.set(YieldingKey { id: 1 }, 10);
    first.set(YieldingKey { id: 2 }, 20);
    own second: map<YieldingKey, int> = {};
    second.set(YieldingKey { id: 2 }, 20);
    second.set(YieldingKey { id: 1 }, 10);
    assert.is_true(first == second);
    second.set(YieldingKey { id: 2 }, 99);
    assert.is_true(first != second)
}
