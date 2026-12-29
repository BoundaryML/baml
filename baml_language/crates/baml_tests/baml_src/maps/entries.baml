class EntryBox {
    value: int,
}

test "map entries preserve insertion order and declared tuple slots" {
    let values: map<int, string?> = { 2: "two", 1: null };
    let entries = values.entries().collect();
    assert.equal(entries, [(2, "two"), (1, null)]);
    assert.is_true(
        reflect.Type.of_value(entries) == reflect.Type.of<(int, string?)[]>(),
    );
    assert.is_true(
        reflect.Type.of_value(entries[0]) == reflect.Type.of<(int, string?)>(),
    );
    let empty: map<int, EntryBox?> = {};
    assert.is_true(
        reflect.Type.of_value(empty.entries().collect()) == reflect.Type.of<(int, EntryBox?)[]>(),
    )
}

test "collected map entries snapshot slots and share mutable children across GC" {
    let key = EntryBox { value: 1 };
    let child = baml.sync.Mutex.new(EntryBox { value: 10 });
    let values: map<EntryBox, baml.sync.Mutex<EntryBox>?> = {};
    values[key] = child;
    let entries = values.entries().collect();
    values[key] = null;
    values.clear();
    baml.sys.collect_garbage();
    key.value = 2;
    child.with((mut c: EntryBox) -> void { c.value = 20; });
    assert.equal(entries[0].0.value, 1);
    assert.equal(entries[0].1?.with((mut c: EntryBox) -> int { c.value }), 20);
    assert.is_true(
        reflect.Type.of_value(entries[0]) == reflect.Type.of<(EntryBox, baml.sync.Mutex<EntryBox>?)>(),
    );
    entries.push((EntryBox { value: 3 }, null));
    assert.equal(values.length(), 0)
}

test "map from entries handles duplicate keys in insertion order" {
    let pairs: (int, string?)[] = [(2, "first"), (1, null), (2, "last")];
    let values = baml.Map.from_entries(pairs);
    assert.equal(values.entries().collect(), [(2, "last"), (1, null)]);
    assert.is_true(values.has(1));
    let empty: (int, string?)[] = [];
    let result = baml.Map.from_entries(empty);
    assert.equal(result.length(), 0);
    assert.is_true(
        reflect.Type.of_value(result) == reflect.Type.of<map<int, string?>>(),
    )
}

test "map from entries consumes lazy sources and propagates their errors" {
    let values = baml.Map.from_entries([10, 20].enumerate());
    assert.equal(values.entries().collect(), [(0, 10), (1, 20)]);
    let caught = false;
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
    let first = root.map_hash.Key {
        id: 1,
        label: "first",
    };
    let equal = root.map_hash.Key {
        id: 1,
        label: "replacement",
    };
    let pairs: (root.map_hash.Key, int)[] = [(first, 1), (equal.clone(), 2)];
    let values: map<root.map_hash.Key, int> = baml.Map.from_entries(pairs);
    baml.sys.collect_garbage();
    assert.equal(values.length(), 1);
    assert.equal(values.entries().collect()[0].0.label, "first");
    assert.equal(values[equal], 2)
}

test "map entry children remain shared when the snapshot escapes to a task" {
    let values: map<int, baml.sync.Mutex<int[]>> = { 1: baml.sync.Mutex.new([10]) };
    let entry = values.entries().collect()[0];
    let extracted = entry.1;
    let worker = spawn {
        extracted.with((mut xs: int[]) -> void { xs.push(20); });
    };
    let original: baml.sync.Mutex<int[]> = values.get(1) else {
        return;
    };
    original.with((mut xs: int[]) -> void { xs.push(30); });
    await worker;
    let items = values[1].with((mut xs: int[]) -> int[] { xs.clone() });
    assert.equal(items.length(), 3);
    assert.is_true(items.includes(20));
    assert.is_true(items.includes(30))
}

test "maps are iterable pairs and can be passed directly to from entries" {
    let source: map<int, string?> = { 2: "two", 1: null };
    let visited: (int, string?)[] = [];
    for (let (let key, let value) in source) {
        visited.push((key, value));
    }
    assert.equal(visited, [(2, "two"), (1, null)]);
    assert.equal(baml.Map.from_entries(source), source);
    assert.equal(source.iter().collect(), source.entries().collect());
    assert.equal(source.keys().collect(), [2, 1]);
    assert.equal(source.values().collect(), ["two", null])
}

test "map adapters read on demand and create independent cursors" {
    let source: map<int, string?> = {};
    source[2] = "two";
    source[1] = null;
    let entries = source.entries();
    let keys = source.keys();
    let values = source.values();
    // Adapters snapshot `source` on creation under value semantics, so
    // subsequent writes to `source` do not affect existing cursors.
    source[3] = "three";
    assert.equal(entries.next(), (2, "two"));
    assert.equal(entries.collect(), [(1, null)]);
    assert.equal(keys.collect(), [2, 1]);
    assert.equal(values.collect(), ["two", null]);
    assert.equal(source.entries().take(1).collect(), [(2, "two")]);
    assert.equal(source.entries().collect(), [(2, "two"), (1, null), (3, "three")])
}

test "map value adapters observe updates before traversal begins" {
    let source: map<int, string?> = { 1: "before" };
    let values = source.values();
    let entries = source.entries();
    source[1] = null;
    baml.sys.collect_garbage();
    // Under value semantics, adapters snapshot the map on creation, so
    // existing adapters retain `"before"` while fresh adapters see `null`.
    assert.equal(values.collect(), ["before"]);
    assert.equal(entries.collect(), [(1, "before")]);
    assert.equal(source.values().collect(), [null]);
    assert.equal(source.entries().collect(), [(1, null)])
}

test "a lazy map iterator keeps its source and slot types alive across GC" {
    let entries = {
        let source: map<int, EntryBox?> = { 1: EntryBox { value: 7 }, 2: null };
        source.entries()
    };
    baml.sys.collect_garbage();
    let collected = entries.collect();
    assert.equal(collected[0].1?.value, 7);
    assert.equal(collected[1].1, null);
    assert.is_true(
        reflect.Type.of_value(collected) == reflect.Type.of<(int, EntryBox?)[]>(),
    )
}
