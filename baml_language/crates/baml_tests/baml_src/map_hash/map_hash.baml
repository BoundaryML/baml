class Key {
    id: int
    label: string

    implements baml.Clone {
        function clone(self) -> Self throws never {
            Key { id: self.id, label: self.label }
        }
    }

    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            baml.sys.collect_garbage();
            self.id == other.id
        }

        function hash(self, state: baml.hash.Hasher) -> void throws never {
            baml.sys.collect_garbage();
            0.hash(state);
        }
    }
}

test "primitive keys use the same operations as string keys" {
    own m: map<int, string> = { 2: "two", 1: "one" };
    assert.equal(m[2], "two")
    assert.equal(m.set(2, "second"), "two")
    m[3] = "three";
    assert.equal(m.keys().collect(), [2, 1, 3])
    assert.equal(m.values().collect(), ["second", "one", "three"])
    assert.equal(m.get_or_insert(1, "unused"), "one")
    assert.equal(m.get_or_insert(4, "four"), "four")
    assert.equal(m.delete(1), "one")
    assert.equal(m.delete(1), null)
    assert.is_true(!m.has(1))
    assert.equal(m.get(1), null)
    assert.equal(m.keys().collect(), [2, 3, 4])
    own flags: map<bool, int> = { true: 1, false: 2 };
    assert.equal(flags[false], 2)
    own floats: map<float, int> = {};
    floats.set(-0.0, 1);
    assert.equal(floats[0.0], 1)
    floats.set(float.nan(), 2);
    assert.equal(floats[float.parse("NaN")], 2)
}

test "literal duplicate keys replace values without changing order" {
    own m: map<int, string> = { 2: "first", 1: "one", 2: "last" };
    assert.equal(m.keys().collect(), [2, 1])
    assert.equal(m.values().collect(), ["last", "one"])
    own nullable: map<int, string?> = {};
    nullable.set(1, null);
    assert.is_true(nullable.has(1))
    assert.equal(nullable.get_or_insert(1, "unused"), null)
    assert.equal(nullable[1], null)
    own caught = false;
    {
        nullable[2];
    } catch (error) {
        baml.panics.MapKeyNotFound => { caught = true; }
    }
    assert.is_true(caught)
}

test "custom equality collisions preserve the first key and insertion order across GC" {
    own first = Key { id: 1, label: "first" };
    own equal = Key { id: 1, label: "replacement" };
    own second = Key { id: 2, label: "second" };
    own m: map<Key, string> = {};
    assert.equal(m.set(own first, "a"), null)
    assert.equal(m.set(own second, "b"), null)
    assert.equal(m.set(equal.clone(), "updated"), "a")
    assert.equal(m.length(), 2)
    assert.equal(m.keys().collect()[0].label, "first")
    assert.equal(m.keys().collect()[1].label, "second")
    assert.equal(m[equal], "updated")
    assert.equal(m.get_or_insert(equal.clone(), "unused"), "updated")
    assert.equal(m.delete(equal), "updated")
    assert.equal(m.keys().collect()[0].id, 2)
    m[equal] = "again";
    assert.equal(m.keys().collect()[1].label, "replacement")
    assert.equal(m.values().collect(), ["b", "again"])
}

