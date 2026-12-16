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

function below(levels: int) -> int {
    if (levels == 0) {
        return use_stack(100);
    }
    below(levels - 1)
}

testset "the stack" {
    test "has room for much more than a BAML task" {
        assert.equal(use_stack(1000), 1000);
        let tasks = [1, 2, 3, 4].map((_) -> {
            spawn {
                use_stack(1000)
            }
        });
        for (let task in tasks) {
            assert.equal(await task, 1000);
        }
    }
    test "does not depend on how deep BAML is" {
        let task = spawn { below(1000) };
        assert.equal(await task, 100)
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
