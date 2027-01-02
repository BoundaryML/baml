class Item {
    id: int,
}

// Uses that much of the stack at once.
rust function use_stack(kilobytes: int) -> int

// Its `Drop` waits for the lock that `make_items` holds.
rust class Entry {
    rust function add() -> Entry
}

//rust:allow_object_writes
rust function make_items(count: int) -> int

rust function entries() -> int

// Its `Drop` panics.
rust class Bomb {
    rust function make() -> Bomb
}

rust function panic_with_bomb() -> int

// Reads the map `times` times, and counts entries whose value is not the key.
rust function wrong_entries(numbers: map<int, string>, times: int) -> int

rust function keys(numbers: map<int, string>) -> int[]

function change(mut numbers: map<int, string>, times: int) -> void {
    for (let i = 0; i < times; i += 1) {
        for (let key in [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]) {
            numbers.set(key, `${key}`);
            numbers.delete(key - 3);
        }
        numbers.clear();
    }
}

function below(levels: int) -> int {
    if (levels == 0) {
        return use_stack(100);
    }
    below(levels - 1)
}

//rust:allow_object_writes
rust function make_zeros(count: int) -> int

testset "memory" {
    test "that cannot be had is a panic" {
        assert.equal(make_zeros(3), 3);
        let length = { make_zeros(1152921504606846976) } catch_all_panics (e) {
            _ => -1,
        };
        assert.equal(length, -1)
    }
}

testset "the stack" {
    test "has room for much more than a BAML task" {
        assert.equal(use_stack(1000), 1000);
        scope {
            let tasks: baml.future.Future<int, never>[] = [];
            for (let _ in [1, 2, 3, 4]) {
                tasks.push(spawn {
                    use_stack(1000)
                });
            }
            for (own task in tasks) {
                assert.equal(await task, 1000);
            }
        }
    }
    test "does not depend on how deep BAML is" {
        scope {
            let task = spawn { below(1000) };
            assert.equal(await task, 100)
        }
    }
}

testset "a map" {
    test "gives the keys it has now, in the order they were added" {
        let numbers: map<int, string> = { 3: "3", 1: "1", 2: "2" };
        numbers.delete(1);
        numbers.set(4, "4");
        numbers.set(1, "1");
        assert.equal(keys(numbers), [3, 2, 4, 1]);
        numbers.clear();
        assert.equal(keys(numbers), [])
    }
    test "can be read while other tasks change it" {
        let numbers = baml.sync.Mutex.new<map<int, string>>({});
        scope {
            let writers: baml.future.Future<void, never>[] = [];
            for (let _ in [1, 2]) {
                writers.push(spawn {
                    for (let i = 0; i < 300; i += 1) {
                        numbers.with((mut m) -> {
                            change(mut m, 10);
                        });
                    }
                });
            }
            let readers: baml.future.Future<int, never>[] = [];
            for (let _ in [1, 2]) {
                readers.push(spawn {
                    let wrong = 0;
                    for (let i = 0; i < 300; i += 1) {
                        wrong += numbers.with((m) -> {
                            wrong_entries(m, 100)
                        });
                    }
                    wrong
                });
            }
            for (own writer in writers) {
                await writer;
            }
            for (own reader in readers) {
                assert.equal(await reader, 0);
            }
        }
    }
}

testset "Drop" {
    test "can wait for a lock that another Rust function holds" {
        for (let _ in [1, 2, 3, 4, 5]) {
            Entry.add();
        }
        assert.equal(make_items(300000), 300000);
        baml.sys.collect_garbage();
        assert.equal(entries(), 0)
    }
    test "can panic" {
        Bomb.make();
        baml.sys.collect_garbage();
        let result = { panic_with_bomb() } catch_all_panics (e) {
            _ => -1,
        };
        assert.equal(result, -1)
    }
}
