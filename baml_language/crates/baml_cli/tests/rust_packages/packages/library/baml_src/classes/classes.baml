class Full {
    message: string,
}

rust class Counter {
    rust function start(at: int) -> Counter
    rust function next(self) -> int
    rust function plus(self, other: Counter) -> Counter
    rust function same(self) -> Counter
    //rust:allow_object_writes
    rust function write(self, into: int[]) -> null
    //rust:async
    rust function next_later(self, limit: int) -> int throws Full
}

class Holder {
    counter: Counter,
    others: Counter[],
}

rust function sum(counters: Counter[]) -> int

rust function pick(a: Counter, b: Counter?) -> Counter?

rust function hold(counter: Counter) -> Holder

rust function live_counters() -> int

testset "Rust classes" {
    test "keep their state" {
        own counter = Counter.start(5);
        assert.equal(counter.next(), 5);
        assert.equal(counter.next(), 6);
        assert.equal(counter.same().next(), 7);
        assert.equal(counter.next(), 8)
    }
    test "as arguments and results" {
        own a = Counter.start(1);
        own b = Counter.start(10);
        assert.equal(a.plus(b).next(), 11);
        assert.equal(pick(a, b)?.next(), 10);
        assert.equal(pick(a, null), null)
    }
    test "in lists and fields" {
        own a = Counter.start(1);
        assert.equal(sum([a, Counter.start(2), a]), 4);
        own holder = hold(a);
        assert.equal(holder.counter.next(), 1);
        assert.equal(holder.others[1].next(), 2);
        assert.equal(a.next(), 3)
    }
    test "in every kind of function" {
        own counter = Counter.start(1);
        own numbers: int[] = [];
        counter.write(numbers);
        assert.equal(numbers, [1]);
        assert.equal(
            counter.next_later(5) catch (e) {
                Full => -1,
            },
            2,
        );
        assert.equal(
            counter.next_later(2) catch (e) {
                Full => -1,
            },
            -1,
        )
    }
    test "methods and functions as values" {
        own counter = Counter.start(1);
        own next = counter.next;
        assert.equal(next() + next(), 3);
        assert.equal([4, 5].map(Counter.start).map((c) -> { c.next() }), [4, 5]);
        assert.equal([[counter], []].map(sum), [3, 0])
    }
    test "from many tasks" {
        own counter = Counter.start(0);
        own tasks = [1, 2, 3, 4].map((_) -> {
            spawn {
                for (own _ in [1, 2, 3, 4, 5]) {
                    counter.next();
                }
            }
        });
        for (own task in tasks) {
            await task;
        }
        assert.equal(counter.next(), 20)
    }
    test "are dropped when nothing refers to them" {
        for (own i = 0; i < 1000; i += 1) {
            Counter.start(i);
        }
        baml.sys.collect_garbage();
        // The other tests keep a few for as long as they run.
        assert.is_true(live_counters() < 100)
    }
}
