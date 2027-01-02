// A task under several semaphores takes them together, so tasks naming the
// same semaphores in opposite orders never deadlock. A semaphore's `with`
// returns its body's value.

function ord_semaphore(capacity: int) -> baml.sync.Semaphore {
    baml.sync.Semaphore.new(capacity) catch (e) {
        baml.errors.InvalidArgument => baml.sys.panic("the capacity is positive"),
    }
}

function ord_opposite_orders() -> int {
    own s1 = ord_semaphore(1);
    own s2 = ord_semaphore(1);
    own values = scope {
        own tasks: baml.future.Future<int, never>[] = [];
        own j = 0;
        while (j < 8) {
            if (j % 2 == 0) {
                tasks.push(spawn with s1, s2 {
                    baml.sys.sleep(baml.time.Duration.from_milliseconds(2));
                    10
                });
            } else {
                tasks.push(spawn with s2, s1 {
                    baml.sys.sleep(baml.time.Duration.from_milliseconds(2));
                    20
                });
            }
            j += 1;
        }
        await baml.future.all(own tasks)
    };
    own total = 0;
    for (borrow v in values) {
        total += v;
    }
    total
}

function ord_with_value() -> int {
    ord_semaphore(2).with(() -> { 77 })
}

test "tasks_naming_two_semaphores_in_opposite_orders_all_finish" {
    assert.equal(ord_opposite_orders(), 120)
}

test "semaphore_with_returns_the_body_value" {
    assert.equal(ord_with_value(), 77)
}
