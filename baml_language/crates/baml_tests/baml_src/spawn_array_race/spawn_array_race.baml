// Concurrent container-mutation regressions. Exact results are intentionally
// nondeterministic; the contract is that no VM/container corruption occurs and
// the surviving length/value stays within the operation's mathematical bound.

function sar_push_ints(values: int[], n: int) -> int {
    own i = 0;
    while (i < n) {
        values.push(i);
        i += 1
    }
    values.length()
}

function sar_pop_ints(values: int[], n: int) -> int {
    own i = 0;
    while (i < n) {
        values.pop();
        i += 1
    }
    0
}

function sar_read_ints(values: int[], n: int) -> int {
    own i = 0;
    own total = 0;
    while (i < n) {
        if (values.length() > 0) {
            total += values[0]
        }
        i += 1
    }
    total
}

function sar_array_push() -> int {
    own values: int[] = [];
    own a = spawn { sar_push_ints(values, 200) };
    own b = spawn { sar_push_ints(values, 200) };
    own c = spawn { sar_push_ints(values, 200) };
    own d = spawn { sar_push_ints(values, 200) };
    (await a) + (await b) + (await c) + (await d);
    values.length()
}

test "racing_array_push_does_not_crash" {
    own length = sar_array_push();
    assert.is_true(length >= 0 && length <= 800)
}

function sar_array_push_pop() -> int {
    own values = [1, 2, 3, 4, 5];
    own push = spawn { sar_push_ints(values, 500) };
    own pop = spawn { sar_pop_ints(values, 500) };
    (await push) + (await pop);
    values.length()
}

test "racing_array_push_pop_does_not_crash" {
    own length = sar_array_push_pop();
    assert.is_true(length >= 0 && length <= 505)
}

function sar_array_read_grow() -> int {
    own values = [1];
    own grow = spawn { sar_push_ints(values, 1000) };
    own read_a = spawn { sar_read_ints(values, 500) };
    own read_b = spawn { sar_read_ints(values, 500) };
    (await grow) + (await read_a) + (await read_b);
    values.length()
}

test "racing_array_index_read_vs_grow_does_not_crash" {
    own length = sar_array_read_grow();
    assert.is_true(length >= 1 && length <= 1001)
}

function sar_set_map(values: map<string, int>, key: string, n: int) -> int {
    own i = 0;
    while (i < n) {
        values.set(key, i);
        i += 1
    }
    0
}

function sar_delete_map(values: map<string, int>, key: string, n: int) -> int {
    own i = 0;
    while (i < n) {
        values.delete(key);
        i += 1
    }
    0
}

function sar_map_set_delete() -> int {
    own values: map<string, int> = {};
    own set_a = spawn { sar_set_map(values, "a", 200) };
    own set_b = spawn { sar_set_map(values, "b", 200) };
    own delete_a = spawn { sar_delete_map(values, "a", 200) };
    (await set_a) + (await set_b) + (await delete_a);
    values.length()
}

test "racing_map_set_delete_does_not_crash" {
    own length = sar_map_set_delete();
    assert.is_true(length >= 0 && length <= 2)
}

function sar_store_bytes(values: uint8array, n: int) -> int {
    own i = 0;
    while (i < n) {
        values[i % values.length()] = i;
        i += 1
    }
    values.length()
}

function sar_read_bytes(values: uint8array, n: int) -> int {
    own i = 0;
    own total = 0;
    while (i < n) {
        total += values[i % values.length()];
        i += 1
    }
    total
}

function sar_sort_bytes(values: uint8array, n: int) -> int {
    own i = 0;
    while (i < n) {
        values.sort();
        i += 1
    }
    0
}

function sar_bytes_store() -> int {
    own values = uint8array.zeroes(64);
    own a = spawn { sar_store_bytes(values, 200) };
    own b = spawn { sar_store_bytes(values, 200) };
    own c = spawn { sar_store_bytes(values, 200) };
    own d = spawn { sar_store_bytes(values, 200) };
    (await a) + (await b) + (await c) + (await d);
    values.length()
}

test "racing_uint8array_store_does_not_crash" {
    assert.is_true(sar_bytes_store() == 64)
}

function sar_bytes_read_store() -> int {
    own values = uint8array.zeroes(64);
    own store = spawn { sar_store_bytes(values, 1000) };
    own read_a = spawn { sar_read_bytes(values, 500) };
    own read_b = spawn { sar_read_bytes(values, 500) };
    own total = (await store) + (await read_a) + (await read_b);
    total
}

test "racing_uint8array_index_read_vs_store_does_not_crash" {
    own total = sar_bytes_read_store();
    assert.is_true(total >= 64 && total <= 64 + 1000 * 255)
}

function sar_bytes_sort_store() -> int {
    own values = uint8array.zeroes(64);
    own store = spawn { sar_store_bytes(values, 300) };
    own sort = spawn { sar_sort_bytes(values, 100) };
    (await store) + (await sort);
    values.length()
}

test "racing_uint8array_sort_vs_store_does_not_crash" {
    assert.is_true(sar_bytes_sort_store() == 64)
}

function sar_captured_local_increment() -> int {
    own value = 0;
    own a = spawn {
        own i = 0;
        while (i < 400) {
            value += 1;
            i += 1
        }
        0
    };
    own b = spawn {
        own i = 0;
        while (i < 400) {
            value += 1;
            i += 1
        }
        0
    };
    (await a) + (await b);
    value
}

test "racing_captured_local_increment_does_not_crash" {
    own value = sar_captured_local_increment();
    assert.is_true(value >= 0 && value <= 800)
}

class SarCounter {
    value: int,
}

function sar_bump(counter: SarCounter, n: int) -> int {
    own i = 0;
    while (i < n) {
        counter.value += 1;
        i += 1
    }
    counter.value
}

function sar_class_field_increment() -> int {
    own counter = SarCounter { value: 0 };
    own a = spawn { sar_bump(counter, 400) };
    own b = spawn { sar_bump(counter, 400) };
    (await a) + (await b);
    counter.value
}

test "racing_class_field_increment_does_not_crash" {
    own value = sar_class_field_increment();
    assert.is_true(value >= 0 && value <= 800)
}
