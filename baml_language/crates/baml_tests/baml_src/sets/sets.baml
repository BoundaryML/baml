// Tests for the built-in `set<T>` (`baml.Set<T>`) type and `Array.is_empty()`.

function take_int_set(own xs: set<int>) -> set<int> throws never {
    xs
}

function type_set_names(types: set<reflect.Type>) -> set<string> throws never {
    own out: set<string> = set.new();
    for (borrow ty in types.values()) {
        out.add(ty.to_string());
    }
    out
}

test "set_int_core_operations" {
    own s: set<int> = set.new();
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

    own vals = s.values();
    own expected_vals = [10, 20, 30];
    assert.equal(vals, expected_vals);

    assert.is_true(s.remove(20));
    assert.equal(s.remove(20), false);
    assert.equal(s.length(), 2);
    own after_remove = s.values();
    own expected_after_remove = [10, 30];
    assert.equal(after_remove, expected_after_remove);

    s.clear();
    assert.is_true(s.is_empty());
    assert.equal(s.length(), 0)
}

test "set_from_and_class_spelling_equivalence" {
    own a: set<string> = set.from(["b", "a", "b", "c"]);
    own b: baml.Set<string> = baml.Set.from(["b", "a", "c"]);
    assert.is_true(a == b);
    own vals = a.values();
    own expected = ["b", "a", "c"];
    assert.equal(vals, expected);

    own via_class: baml.Set<int> = baml.Set.new<int>();
    via_class.add(1);
    own roundtrip = take_int_set(own via_class);
    assert.is_true(roundtrip.has(1));
    assert.equal(reflect.Type.of<set<int>>().to_string(), "set<int>");
    assert.is_true(reflect.Type.of<set<int>>() == reflect.Type.of<baml.Set<int>>())
}

test "set_reflect_type_elements" {
    own ts: set<reflect.Type> = set.new();
    assert.is_true(ts.add(reflect.Type.of<int>()));
    assert.is_true(ts.add(reflect.Type.of<string>()));
    assert.equal(ts.add(reflect.Type.of<int>()), false);
    assert.equal(ts.length(), 2);
    assert.is_true(ts.has(reflect.Type.of<int>()));
    assert.is_true(ts.has(reflect.Type.of<string>()));
    assert.equal(ts.has(reflect.Type.of<bool>()), false);

    own names = type_set_names(ts);
    own expected = set.from(["int", "string"]);
    assert.is_true(names == expected)
}

test "set_iteration_and_iterable_interface" {
    own s = set.from([3, 1, 4, 1, 5]);
    own collected: int[] = [];
    for (borrow x in s) {
        collected.push(x);
    }
    own expected = [3, 1, 4, 5];
    assert.equal(collected, expected);

    own iterable: baml.iter.Iterable<Item = int, Error = never> = s;
    own via_iter = iterable.iter().collect();
    assert.equal(via_iter, expected)
}

test "set_algebra_union_intersection_difference" {
    own a = set.from([1, 2, 3]);
    own b = set.from([3, 4, 5]);

    own u = a.union(b);
    own u_vals = u.values();
    own expected_u = [1, 2, 3, 4, 5];
    assert.equal(u_vals, expected_u);

    own inter = a.intersection(b);
    own inter_vals = inter.values();
    own expected_inter = [3];
    assert.equal(inter_vals, expected_inter);

    own diff = a.difference(b);
    own diff_vals = diff.values();
    own expected_diff = [1, 2];
    assert.equal(diff_vals, expected_diff);

    // Neither input was mutated.
    own a_vals = a.values();
    own b_vals = b.values();
    own expected_a = [1, 2, 3];
    own expected_b = [3, 4, 5];
    assert.equal(a_vals, expected_a);
    assert.equal(b_vals, expected_b)
}

test "set_equality_hash_and_to_string" {
    own a = set.from([1, 2, 3]);
    own b = set.from([3, 1, 2]);
    own c = set.from([1, 2, 4]);

    assert.is_true(a == b);
    assert.equal(a != b, false);
    assert.equal(a == c, false);
    assert.is_true(a != c);

    // Order-independent hashing allows sets to be used as map keys.
    own labels: map<set<int>, string> = {};
    labels.set(a.clone(), "one-two-three");
    assert.equal(labels.get(b), "one-two-three");
    assert.is_true(labels.has(b));
    assert.equal(labels.has(c), false);

    own empty: set<int> = set.new();
    assert.equal(string.from(empty), "set {}");
    assert.equal(string.from(a), "set {1, 2, 3}")
}

test "array_is_empty" {
    own empty: int[] = [];
    own non_empty: int[] = [1, 2, 3];
    assert.is_true(empty.is_empty());
    assert.equal(non_empty.is_empty(), false);
    non_empty.clear();
    assert.is_true(non_empty.is_empty())
}

test "set_identifier_not_reserved_keyword" {
    // `map.set(k, v)` continues to work cleanly.
    own m: map<string, int> = {};
    m.set("k", 42);
    assert.equal(m.get("k"), 42);

    // A local variable named `set` continues to work cleanly.
    own set = 1;
    assert.equal(set + 2, 3)
}

test "local_set_variable_shadows_static_qualifier" {
    own set: set<int> = set.from([1, 2]);
    assert.is_true(set.add(3));
    assert.equal(set.length(), 3)
}
