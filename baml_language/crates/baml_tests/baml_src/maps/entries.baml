class EntryBoxCell {
    mut value: int,
}

class EntryBox {
    cell: baml.sync.Mutex<EntryBoxCell>,

    function new(value: int) -> EntryBox throws never {
        EntryBox {
            cell: baml.sync.Mutex.new(EntryBoxCell { value: value }),
        }
    }

    function get(self) -> int throws never {
        self.cell.with((g) -> { g.value })
    }

    function set(self, value: int) -> void throws never {
        self.cell.with((g) -> {
            g.value = value;
        })
    }

    implements baml.Clone {}
}

test "map entries preserve insertion order and declared tuple slots" {
    own values: map<int, string?> = { 2: "two", 1: null };
    own entries = values.entries().collect();
    assert.equal(entries, [(2, "two"), (1, null)]);
    assert.is_true(
        reflect.Type.of_value(entries) == reflect.Type.of<(int, string?)[]>(),
    );
    assert.is_true(
        reflect.Type.of_value(entries[0]) == reflect.Type.of<(int, string?)>(),
    );
    own empty: map<int, EntryBox?> = {};
    assert.is_true(
        reflect.Type.of_value(empty.entries().collect()) == reflect.Type.of<(int, EntryBox?)[]>(),
    )
}

test "collected map entries snapshot slots and share mutable children across GC" {
    own key = EntryBox.new(1);
    own child = EntryBox.new(10);
    own values: map<EntryBox, EntryBox?> = {};
    values[key.clone()] = child.clone();
    own entries = values.entries().collect();
    values[key.clone()] = null;
    values.clear();
    baml.sys.collect_garbage();
    key.set(2);
    child.set(20);
    assert.equal(entries[0].0.get(), 2);
    assert.equal(entries[0].1?.get(), 20);
    assert.is_true(
        reflect.Type.of_value(entries[0]) == reflect.Type.of<(EntryBox, EntryBox?)>(),
    );
    entries.push((EntryBox.new(3), null));
    assert.equal(values.length(), 0)
}

test "map from entries handles duplicate keys in insertion order" {
    own pairs: (int, string?)[] = [(2, "first"), (1, null), (2, "last")];
    own values: map<int, string?> = baml.Map.from_entries(own pairs);
    assert.equal(values.entries().collect(), [(2, "last"), (1, null)]);
    assert.is_true(values.has(1));
    own empty: (int, string?)[] = [];
    own result = baml.Map.from_entries(own empty);
    assert.equal(result.length(), 0);
    assert.is_true(
        reflect.Type.of_value(result) == reflect.Type.of<map<int, string?>>(),
    )
}

test "map from entries consumes lazy sources and propagates their errors" {
    own values = baml.Map.from_entries([10, 20].enumerate());
    assert.equal(values.entries().collect(), [(0, 10), (1, 20)]);
    own caught = false;
    {
        baml.Map.from_entries(root.iter.FlakyIterator.new([10, 20], 1).enumerate());
    } catch (e) {
        baml.errors.InvalidArgument => {
            caught = true;
        },
    };
    assert.is_true(caught)
}

test "map from entries uses custom equality and retains the first key" {
    own first = root.map_hash.Key {
        id: 1,
        label: "first",
    };
    own equal = root.map_hash.Key {
        id: 1,
        label: "replacement",
    };
    own pairs: (root.map_hash.Key, int)[] = [(first, 1), (equal, 2)];
    own values: map<root.map_hash.Key, int> = baml.Map.from_entries(own pairs);
    baml.sys.collect_garbage();
    assert.equal(values.length(), 1);
    assert.equal(values.entries().collect()[0].0.label, "first");
    assert.equal(
        values[
            root.map_hash.Key {
                id: 1,
                label: "replacement",
            }
        ],
        2,
    )
}

test "map entry children remain shared when the snapshot escapes to a task" {
    own values: map<int, baml.sync.Mutex<int[]>> = { 1: baml.sync.Mutex.new([10]) };
    own entry = values.entries().collect()[0];
    own (_, extracted) = entry;
    scope {
        own worker = spawn {
            extracted.with((g) -> {
                g.push(20);
            })
        };
        borrow original: baml.sync.Mutex<int[]> = values.get(1) else {
            return;
        };
        original.with((g) -> {
            g.push(30);
        });
        await worker;
    }
    values[1].with((g) -> {
        assert.equal(g.length(), 3);
        assert.is_true(g.includes(20));
        assert.is_true(g.includes(30))
    })
}

test "maps are iterable pairs and can be passed directly to from entries" {
    own source: map<int, string?> = { 2: "two", 1: null };
    own visited: (int, string?)[] = [];
    for (borrow (borrow key, borrow value) in source) {
        visited.push((key, value));
    }
    assert.equal(visited, [(2, "two"), (1, null)]);
    assert.equal(baml.Map.from_entries(source.clone()), source);
    assert.equal(source.clone().iter().collect(), source.entries().collect());
    assert.equal(source.keys().collect(), [2, 1]);
    assert.equal(source.values().collect(), ["two", null])
}

test "map adapters read on demand and create independent cursors" {
    own source: map<int, string?> = {};
    own entries = source.entries();
    own keys = source.keys();
    own values = source.values();
    // No traversal has begun: constructing adapters must not copy the map.
    source[2] = "two";
    source[1] = null;
    assert.equal(entries.next(), (2, "two"));
    assert.equal(entries.collect(), [(1, null)]);
    assert.equal(keys.collect(), [2, 1]);
    assert.equal(values.collect(), ["two", null]);
    assert.equal(source.entries().take(1).collect(), [(2, "two")]);
    assert.equal(source.entries().collect(), [(2, "two"), (1, null)])
}

test "map value adapters observe updates before traversal begins" {
    own source: map<int, string?> = { 1: "before" };
    own values = source.values();
    own entries = source.entries();
    source[1] = null;
    baml.sys.collect_garbage();
    assert.equal(values.collect(), [null]);
    assert.equal(entries.collect(), [(1, null)])
}

test "a lazy map iterator keeps its source and slot types alive across GC" {
    own entries = {
        own source: map<int, EntryBox?> = { 1: EntryBox.new(7), 2: null };
        source.entries()
    };
    baml.sys.collect_garbage();
    own collected = entries.collect();
    assert.equal(collected[0].1?.get(), 7);
    assert.equal(collected[1].1, null);
    assert.is_true(
        reflect.Type.of_value(collected) == reflect.Type.of<(int, EntryBox?)[]>(),
    )
}
