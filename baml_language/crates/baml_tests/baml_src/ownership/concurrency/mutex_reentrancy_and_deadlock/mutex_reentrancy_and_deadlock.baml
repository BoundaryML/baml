function run_case() -> string throws never {
    // 1. Re-entrant `Mutex.with()` in the same task throws and leaves mutex unlocked.
    own m = baml.sync.Mutex.new(1);
    own reentrant = {
        m.with((g1) -> {
            g1 += 1;
            m.with((g2) -> {
                g2 += 1;
            });
        });
        "no-err"
    } catch_all_panics (e) {
        _ => "reentrant-caught",
    };
    own after_reentrant = m.with((g) -> { g });

    // 2. Deterministic AB-BA deadlock between two tasks in a `scope` throws instead of hanging.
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
        _ => "deadlock-caught",
    };

    // Both mutexes must be unlocked cleanly after the deadlocked scope unwinds.
    own after_a = a.with((ga) -> { ga });
    own after_b = b.with((gb) -> { gb });

    reentrant
        + ":"
        + after_reentrant.to_string()
        + "|"
        + deadlock
        + ":"
        + after_a.to_string()
        + ","
        + after_b.to_string()
}

test "mutex reentrancy and deadlock" {
    assert.equal(run_case(), "reentrant-caught:2|deadlock-caught:10,20")
}
