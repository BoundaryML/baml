class Item {
    name: string,
}

class Rejected {
    reason: string,
}

//rust:async
rust function each(items: Item[], f: (Item) -> string throws Rejected) -> string[] throws Rejected

//rust:async
rust function retry(times: int, f: (int) -> int throws Rejected) -> string

//rust:async
rust function ignore_errors(f: () -> null throws unknown) -> bool

//rust:async
rust function pass_on(f: () -> int throws unknown) -> int throws unknown

//rust:async
rust function apply(f: (int, Item) -> int, count: int) -> int

//rust:async
rust function slow_square(x: int) -> int

//rust:async
rust function sleep_ms(ms: int) -> null

//rust:async
rust function done_in_10_ms(ms: int) -> bool

//rust:async
rust function sum_on_tokio(count: int) -> int

//rust:async
rust function forgets_tokio_spawn() -> null

//rust:async
rust function was_cancelled() -> bool

//rust:async
rust function add_all(into: Item[], count: int) -> null

testset "calling BAML from Rust" {
    test "with objects" {
        let items = [Item { name: "a" }, Item { name: "b" }];
        assert.equal(
            each(items, (item) -> { item.name + "!" }) catch (e) {
                Rejected => [],
            },
            ["a!", "b!"],
        )
    }
    test "an error goes through Rust to the caller" {
        let items = [Item { name: "a" }, Item { name: "bad" }, Item { name: "c" }];
        let seen = baml.sync.Mutex.new<string[]>([]);
        let reason = {
            each(items, (item) -> {
                seen.with((mut s) -> {
                    s.push(item.name);
                });
                if (item.name == "bad") {
                    throw Rejected { reason: "because" };
                }
                item.name
            })
            .length()
            .to_string()
        } catch (e) {
            borrow err: Rejected => err.reason,
        };
        assert.equal(reason, "because");
        assert.equal(seen.with((s) -> { s.clone() }), ["a", "bad"])
    }
    test "Rust handles the error" {
        assert.equal(
            retry(3, (i) -> {
                if (i < 2) {
                    throw Rejected {
                        reason: i.to_string(),
                    };
                }
                i * 10
            }),
            "0 1 =20",
        )
    }
    test "an error of any type" {
        assert.equal(
            ignore_errors(() -> {
                throw "text";
            }),
            false,
        );
        assert.equal(ignore_errors(() -> { null }), true);
        let caught = {
            pass_on(() -> {
                throw Rejected { reason: "same" };
            })
            .to_string()
        } catch (e) {
            borrow err: Rejected => err.reason,
            _ => "another error",
        };
        assert.equal(caught, "same")
    }
    test "a panic in BAML goes through Rust" {
        let text = { apply((i, item) -> { i / 0 }, 1).to_string() } catch_all_panics (e) {
            baml.panics.DivisionByZero => "division by zero",
            _ => "another error",
        };
        assert.equal(text, "division by zero")
    }
    test "Rust calls BAML, which calls Rust" {
        let nested = (i: int, item: Item) -> int {
            apply((j, _) -> { slow_square(j) }, i) + item.name.length()
        };
        // 0 + (0) + (0 + 1) + (0 + 1 + 4), and one letter for each call.
        assert.equal(apply(nested, 4), 10)
    }
}

testset "async work" {
    test "on another thread" {
        assert.equal(slow_square(12), 144)
    }
    test "many at once" {
        scope {
            let tasks: baml.future.Future<int, never>[] = [];
            for (let i in [1, 2, 3, 4, 5, 6, 7, 8]) {
                tasks.push(spawn {
                    slow_square(i)
                });
            }
            let sum = 0;
            for (own task in tasks) {
                sum += await task;
            }
            assert.equal(sum, 204)
        }
    }
    test "other tasks run while one waits" {
        let done = baml.sync.Mutex.new(false);
        scope {
            let slow = spawn {
                while (!done.with((d) -> { d })) {
                    sleep_ms(1);
                }
            };
            sleep_ms(1);
            done.with((mut d) -> {
                d = true;
            });
            await slow
        }
    }
    test "a time limit" {
        assert.equal(done_in_10_ms(0), true);
        assert.equal(done_in_10_ms(10000), false)
    }
    test "on Tokio" {
        assert.equal(sum_on_tokio(100), 4950)
    }
    test "a Tokio library outside Tokio" {
        let text = { forgets_tokio_spawn().to_string() } catch_all_panics (e) {
            borrow panic: baml.panics.UserPanic => panic.message,
            _ => "another error",
        };
        assert.equal(
            text,
            "a Tokio library was used outside Tokio. In a `//rust:async` function, wrap that code in `baml.tokio_spawn(async move { ... }).await`",
        )
    }
    test "two tasks change one list" {
        let items: Item[] = [];
        scope {
            let a = spawn { add_all(items, 200) };
            let b = spawn { add_all(items, 200) };
            await a;
            await b;
        }
        assert.is_true(items.length() >= 200);
        for (borrow item in items) {
            assert.is_true(item.name.starts_with("item"))
        }
    }
    test "is not cancelled" {
        assert.equal(was_cancelled(), false)
    }
}
