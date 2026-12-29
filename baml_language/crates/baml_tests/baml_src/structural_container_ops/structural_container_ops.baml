// Rendering, structural equality, `deep_copy`, bigint shifts, `Array.at` and
// map iteration over larger containers.

class ScEmpty {}

class ScBoxed<T> {
    value: T?
}

class ScLabel {
    text: string
}

class ScTag {
    id: int
    note: string

    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            self.id == other.id
        }
        function hash(self, state: baml.hash.Hasher) -> void throws never {
            self.id.hash(state)
        }
    }
}

class ScNode {
    next: ScNode?
    tag: ScTag
}

class ScNeverEqual {
    value: int

    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never { false }
        function hash(self, state: baml.hash.Hasher) -> void throws never {
            self.value.hash(state)
        }
    }
}

class ScDeepNode {
    v: int
    next: ScDeepNode?
}

function sc_make_deep(n: int, leaf: int) -> ScDeepNode {
    let cur = ScDeepNode { v: leaf, next: null };
    let i = 0;
    while (i < n) {
        cur = ScDeepNode { v: i, next: cur };
        i += 1;
    }
    cur
}

function sc_big_map() -> map<string, int> {
    let big_map: map<string, int> = {};
    let mi = 0;
    while (mi < 200) {
        big_map[`k${mi}`] = mi;
        mi += 1;
    }
    big_map
}

function sc_sum_entries(m: map<string, int>) -> int {
    let sum = 0;
    for (let entry in m) {
        sum += entry.1;
    }
    sum
}

test "float_to_string_keeps_a_fraction_and_sign" {
    let n = -7;
    assert.equal(
        `${(1.0).to_string()} ${(-0.0).to_string()} ${(100.0).to_string()} 1e16->${(1e16).to_string()} ${(n * 1.0).to_string()} ${(0.5).to_string()}`,
        "1.0 -0.0 100.0 1e16->10000000000000000.0 -7.0 0.5"
    )
}

test "container_and_class_rendering_quotes_nested_strings" {
    assert.equal(["a", "b"].to_string(), "[\"a\", \"b\"]");
    assert.equal({ "k": "v" }.to_string(), "{\"k\": \"v\"}");
    assert.equal((ScLabel { text: "hi" }).to_string(), "ScLabel { text: \"hi\" }");
    assert.equal((42,).to_string(), "(42,)");
    assert.equal((ScEmpty {}).to_string(), "ScEmpty")
}

test "same_reference_is_equal_even_when_equals_says_no" {
    let never_a = ScNeverEqual { value: 1 };
    assert.is_true(never_a == never_a);
    assert.is_true(!(never_a == ScNeverEqual { value: 1 }))
}

test "generic_class_instances_compare_their_type_arguments" {
    let bi: unknown = ScBoxed<int> { value: null };
    let bs: unknown = ScBoxed<string> { value: null };
    let bi2: unknown = ScBoxed<int> { value: null };
    assert.is_true(bi == bi2);
    assert.is_true(!(bi == bs))
}

test "cyclic_values_compare_structurally_with_custom_equality_inside" {
    let ca = ScNode {
        next: ScNode { next: null, tag: ScTag { id: 1, note: "inner-left" } },
        tag: ScTag { id: 1, note: "left" },
    };
    let cb = ScNode {
        next: ScNode { next: null, tag: ScTag { id: 1, note: "inner-right" } },
        tag: ScTag { id: 1, note: "right" },
    };
    let cc = ScNode {
        next: ScNode { next: null, tag: ScTag { id: 2, note: "inner-left" } },
        tag: ScTag { id: 2, note: "left" },
    };
    assert.is_true(ca == cb);
    assert.is_true(!(ca == cc));
    assert.is_true(ca == ca)
}

test "deep_acyclic_values_compare_structurally" {
    let d1 = sc_make_deep(250, 99);
    let d2 = sc_make_deep(250, 99);
    let d3 = sc_make_deep(250, 100);
    assert.is_true(d1 == d2);
    assert.is_true(!(d1 == d3))
}

test "map_keys_compare_by_content" {
    let mk1: map<string, int> = { "a": 1, "b": 2 };
    let mk2: map<string, int> = { "b": 2, "a": 1 };
    let mk3: map<string, int> = { "a": 1, "b": 3 };
    let mm: map<map<string, int>, string> = {};
    mm[mk1] = "first";
    mm[mk3] = "third";
    assert.equal(mm[mk2], "first");
    assert.equal(mm[mk3], "third");
    assert.equal(mm.length(), 2)
}

test "deep_copy_of_a_map_isolates_nested_values" {
    let orig: map<string, int[]> = { "x": [1, 2], "y": [3] };
    let copy = baml.deep_copy(orig);
    copy["x"].push(99);
    copy["z"] = [4];
    assert.equal(orig.length(), 2);
    assert.equal(orig["x"].length(), 2);
    assert.equal(copy["x"].length(), 3);
    assert.equal(copy.length(), 3)
}

test "bigint_shift_by_a_huge_amount_does_not_overflow" {
    let big_shift = 1n << 100n;
    assert.is_true((1n >> big_shift) == 0n);
    assert.is_true(((-5n) >> big_shift) == -1n)
}

test "bigint_comparison_and_multiplication_across_limbs" {
    assert.is_true(123456789012345678901234567890n > 100000000000000000000000000000n);
    assert.is_true(-123456789012345678901234567890n < -1n);
    assert.is_true(7n * 6n == 42n)
}

test "array_push_and_at" {
    let arr: int[] = [10, 20];
    assert.equal(arr.push(30), 3);
    assert.equal(arr.at(0), 10);
    assert.equal(arr.at(-1), 30);
    assert.equal(arr.at(99), null);
    assert.equal(arr.at(-99), null)
}

test "map_iteration_sums_entries" {
    assert.equal(sc_sum_entries(sc_big_map()), 19900)
}

test "map_iteration_skips_deleted_entries" {
    let m = sc_big_map();
    let _ = m.delete("k50");
    let _ = m.delete("k100");
    assert.equal(sc_sum_entries(m), 19750)
}

test "map_entry_at_returns_a_typed_tuple" {
    let m = sc_big_map();
    let _ = m.delete("k50");
    let typed_entry: unknown = m._entry_at(0);
    assert.is_true(typed_entry is (string, int))
}
