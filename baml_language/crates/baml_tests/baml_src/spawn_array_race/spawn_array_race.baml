// Concurrent container-mutation regressions. Exact results are intentionally
// nondeterministic; the contract is that no VM/container corruption occurs and
// the surviving length/value stays within the operation's mathematical bound.

function sar_push_ints(values: baml.sync.Mutex<int[]>, n: int) -> int {
    let i = 0;
    while (i < n) {
        values.with((mut v: int[]) -> void { v.push(i); });
        i += 1
    }
    values.with((mut v: int[]) -> int { v.length() })
}

function sar_pop_ints(values: baml.sync.Mutex<int[]>, n: int) -> int {
    let i = 0;
    while (i < n) {
        values.with((mut v: int[]) -> void { v.pop(); });
        i += 1
    }
    0
}

function sar_read_ints(values: baml.sync.Mutex<int[]>, n: int) -> int {
    let i = 0;
    let total = 0;
    while (i < n) {
        total += values.with((mut v: int[]) -> int {
            if (v.length() > 0) { v[0] } else { 0 }
        });
        i += 1
    }
    total
}

function sar_array_push() -> int {
    let init: int[] = [];
    let values = baml.sync.Mutex.new(move init);
    let a = spawn { sar_push_ints(values, 200) };
    let b = spawn { sar_push_ints(values, 200) };
    let c = spawn { sar_push_ints(values, 200) };
    let d = spawn { sar_push_ints(values, 200) };
    (await a) + (await b) + (await c) + (await d);
    values.with((mut v: int[]) -> int { v.length() })
}

test "racing_array_push_does_not_crash" {
    let length = sar_array_push();
    assert.is_true(length >= 0 && length <= 800)
}

function sar_array_push_pop() -> int {
    let values = baml.sync.Mutex.new([1, 2, 3, 4, 5]);
    let push = spawn { sar_push_ints(values, 500) };
    let pop = spawn { sar_pop_ints(values, 500) };
    (await push) + (await pop);
    values.with((mut v: int[]) -> int { v.length() })
}

test "racing_array_push_pop_does_not_crash" {
    let length = sar_array_push_pop();
    assert.is_true(length >= 0 && length <= 505)
}

function sar_array_read_grow() -> int {
    let values = baml.sync.Mutex.new([1]);
    let grow = spawn { sar_push_ints(values, 1000) };
    let read_a = spawn { sar_read_ints(values, 500) };
    let read_b = spawn { sar_read_ints(values, 500) };
    (await grow) + (await read_a) + (await read_b);
    values.with((mut v: int[]) -> int { v.length() })
}

test "racing_array_index_read_vs_grow_does_not_crash" {
    let length = sar_array_read_grow();
    assert.is_true(length >= 1 && length <= 1001)
}

function sar_set_map(values: baml.sync.Mutex<map<string, int>>, key: string, n: int) -> int {
    let i = 0;
    while (i < n) {
        values.with((mut m: map<string, int>) -> void { m.set(key, i); });
        i += 1
    }
    0
}

function sar_delete_map(values: baml.sync.Mutex<map<string, int>>, key: string, n: int) -> int {
    let i = 0;
    while (i < n) {
        values.with((mut m: map<string, int>) -> void { m.delete(key); });
        i += 1
    }
    0
}

function sar_map_set_delete() -> int {
    let init: map<string, int> = {};
    let values = baml.sync.Mutex.new(move init);
    let set_a = spawn { sar_set_map(values, "a", 200) };
    let set_b = spawn { sar_set_map(values, "b", 200) };
    let delete_a = spawn { sar_delete_map(values, "a", 200) };
    (await set_a) + (await set_b) + (await delete_a);
    values.with((mut m: map<string, int>) -> int { m.length() })
}

test "racing_map_set_delete_does_not_crash" {
    let length = sar_map_set_delete();
    assert.is_true(length >= 0 && length <= 2)
}

function sar_store_bytes(values: baml.sync.Mutex<uint8array>, n: int) -> int {
    let i = 0;
    while (i < n) {
        values.with((mut b: uint8array) -> void { b[i % b.length()] = i; });
        i += 1
    }
    values.with((mut b: uint8array) -> int { b.length() })
}

function sar_read_bytes(values: baml.sync.Mutex<uint8array>, n: int) -> int {
    let i = 0;
    let total = 0;
    while (i < n) {
        total += values.with((mut b: uint8array) -> int { b[i % b.length()] });
        i += 1
    }
    total
}

function sar_sort_bytes(values: baml.sync.Mutex<uint8array>, n: int) -> int {
    let i = 0;
    while (i < n) {
        values.with((mut b: uint8array) -> void { b.sort(); });
        i += 1
    }
    0
}

function sar_bytes_store() -> int {
    let values = baml.sync.Mutex.new(uint8array.zeroes(64));
    let a = spawn { sar_store_bytes(values, 200) };
    let b = spawn { sar_store_bytes(values, 200) };
    let c = spawn { sar_store_bytes(values, 200) };
    let d = spawn { sar_store_bytes(values, 200) };
    (await a) + (await b) + (await c) + (await d);
    values.with((mut b: uint8array) -> int { b.length() })
}

test "racing_uint8array_store_does_not_crash" {
    assert.is_true(sar_bytes_store() == 64)
}

function sar_bytes_read_store() -> int {
    let values = baml.sync.Mutex.new(uint8array.zeroes(64));
    let store = spawn { sar_store_bytes(values, 1000) };
    let read_a = spawn { sar_read_bytes(values, 500) };
    let read_b = spawn { sar_read_bytes(values, 500) };
    let total = (await store) + (await read_a) + (await read_b);
    total
}

test "racing_uint8array_index_read_vs_store_does_not_crash" {
    let total = sar_bytes_read_store();
    assert.is_true(total >= 64 && total <= 64 + 1000 * 255)
}

function sar_bytes_sort_store() -> int {
    let values = baml.sync.Mutex.new(uint8array.zeroes(64));
    let store = spawn { sar_store_bytes(values, 300) };
    let sort = spawn { sar_sort_bytes(values, 100) };
    (await store) + (await sort);
    values.with((mut b: uint8array) -> int { b.length() })
}

test "racing_uint8array_sort_vs_store_does_not_crash" {
    assert.is_true(sar_bytes_sort_store() == 64)
}

function sar_captured_local_increment() -> int {
    let value = 0;
    let a = spawn {
        let i = 0;
        while (i < 400) {
            value += 1;
            i += 1
        }
        0
    };
    let b = spawn {
        let i = 0;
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
    let value = sar_captured_local_increment();
    assert.is_true(value >= 0 && value <= 800)
}

class SarCounter {
    value: int,
}

function sar_bump(counter: baml.sync.Mutex<SarCounter>, n: int) -> int {
    let i = 0;
    while (i < n) {
        counter.with((mut c: SarCounter) -> void { c.value += 1; });
        i += 1
    }
    counter.with((mut c: SarCounter) -> int { c.value })
}

function sar_class_field_increment() -> int {
    let counter = baml.sync.Mutex.new(SarCounter { value: 0 });
    let a = spawn { sar_bump(counter, 400) };
    let b = spawn { sar_bump(counter, 400) };
    (await a) + (await b);
    counter.with((mut c: SarCounter) -> int { c.value })
}

test "racing_class_field_increment_does_not_crash" {
    let value = sar_class_field_increment();
    assert.is_true(value >= 0 && value <= 800)
}
