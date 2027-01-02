// Concurrent container-mutation regressions. Exact results are intentionally
// nondeterministic; the contract is that no VM/container corruption occurs and
// the surviving length/value stays within the operation's mathematical bound.

function sar_push_ints(values: baml.sync.Mutex<int[]>, n: int) -> int {
    own i = 0;
    while (i < n) {
        values.with((g) -> {
            g.push(i);
        });
        i += 1
    }
    values.with((g) -> {
    g.length()
    })
}

function sar_pop_ints(values: baml.sync.Mutex<int[]>, n: int) -> int {
    own i = 0;
    while (i < n) {
        values.with((g) -> {
            g.pop();
        });
        i += 1
    }
    0
}

function sar_read_ints(values: baml.sync.Mutex<int[]>, n: int) -> int {
    own i = 0;
    own total = 0;
    while (i < n) {
        values.with((g) -> {
            if (g.length() > 0) {
                total += g[0]
            }
        });
        i += 1
    }
    total
}

function sar_array_push() -> int {
    own values = baml.sync.Mutex.new<int[]>([]);
    scope {
        own a = spawn { sar_push_ints(values, 200) };
        own b = spawn { sar_push_ints(values, 200) };
        own c = spawn { sar_push_ints(values, 200) };
        own d = spawn { sar_push_ints(values, 200) };
        (await a) + (await b) + (await c) + (await d);
    }
    values.with((g) -> {
    g.length()
    })
}

test "racing_array_push_does_not_crash" {
    own length = sar_array_push();
    assert.is_true(length >= 0 && length <= 800)
}

function sar_array_push_pop() -> int {
    own values = baml.sync.Mutex.new([1, 2, 3, 4, 5]);
    scope {
        own push = spawn { sar_push_ints(values, 500) };
        own pop = spawn { sar_pop_ints(values, 500) };
        (await push) + (await pop);
    }
    values.with((g) -> {
    g.length()
    })
}

test "racing_array_push_pop_does_not_crash" {
    own length = sar_array_push_pop();
    assert.is_true(length >= 0 && length <= 505)
}

function sar_array_read_grow() -> int {
    own values = baml.sync.Mutex.new([1]);
    scope {
        own grow = spawn { sar_push_ints(values, 1000) };
        own read_a = spawn { sar_read_ints(values, 500) };
        own read_b = spawn { sar_read_ints(values, 500) };
        (await grow) + (await read_a) + (await read_b);
    }
    values.with((g) -> {
    g.length()
    })
}

test "racing_array_index_read_vs_grow_does_not_crash" {
    own length = sar_array_read_grow();
    assert.is_true(length >= 1 && length <= 1001)
}

function sar_set_map(values: baml.sync.Mutex<map<string, int>>, key: string, n: int) -> int {
    own i = 0;
    while (i < n) {
        values.with((g) -> {
            g.set(key, i);
        });
        i += 1
    }
    0
}

function sar_delete_map(values: baml.sync.Mutex<map<string, int>>, key: string, n: int) -> int {
    own i = 0;
    while (i < n) {
        values.with((g) -> {
            g.delete(key);
        });
        i += 1
    }
    0
}

function sar_map_set_delete() -> int {
    own values = baml.sync.Mutex.new<map<string, int>>({});
    scope {
        own set_a = spawn { sar_set_map(values, "a", 200) };
        own set_b = spawn { sar_set_map(values, "b", 200) };
        own delete_a = spawn { sar_delete_map(values, "a", 200) };
        (await set_a) + (await set_b) + (await delete_a);
    }
    values.with((g) -> {
    g.length()
    })
}

test "racing_map_set_delete_does_not_crash" {
    own length = sar_map_set_delete();
    assert.is_true(length >= 0 && length <= 2)
}

function sar_store_bytes(values: baml.sync.Mutex<uint8array>, n: int) -> int {
    own i = 0;
    while (i < n) {
        values.with((g) -> {
            g[i % g.length()] = i;
        });
        i += 1
    }
    values.with((g) -> {
    g.length()
    })
}

function sar_read_bytes(values: baml.sync.Mutex<uint8array>, n: int) -> int {
    own i = 0;
    own total = 0;
    while (i < n) {
        values.with((g) -> {
            total += g[i % g.length()];
        });
        i += 1
    }
    total
}

function sar_sort_bytes(values: baml.sync.Mutex<uint8array>, n: int) -> int {
    own i = 0;
    while (i < n) {
        values.with((g) -> {
            g.sort();
        });
        i += 1
    }
    0
}

function sar_bytes_store() -> int {
    own values = baml.sync.Mutex.new(uint8array.zeroes(64));
    scope {
        own a = spawn { sar_store_bytes(values, 200) };
        own b = spawn { sar_store_bytes(values, 200) };
        own c = spawn { sar_store_bytes(values, 200) };
        own d = spawn { sar_store_bytes(values, 200) };
        (await a) + (await b) + (await c) + (await d);
    }
    values.with((g) -> {
    g.length()
    })
}

test "racing_uint8array_store_does_not_crash" {
    assert.is_true(sar_bytes_store() == 64)
}

function sar_bytes_read_store() -> int {
    own values = baml.sync.Mutex.new(uint8array.zeroes(64));
    scope {
        own store = spawn { sar_store_bytes(values, 1000) };
        own read_a = spawn { sar_read_bytes(values, 500) };
        own read_b = spawn { sar_read_bytes(values, 500) };
        (await store) + (await read_a) + (await read_b)
    }
}

test "racing_uint8array_index_read_vs_store_does_not_crash" {
    own total = sar_bytes_read_store();
    assert.is_true(total >= 64 && total <= 64 + 1000 * 255)
}

function sar_bytes_sort_store() -> int {
    own values = baml.sync.Mutex.new(uint8array.zeroes(64));
    scope {
        own store = spawn { sar_store_bytes(values, 300) };
        own sort = spawn { sar_sort_bytes(values, 100) };
        (await store) + (await sort);
    }
    values.with((g) -> {
    g.length()
    })
}

test "racing_uint8array_sort_vs_store_does_not_crash" {
    assert.is_true(sar_bytes_sort_store() == 64)
}

function sar_captured_local_increment() -> int {
    own value = baml.sync.Mutex.new(0);
    scope {
        own a = spawn {
            own i = 0;
            while (i < 400) {
                value.with((g) -> {
                    g += 1;
                });
                i += 1
            }
            0
        };
        own b = spawn {
            own i = 0;
            while (i < 400) {
                value.with((g) -> {
                    g += 1;
                });
                i += 1
            }
            0
        };
        (await a) + (await b);
    }
    value.with((g) -> {
    g
    })
}

test "racing_captured_local_increment_does_not_crash" {
    own value = sar_captured_local_increment();
    assert.is_true(value >= 0 && value <= 800)
}

class SarCounter {
    mut value: int,
}

function sar_bump(counter: baml.sync.Mutex<SarCounter>, n: int) -> int {
    own i = 0;
    while (i < n) {
        counter.with((g) -> {
            g.value += 1;
        });
        i += 1
    }
    counter.with((g) -> {
    g.value
    })
}

function sar_class_field_increment() -> int {
    own counter = baml.sync.Mutex.new(SarCounter { value: 0 });
    scope {
        own a = spawn { sar_bump(counter, 400) };
        own b = spawn { sar_bump(counter, 400) };
        (await a) + (await b);
    }
    counter.with((g) -> {
    g.value
    })
}

test "racing_class_field_increment_does_not_crash" {
    own value = sar_class_field_increment();
    assert.is_true(value >= 0 && value <= 800)
}
