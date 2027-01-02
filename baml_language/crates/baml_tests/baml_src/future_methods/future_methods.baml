// Tests for native methods on `baml.future.Future` (BEP-034 Phase F).
//
// Converted from crates/baml_tests/tests/future_methods.rs. All 4 tests assert
// on deterministic future state / variant — no timing assertions — so all are
// convertible.
//
// Helper functions live at top level to avoid the test-block local-boxing VM
// bug. Results that are enum variants are asserted via `assert.equal`
// against the enum value; bool-array results use a local-bound expected.

// All accessors after a successful settle: is_settled / is_result are true;
// is_error / is_cancelled are false; cancel() returns false (the future is
// already terminal, no transition performed).
function methods_after_successful_settle() -> bool[] {
    scope {
        own f = spawn { 42 };
        while (!f.is_settled()) {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(1n));
        }
        own observed = [
            f.is_settled(),
            f.is_result(),
            f.is_error(),
            f.is_cancelled(),
            f.cancel(),
        ];
        own _ = await f;
        observed
    }
}

test "methods_after_successful_settle" {
    // Compare against literal directly: a test-block local-bound expected
    // compares unequal to a function result (VM bug).
    assert.equal(methods_after_successful_settle(), [true, true, false, false, false])
}

// Pending future (long sleep keeps the spawn body parked): state() returns
// Pending. B-650: the root now WAITS for outstanding spawns at end of run, so
// this 5s-sleep future can no longer be left orphaned — it would stall
// shutdown. Capture the Pending state, then cancel it so it settles promptly
// (a cancelled sleep is interrupted immediately, not run to term).
function methods_on_pending_future() -> baml.future.State {
    scope {
        own f = spawn { baml.sys.sleep(baml.time.Duration.from_milliseconds(5000n)); 42 };
        own _ = f.is_settled();
        own observed = f.state();
        own _ = f.cancel();
        own _ = (await f) catch (e) { baml.panics.Cancelled => 0 };
        observed
    }
}

test "methods_on_pending_future" {
    assert.equal(methods_on_pending_future(), baml.future.State.Pending)
}

// After f.cancel() on a pending future: the token fires, and the task settles
// the future Cancelled when it observes the token at its next checkpoint —
// here inside the sleep, since the task is cancelled only once it is running.
// Awaiting it observes that settlement.
class Running { set: bool }

function methods_after_cancel() -> baml.future.State {
    own running = baml.sync.Mutex.new(false);
    scope {
        own f = spawn {
            running.with((r) -> {
                r = true;
            });
            baml.sys.sleep(baml.time.Duration.from_milliseconds(5000n));
            42
        };
        while (true) {
            if (running.with((r) -> { r })) {
                break;
            }
            baml.sys.sleep(baml.time.Duration.from_milliseconds(1n));
        }
        own _ = f.cancel();
        while (!f.is_settled()) {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(1n));
        }
        own observed = f.state();
        own _ = (await f) catch (e) { baml.panics.Cancelled => 0 };
        observed
    }
}

test "methods_after_cancel" {
    assert.equal(methods_after_cancel(), baml.future.State.Cancelled)
}

// Helper that throws so we can spawn it and observe an errored future.
function fail_io() -> int throws baml.errors.Io {
    throw baml.errors.Io { message: "x" }
}

// After awaiting an errored future (catch swallows the throw): state() returns Error.
function methods_on_errored_future() -> baml.future.State {
    scope {
        own f = spawn { fail_io() };
        while (!f.is_settled()) {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(1n));
        }
        own observed = f.state();
        own _ = (await f) catch (e) { baml.errors.Io => 0 };
        observed
    }
}

test "methods_on_errored_future" {
    assert.equal(methods_on_errored_future(), baml.future.State.Error)
}
