// ownership: checked
//
// A scope whose tasks can never go on throws instead of waiting forever.

function wait_ms(ms: int) -> void {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
}

function count_up(count: baml.Mutex<int>) -> void {
    borrow mut n = count.lock();
    n += 1;
}

/// Waits until `count` tasks are here.
function meet(here: baml.Mutex<int>, count: int) -> void {
    count_up(here);
    while (here.lock() < count) {
        wait_ms(1);
    }
}

/// Takes `first`, waits until every one of `count` tasks has its first lock,
/// and then takes `second`.
function cross(
    first: baml.Mutex<int>,
    second: baml.Mutex<int>,
    here: baml.Mutex<int>,
    count: int,
) -> void {
    borrow mut a = first.lock();
    meet(here, count);
    borrow mut b = second.lock();
    a += 1;
    b += 1;
}

function times(text: string, part: string) -> int {
    text.split(part).length() - 1
}

function two_locks(a: baml.Mutex<int>, b: baml.Mutex<int>) -> string {
    own here = baml.Mutex.new(0);
    {
        scope {
            spawn { cross(a, b, here, 2) };
            spawn { cross(b, a, here, 2) };
        }
        "done"
    } catch_all (e) {
        own stuck: baml.panics.Stuck => stuck.message.clone(),
        _ => "another error",
    }
}

test "two tasks that take two locks in another order" {
    own a = baml.Mutex.new(0);
    own b = baml.Mutex.new(0);
    own why = two_locks(a, b);
    assert.equal(why.includes("waiting for a lock that is held by task "), true);
    assert.equal(why.includes(".cross"), true);
    assert.equal(times(why, "deadlock: task "), 1);
    assert.equal(why.includes(", which waits for a lock that is held by task "), true);
    // Both tasks are over, so both locks are open and nothing was added.
    assert.equal(a.lock() + b.lock(), 0);
}

function lock_and_await(key: baml.Mutex<int>) -> string {
    {
        scope {
            spawn {
                borrow mut mine = key.lock();
                scope {
                    own child = spawn { count_up(key); };
                    await child;
                }
                mine += 1;
            };
        }
        "done"
    } catch_all (e) {
        own stuck: baml.panics.Stuck => stuck.message.clone(),
        _ => "another error",
    }
}

test "a task awaits one that needs its lock" {
    own key = baml.Mutex.new(0);
    own why = lock_and_await(key);
    assert.equal(why.includes("awaits task "), true);
    assert.equal(why.includes("waits for a lock that is held by task "), true);
    assert.equal(times(why, "deadlock: task "), 1);
    assert.equal(key.lock(), 0);
}

test "only the innermost scope throws" {
    own a = baml.Mutex.new(0);
    own b = baml.Mutex.new(0);
    own log = baml.Mutex.new(["start"]);
    scope {
        spawn {
            own why = two_locks(a, b);
            log.lock().push(if (why.includes("deadlock")) { "stuck" } else { why });
        };
        spawn {
            wait_ms(20);
            log.lock().push("other");
        };
    }
    borrow log = log.lock();
    assert.equal(log.length(), 3);
    assert.equal(log.includes("stuck"), true);
    assert.equal(log.includes("other"), true);
}

test "the other tasks of a stuck scope are cancelled" {
    own a = baml.Mutex.new(0);
    own b = baml.Mutex.new(0);
    own here = baml.Mutex.new(0);
    own ended = baml.Mutex.new(0);
    own start = baml.time.Instant.now();
    own stuck = {
        scope {
            spawn {
                defer { count_up(ended); }
                wait_ms(60000);
            };
            spawn { cross(a, b, here, 2) };
            spawn { cross(b, a, here, 2) };
        }
        false
    } catch_all (e) {
        baml.panics.Stuck => true,
        _ => false,
    };
    assert.equal(stuck, true);
    assert.equal(ended.lock(), 1);
    assert.equal(start.elapsed().to_milliseconds().to_int() < 30000, true);
}

test "nobody is left who could send" {
    own inbox = baml.sync.Channel.bounded<int>(1);
    own stuck = {
        scope {
            own tx = inbox.sender();
            spawn |own tx| { tx.send(1); };
            own first = inbox.recv();
            own _ = first + inbox.recv();
        }
        "done"
    } catch_all (e) {
        own stuck: baml.panics.Stuck => stuck.message.clone(),
        _ => "another error",
    };
    assert.equal(stuck.includes("in baml.sync.Channel.recv"), true);
}

test "a message that comes late is not stuck" {
    own inbox = baml.sync.Channel.bounded<int>(1);
    own got = 0;
    scope {
        own tx = inbox.sender();
        spawn |own tx| {
            wait_ms(150);
            tx.send(7);
        };
        got = inbox.recv();
    }
    assert.equal(got, 7);
}

test "a lock that opens late is not stuck" {
    own key = baml.Mutex.new(0);
    scope {
        for (own i in [1, 2, 3]) {
            spawn {
                borrow mut k = key.lock();
                wait_ms(50);
                k += i;
            };
        }
    }
    assert.equal(key.lock(), 6);
}

