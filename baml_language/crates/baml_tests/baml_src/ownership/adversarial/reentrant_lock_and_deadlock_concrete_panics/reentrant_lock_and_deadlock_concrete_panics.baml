function run_case() -> string throws never {
    // 15a. Concrete `baml.panics.ReentrantLock` matched by type!
    own m = baml.sync.Mutex.new(1);
    own reentrant = {
        m.with((g1) -> {
            g1 += 1;
            m.with((g2) -> {
                g2 += 1;
            });
        });
        "no-panic"
    } catch_all_panics (e) {
        borrow _: baml.panics.ReentrantLock => "reentrant",
        _ => "other",
    };

    // 15b. Concrete `baml.panics.Deadlock` matched by type!
    own a = baml.sync.Mutex.new(10);
    own b = baml.sync.Mutex.new(20);
    own a_locked = baml.sync.Channel.new<int>();
    own b_locked = baml.sync.Channel.new<int>();
    own tx_a = a_locked.sender();
    own tx_b = b_locked.sender();
    own deadlock = {
        scope {
            spawn |own tx_a| {
                a.with((ga) -> |own tx_a| {
                    tx_a.send(1) catch (_) {
                        _ => {},
                    };
                    own _ = b_locked.recv() catch (_) {
                        _ => 0,
                    };
                    b.with((gb) -> |mut ga| {
                        ga += gb;
                    });
                });
            };
            spawn |own tx_b| {
                b.with((gb) -> |own tx_b| {
                    tx_b.send(1) catch (_) {
                        _ => {},
                    };
                    own _ = a_locked.recv() catch (_) {
                        _ => 0,
                    };
                    a.with((ga) -> |mut gb| {
                        gb += ga;
                    });
                });
            };
        }
        "no-deadlock"
    } catch_all_panics (e) {
        borrow _: baml.panics.Deadlock => "deadlock",
        _ => "other",
    };

    `${reentrant}|${deadlock}`
}

test "reentrant_lock_and_deadlock_concrete_panics" {
    assert.equal(run_case(), "reentrant|deadlock")
}
