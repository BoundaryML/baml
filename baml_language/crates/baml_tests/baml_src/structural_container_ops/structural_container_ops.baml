// Rendering, structural equality, `clone`, bigint shifts, `Array.at` and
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
    own box = [ScDeepNode { v: leaf, next: null }];
    own i = 0;
    while (i < n) {
        own prev = box.pop();
        box.push(ScDeepNode { v: i, next: prev });
        i += 1;
    }
    box.pop() ?? ScDeepNode { v: leaf, next: null }
}

function sc_big_map() -> map<string, int> {
    own big_map: map<string, int> = {};
    own mi = 0;
    while (mi < 200) {
        big_map[`k${mi}`] = mi;
        mi += 1;
    }
    big_map
}

function sc_sum_entries(own m: map<string, int>) -> int {
    own sum = 0;
    for (borrow entry in m) {
        sum += entry.1;
    }
    sum
}

test "float_to_string_keeps_a_fraction_and_sign" {
    own n = -7;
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
    own never_a = ScNeverEqual { value: 1 };
    assert.is_true(never_a == never_a);
    assert.is_true(!(never_a == ScNeverEqual { value: 1 }))
}

test "generic_class_instances_compare_their_type_arguments" {
    own bi: unknown = ScBoxed<int> { value: null };
    own bs: unknown = ScBoxed<string> { value: null };
    own bi2: unknown = ScBoxed<int> { value: null };
    assert.is_true(bi == bi2);
    assert.is_true(!(bi == bs))
}

test "cyclic_values_compare_structurally_with_custom_equality_inside" {
    // Under ownership, constructing a cyclic owned object graph (`ca.next = own ca`)
    // is rejected at compile time.
    own rejected = {
        own _ = reflect.Package.compile({ "main.baml": `
            class ScNode {
                mut next: ScNode?
                id: int
            }
            function f() -> bool throws never {
                own ca = ScNode { next: null, id: 1 };
                ca.next = ca;
                ca == ca
            }
        ` });
        false
    } catch (e) {
        reflect.errors.CompilationError => e.diagnostics.some((d) -> bool {
            d.message.includes("was given")
        }),
        _ => false,
    };
    assert.is_true(rejected)
}

test "deep_acyclic_values_compare_structurally" {
    own d1 = sc_make_deep(250, 99);
    own d2 = sc_make_deep(250, 99);
    own d3 = sc_make_deep(250, 100);
    assert.is_true(d1 == d2);
    assert.is_true(!(d1 == d3))
}

test "map_keys_compare_by_content" {
    own mk1: map<string, int> = { "a": 1, "b": 2 };
    own mk2: map<string, int> = { "b": 2, "a": 1 };
    own mk3: map<string, int> = { "a": 1, "b": 3 };
    own mm: map<map<string, int>, string> = {};
    mm[mk1] = "first";
    mm[mk3.clone()] = "third";
    assert.equal(mm[mk2], "first");
    assert.equal(mm[mk3], "third");
    assert.equal(mm.length(), 2)
}

test "clone_of_a_map_isolates_nested_values" {
    own orig: map<string, int[]> = { "x": [1, 2], "y": [3] };
    own copy = orig.clone();
    copy["x"].push(99);
    copy["z"] = [4];
    assert.equal(orig.length(), 2);
    assert.equal(orig["x"].length(), 2);
    assert.equal(copy["x"].length(), 3);
    assert.equal(copy.length(), 3)
}

test "bigint_shift_by_a_huge_amount_does_not_overflow" {
    own big_shift = 1n << 100n;
    assert.is_true((1n >> big_shift) == 0n);
    assert.is_true(((-5n) >> big_shift) == -1n)
}

test "bigint_comparison_and_multiplication_across_limbs" {
    assert.is_true(123456789012345678901234567890n > 100000000000000000000000000000n);
    assert.is_true(-123456789012345678901234567890n < -1n);
    assert.is_true(7n * 6n == 42n)
}

test "array_push_and_at" {
    own arr: int[] = [10, 20];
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
    own m = sc_big_map();
    own _ = m.delete("k50");
    own _ = m.delete("k100");
    assert.equal(sc_sum_entries(own m), 19750)
}

test "map_entries_yields_a_typed_tuple" {
    own m = sc_big_map();
    own _ = m.delete("k50");
    own it = m.entries();
    own typed_entry: unknown = it.next();
    assert.is_true(typed_entry is (string, int))
}
