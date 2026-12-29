// Tests for the built-in `set<T>` (`baml.Set<T>`) type and `Array.is_empty()`.

function take_int_set(move xs: set<int>) -> set<int> throws never {
    xs
}

function type_set_names(types: set<reflect.Type>) -> set<string> throws never {
    let out: set<string> = set.new();
    for (let ty in types) {
        out.add(ty.to_string());
    }
    out
}

test "set_int_core_operations" {
    let s: set<int> = set.new();
    assert.is_true(s.is_empty());
    assert.equal(s.length(), 0);
    assert.equal(s.has(1), false);

    assert.is_true(s.add(10));
    assert.is_true(s.add(20));
    assert.equal(s.add(10), false);
    assert.is_true(s.add(30));

    assert.equal(s.is_empty(), false);
    assert.equal(s.length(), 3);
    assert.is_true(s.has(10));
    assert.is_true(s.has(20));
    assert.is_true(s.has(30));
    assert.equal(s.has(99), false);

    let vals = s.values();
    let expected_vals = [10, 20, 30];
    assert.equal(vals, expected_vals);

    assert.is_true(s.remove(20));
    assert.equal(s.remove(20), false);
    assert.equal(s.length(), 2);
    let after_remove = s.values();
    let expected_after_remove = [10, 30];
    assert.equal(after_remove, expected_after_remove);

    s.clear();
    assert.is_true(s.is_empty());
    assert.equal(s.length(), 0)
}

test "set_from_and_class_spelling_equivalence" {
    let a: set<string> = set.from(["b", "a", "b", "c"]);
    let b: baml.Set<string> = baml.Set.from(["b", "a", "c"]);
    assert.is_true(a == b);
    let vals = a.values();
    let expected = ["b", "a", "c"];
    assert.equal(vals, expected);

    let via_class: baml.Set<int> = baml.Set.new<int>();
    via_class.add(1);
    let roundtrip = take_int_set(move via_class);
    assert.is_true(roundtrip.has(1));
    assert.equal(reflect.Type.of<set<int>>().to_string(), "set<int>");
    assert.is_true(reflect.Type.of<set<int>>() == reflect.Type.of<baml.Set<int>>())
}

test "set_reflect_type_elements" {
    let ts: set<reflect.Type> = set.new();
    assert.is_true(ts.add(reflect.Type.of<int>()));
    assert.is_true(ts.add(reflect.Type.of<string>()));
    assert.equal(ts.add(reflect.Type.of<int>()), false);
    assert.equal(ts.length(), 2);
    assert.is_true(ts.has(reflect.Type.of<int>()));
    assert.is_true(ts.has(reflect.Type.of<string>()));
    assert.equal(ts.has(reflect.Type.of<bool>()), false);

    let names = type_set_names(ts);
    let expected = set.from(["int", "string"]);
    assert.is_true(names == expected)
}

test "set_iteration_and_iterable_interface" {
    let s = set.from([3, 1, 4, 1, 5]);
    let collected: int[] = [];
    for (let x in s) {
        collected.push(x);
    }
    let expected = [3, 1, 4, 5];
    assert.equal(collected, expected);

    let iterable: baml.iter.Iterable<Item = int, Error = never> = s;
    let via_iter = iterable.iter().collect();
    assert.equal(via_iter, expected)
}

test "set_algebra_union_intersection_difference" {
    let a: set<int> = set.from([1, 2, 3]);
    let b = set.from([3, 4, 5]);

    let u = a.union(b);
    let u_vals = u.values();
    let expected_u = [1, 2, 3, 4, 5];
    assert.equal(u_vals, expected_u);

    let inter = a.intersection(b);
    let inter_vals = inter.values();
    let expected_inter = [3];
    assert.equal(inter_vals, expected_inter);

    let diff = a.difference(b);
    let diff_vals = diff.values();
    let expected_diff = [1, 2];
    assert.equal(diff_vals, expected_diff);

    // Neither input was mutated.
    let a_vals = a.values();
    let b_vals = b.values();
    let expected_a = [1, 2, 3];
    let expected_b = [3, 4, 5];
    assert.equal(a_vals, expected_a);
    assert.equal(b_vals, expected_b)
}

test "set_equality_hash_and_to_string" {
    let a: set<int> = set.from([1, 2, 3]);
    let b = set.from([3, 1, 2]);
    let c = set.from([1, 2, 4]);

    assert.is_true(a == b);
    assert.equal(a != b, false);
    assert.equal(a == c, false);
    assert.is_true(a != c);

    // Order-independent hashing allows sets to be used as map keys.
    let labels: map<set<int>, string> = {};
    labels.set(a.clone(), "one-two-three");
    assert.equal(labels.get(b), "one-two-three");
    assert.is_true(labels.has(b));
    assert.equal(labels.has(c), false);

    let empty: set<int> = set.new();
    assert.equal(string.from(empty), "set {}");
    assert.equal(string.from(a), "set {1, 2, 3}")
}

test "array_is_empty" {
    let empty: int[] = [];
    let non_empty: int[] = [1, 2, 3];
    assert.is_true(empty.is_empty());
    assert.equal(non_empty.is_empty(), false);
    non_empty.clear();
    assert.is_true(non_empty.is_empty())
}

test "set_identifier_not_reserved_keyword" {
    // `map.set(k, v)` continues to work cleanly.
    let m: map<string, int> = {};
    m.set("k", 42);
    assert.equal(m.get("k"), 42);

    // A local variable named `set` continues to work cleanly.
    let set = 1;
    assert.equal(set + 2, 3)
}

test "local_set_variable_shadows_static_qualifier" {
    let set: set<int> = set.from([1, 2]);
    assert.is_true(set.add(3));
    assert.equal(set.length(), 3)
}