test "a defer that is stuck" {
    own a = baml.Mutex.new(0);
    own b = baml.Mutex.new(0);
    own here = baml.Mutex.new(0);
    own ended = baml.Mutex.new(0);
    own stuck = {
        scope {
            spawn {
                defer { count_up(ended); }
                defer { cross(a, b, here, 2); }
            };
            spawn {
                defer { count_up(ended); }
                defer { cross(b, a, here, 2); }
            };
        }
        false
    } catch_all (e) {
        baml.panics.Stuck => true,
        _ => false,
    };
    assert.equal(stuck, true);
    assert.equal(ended.lock(), 2);
    assert.equal(a.lock() + b.lock() < 4, true);
}

function cross_all(
    first: baml.Mutex<int>,
    then: baml.Mutex<int>[],
    here: baml.Mutex<int>,
) -> void {
    borrow mut a = first.lock();
    meet(here, 4);
    scope {
        for (borrow next in then) {
            own next = next.clone();
            spawn |own next| { count_up(next); };
        }
    }
    a += 1;
}

test "two deadlocks are both named" {
    own p = baml.Mutex.new(0);
    own q = baml.Mutex.new(0);
    own r = baml.Mutex.new(0);
    own s = baml.Mutex.new(0);
    own here = baml.Mutex.new(0);
    own why = {
        scope {
            spawn { cross_all(p, [q.clone(), r.clone()], here) };
            spawn { cross_all(q, [s.clone()], here) };
            spawn { cross_all(r, [s.clone()], here) };
            spawn { cross_all(s, [p.clone()], here) };
        }
        "done"
    } catch_all (e) {
        own stuck: baml.panics.Stuck => stuck.message.clone(),
        _ => "another error",
    };
    assert.equal(times(why, "deadlock: task "), 2);
    assert.equal(why.includes(", which ends a `scope` with task "), true);
}

test "a lock that all_settled waits for" {
    own key = baml.Mutex.new(0);
    own why = {
        borrow mut mine = key.lock();
        scope {
            own child = spawn { count_up(key) };
            own _ = await baml.future.all_settled([own child]);
        }
        mine += 1;
        "done"
    } catch_all (e) {
        own stuck: baml.panics.Stuck => stuck.message.clone(),
        _ => "another error",
    };
    assert.equal(why.includes("waits for a lock that is held by task "), true);
    assert.equal(key.lock(), 0);
}

test "a semaphore that nobody gives back" {
    own slots = baml.sync.Semaphore.new(1);
    own stuck = {
        slots.with(() -> int { slots.with(() -> int { 1 }) })
    } catch_all (e) {
        baml.panics.Stuck => 2,
        _ => 3,
    };
    assert.equal(stuck, 2);
    assert.equal(slots.with(() -> int { 4 }), 4);
}

test "a task that never gets a slot to start" {
    own slots = baml.sync.Semaphore.new(1);
    own stuck = {
        scope {
            spawn with slots {
                scope {
                    own inner = spawn with slots { 1 };
                    own _ = await inner;
                }
            };
        }
        false
    } catch_all (e) {
        baml.panics.Stuck => true,
        _ => false,
    };
    assert.equal(stuck, true);
}

/// Says in `log` whether it got the lock of `key`.
function try_lock(key: baml.Mutex<int>, log: baml.Mutex<string[]>) -> void {
    wait_ms(10);
    own how = {
        count_up(key);
        "went on"
    } catch_all (e) {
        baml.panics.Stuck => "stuck",
        _ => "another error",
    };
    log.lock().push(how);
}

test "a task of an outer scope goes on after an inner one threw" {
    own a = baml.Mutex.new(0);
    own b = baml.Mutex.new(0);
    own log = baml.Mutex.new(["start"]);
    scope {
        spawn { try_lock(a, log) };
        own why = two_locks(a, b);
        log.lock().push(if (why.includes("deadlock")) { "inner" } else { why });
    }
    assert.equal(log.lock().join(", "), "start, inner, went on");
}

test "a deadlock waits for the body of its scope" {
    own a = baml.Mutex.new(0);
    own b = baml.Mutex.new(0);
    own log = baml.Mutex.new(["start"]);
    scope {
        spawn { try_lock(a, log) };
        spawn { own _ = two_locks(a, b); };
        wait_ms(200);
    }
    assert.equal(log.lock().join(", "), "start, went on");
}

test "a time limit ends the wait for a lock" {
    own key = baml.Mutex.new(0);
    own how = {
        borrow mut mine = key.lock();
        baml.future.with_timeout(
            baml.time.Duration.from_milliseconds(50),
            () -> void { count_up(key) },
        );
        mine += 1;
        "done"
    } catch (e) {
        baml.errors.Timeout => "timeout",
    };
    assert.equal(how, "timeout");
}

test "a token ends the wait for a lock" {
    own key = baml.Mutex.new(0);
    own token = baml.spawn.CancelToken.new();
    {
        borrow mut mine = key.lock();
        scope {
            spawn with token { count_up(key) };
            spawn {
                wait_ms(50);
                token.cancel();
            };
        }
        mine += 1;
    }
    assert.equal(key.lock(), 1);
}

test "collecting a result that only comes late" {
    own a = baml.Mutex.new(0);
    own b = baml.Mutex.new(0);
    own how = {
        scope {
            own late = spawn {
                wait_ms(10);
                count_up(a);
                7
            };
            spawn { own _ = two_locks(a, b); };
            own all = baml.future.all([own late]);
            wait_ms(200);
            own results = await all;
            results[0].to_string()
        }
    } catch_all (e) {
        baml.panics.Stuck => "stuck",
        _ => "another error",
    };
    assert.equal(how, "7");
}
