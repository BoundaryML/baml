// `Array` methods that take callbacks, on a plain `int[]`: each is compiled
// from BAML source, with closures written at the call.

function acb_nums() -> int[] {
    [5, 1, 4, 2, 3]
}

function acb_doubled() -> int[] {
    acb_nums().map((x: int) -> int { x * 2 })
}

test "map_doubles_each_element" {
    assert.equal(acb_doubled(), [10, 2, 8, 4, 6])
}

test "filter_keeps_matching_elements_in_order" {
    assert.equal(acb_doubled().filter((x: int) -> bool { x >= 6 }), [10, 8, 6])
}

test "reduce_folds_from_the_initial_value" {
    assert.equal(acb_doubled().reduce((acc: int, x: int) -> int { acc + x }, 0), 30)
}

test "sort_by_orders_with_an_ordering_comparator" {
    own xs = [4, 1, 3, 2];
    borrow sorted = xs.sort_by((a: int, b: int) -> baml.ops.Ordering {
        if (a < b) { baml.ops.Ordering.Less } else if (a > b) { baml.ops.Ordering.Greater } else { baml.ops.Ordering.Equal }
    });
    assert.equal(sorted, [1, 2, 3, 4])
}

test "flat_map_concatenates_the_returned_arrays" {
    assert.equal([1, 2].flat_map((x: int) -> int[] { [x, x * 10] }), [1, 10, 2, 20])
}

function acb_find_big() -> int {
    match (acb_nums().find((x: int) -> bool { x > 3 })) {
        borrow v: int => v,
        null => -1,
    }
}

test "find_returns_the_first_match" {
    assert.equal(acb_find_big(), 5)
}

test "find_returns_null_without_a_match" {
    assert.is_true(acb_nums().find((x: int) -> bool { x > 99 }) == null)
}

test "some_is_true_when_one_element_matches" {
    assert.is_true(acb_nums().some((x: int) -> bool { x == 5 }))
}

test "every_is_true_when_all_elements_match" {
    assert.is_true(acb_nums().every((x: int) -> bool { x > 0 }))
}

test "every_is_false_when_one_element_fails" {
    assert.is_true(!acb_nums().every((x: int) -> bool { x > 1 }))
}