test "callback mutations invalidate collision snapshots before committing" {
    // Under ownership, `Equals.eq(self, ...)` and `Equals.hash(self, ...)` take
    // shared `self`, and keys cannot alias a mutable handle to the enclosing map
    // while the map is being mutated.
    own rejected = {
        own _ = reflect.Package.compile({ "main.baml": `
            class Mutation {
                mut entries: map<MutatingKey, int>
                mut clear_on_equals: bool
                mut clear_on_hash: bool
            }

            class MutatingKey {
                id: int
                mut mutation: Mutation

                implements baml.ops.Equals {
                    function eq(self, other: Self) -> bool throws never {
                        if (self.mutation.clear_on_equals) {
                            self.mutation.clear_on_equals = false;
                            self.mutation.entries.clear();
                        }
                        self.id == other.id
                    }

                    function hash(self, state: baml.hash.Hasher) -> void throws never {
                        if (self.mutation.clear_on_hash) {
                            self.mutation.clear_on_hash = false;
                            self.mutation.entries.clear();
                        }
                        0.hash(state);
                    }
                }
            }

            function f() -> void throws never {
                own mutation = Mutation { entries: {}, clear_on_equals: false, clear_on_hash: false };
                own a = MutatingKey { id: 1, mutation: own mutation };
                mutation.entries.set(own a, 10);
            }
        ` });
        false
    } catch (e) {
        reflect.errors.CompilationError => e.diagnostics.some((d) -> bool {
            d.message.includes("is only a look")
        }) && e.diagnostics.some((d) -> bool {
            d.message.includes("was given to")
        }),
        _ => false,
    };
    assert.is_true(rejected)
}

test "structural class and array keys retain their key values" {
    own arrays: map<int[], string> = {};
    arrays.set([1, 2], "pair");
    assert.equal(arrays[[1, 2]], "pair")
    assert.equal(arrays.keys().collect(), [[1, 2]])
    own records: map<Record, int> = {};
    records.set(Record { name: "x", count: 1 }, 7);
    assert.equal(records[Record { name: "x", count: 1 }], 7)
}

class Record {
    name: string
    count: int
}

class Text {
    value: string

    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            baml.sys.collect_garbage();
            self.value == other.value
        }

        function hash(self, state: baml.hash.Hasher) -> void throws never {
            self.value.hash(state);
        }
    }
}

test "plain keys sharing a bucket with a custom-equality key still find their entries" {
    // `Key` hashes as the int 0 does, and `Text` as its string does, so these
    // keys share buckets and every search compares them through `Equals`.
    own ints: map<int | Key, string> = {};
    ints.set(Key { id: 1, label: "key" }, "key");
    assert.equal(ints.set(0, "zero"), null)
    ints[1] = "one";
    assert.equal(ints.length(), 3)
    assert.equal(ints[0], "zero")
    assert.equal(ints.set(0, "again"), "zero")
    assert.equal(ints.get_or_insert(0, "unused"), "again")
    assert.equal(ints[Key { id: 1, label: "other" }], "key")
    assert.equal(ints.delete(0), "again")
    assert.is_true(!ints.has(0))
    assert.equal(ints.keys().collect()[1], 1)
    assert.equal(ints.values().collect(), ["key", "one"])

    own texts: map<string | Text, int> = {};
    texts.set(Text { value: "a" }, 1);
    assert.equal(texts.set("a", 2), null)
    assert.equal(texts.length(), 2)
    assert.equal(texts["a"], 2)
    assert.equal(texts[Text { value: "a" }], 1)
    assert.equal(texts.delete("a"), 2)
    assert.equal(texts.get("a"), null)
    assert.equal(texts.length(), 1)
}

test "string and int keys keep insertion order through removal and reinsertion" {
    own m: map<string, int> = {};
    for (own i = 0; i < 100; i += 1) {
        m.set(i.to_string(), i);
    }
    for (own i = 0; i < 100; i += 2) {
        assert.equal(m.delete(i.to_string()), i)
    }
    m["0"] = 1000;
    assert.equal(m.length(), 51)
    assert.equal(m.keys().collect()[0], "1")
    assert.equal(m.keys().collect()[50], "0")
    assert.equal(m["99"], 99)
    assert.is_true(!m.has("98"))

    own ints: map<int, int> = {};
    for (own i = 0; i < 100; i += 1) {
        ints[i * 7] = i;
    }
    assert.equal(ints.delete(0), 0)
    assert.equal(ints.get_or_insert(0, -1), -1)
    assert.equal(ints.keys().collect()[0], 7)
    assert.equal(ints.keys().collect()[99], 0)
    assert.equal(ints[693], 99)
}
