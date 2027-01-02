// Tests for spawn body throws → `await` re-throws.
//
// Converted from crates/baml_tests/tests/spawn_throws.rs.
//
// `await_uncaught_bubbles_to_host`: the Rust test asserts on the host-level
// EngineError debug string (class name + message field). In BAML we cannot
// observe the host error object, but we can faithfully verify the substance:
// that `baml.errors.Io { message: "boom" }` propagates through the await
// and is catchable with the correct fields. The catch-arm assertion replaces
// the Rust `format!("{err:?}").contains(...)` checks.
//
// `await_rethrows_caught_by_user_catch`: direct value test → convertible.

function boom_io() -> int throws baml.errors.Io {
    throw baml.errors.Io { message: "boom" }
}

// The Rust test asserts on the host-level EngineError debug string, which we
// cannot observe in BAML. We verify the substance instead: that the error
// propagates through the await and the message field is intact. Because `await f`
// returns `int` on success and the catch arm returns `string`, we catch from
// the test block directly (avoids the mixed-type branch problem).
function await_uncaught_spawns_io_fn() -> int throws baml.errors.Io {
    scope {
        own f = spawn { boom_io() };
        await f
    }
}

test "await_uncaught_bubbles_to_host" {
    assert.equal(await_uncaught_spawns_io_fn() catch (e) { baml.errors.Io => e.message.clone() }, "boom")
}

function boom_io_x() -> int throws baml.errors.Io {
    throw baml.errors.Io { message: "x" }
}

function await_rethrows_caught_by_user_catch_fn() -> int {
    scope {
        own f = spawn { boom_io_x() };
        (await f) catch (e) { baml.errors.Io => 99 }
    }
}

test "await_rethrows_caught_by_user_catch" {
    assert.equal(await_rethrows_caught_by_user_catch_fn(), 99)
}

// B-612 regression lock: an erroring child whose error IS observed (awaited and
// caught) must NOT be re-surfaced by the end-of-run drain. The `sleep` lets the
// child throw and enqueue its error on the parent's fire-and-forget queue BEFORE
// the await, so the await path consumes the deferred error; the drain that runs
// when this function's root completes must then find nothing (the stash entry is
// gone) and return the caught value cleanly rather than double-surfacing.
function caught_after_sleep_not_double_surfaced_fn() -> int {
    scope {
        own f = spawn { boom_io_x() };
        baml.sys.sleep(baml.time.Duration.from_milliseconds(30n));
        (await f) catch (e) { baml.errors.Io => 99 }
    }
}

test "caught_after_sleep_not_double_surfaced" {
    assert.equal(caught_after_sleep_not_double_surfaced_fn(), 99)
}

// B-650: a *racing* erroring child that IS observed (awaited + caught) with NO
// sleep must still not double-surface. Without the sleep the child has not run
// when the `await` lands, so the await itself drives the child (via
// `future_ready`) and consumes its deferred error into the `catch`. The
// end-of-run wait then finds this future already settled (not `Pending`) and
// the drain finds the stash entry already gone — returning the caught value
// cleanly rather than re-surfacing an already-handled error.
function racing_caught_not_double_surfaced_fn() -> int {
    scope {
        own f = spawn { boom_io_x() };
        (await f) catch (e) { baml.errors.Io => 99 }
    }
}

test "racing_caught_not_double_surfaced" {
    assert.equal(racing_caught_not_double_surfaced_fn(), 99)
}

// B-650 negative guard: a *racing* never-awaited spawn (NO sleep) whose body
// SUCCEEDS must return cleanly. The end-of-run wait drives the still-outstanding
// child to completion before the root's drain; a child that completes settles
// `Fulfilled`, so the wait must not false-surface an error or corrupt the
// returned value. (Positive surfacing of a racing *throw* is a host-level exit-1
// EngineError that a `test` block cannot observe; it is covered by the Rust
// engine tests in crates/baml_tests/tests/spawn_semantics.rs.)
function racing_successful_spawn_returns_cleanly_fn() -> int {
    scope {
        own f = spawn { 42 };
        7
    }
}

test "racing_successful_spawn_returns_cleanly" {
    assert.equal(racing_successful_spawn_returns_cleanly_fn(), 7)
}

function caught_not_preempted_by_unrelated_await_fn() -> int {
    scope {
        own failing = spawn { boom_io_x() };
        own unrelated = spawn {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(50n));
            7
        };
        own _ = await unrelated;
        (await failing) catch (e) {
            baml.errors.Io => 99
        }
    }
}

test "caught_not_preempted_by_unrelated_await" {
    assert.equal(caught_not_preempted_by_unrelated_await_fn(), 99)
}

// B-405: an `await` of an unrelated future must not surface an error from a
// future this task still observes later — whether the future was returned
// across a call, kept in a container, rethrown to a caller, or handed to a
// combinator.
function boom_string() -> int throws string {
    throw "boom"
}

function slow_seven() -> int {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(50n));
    7
}

function pass_future(own f: baml.future.Future<int, string>) -> baml.future.Future<int, string> {
    f
}

function returned_future_not_preempted_fn() -> int {
    scope {
        own failing = pass_future(spawn { boom_string() });
        own unrelated = spawn { slow_seven() };
        own _ = await unrelated;
        (await failing) catch (e) { own e => 99 }
    }
}

test "returned_future_not_preempted_by_unrelated_await" {
    assert.equal(returned_future_not_preempted_fn(), 99)
}

function contained_future_not_preempted_fn() -> int {
    scope {
        own futures = [spawn { boom_string() }];
        own unrelated = spawn { slow_seven() };
        own _ = await unrelated;
        own first = futures.pop() ?? baml.sys.panic("missing future");
        (await first) catch (e) { own e => 99 }
    }
}

test "contained_future_not_preempted_by_unrelated_await" {
    assert.equal(contained_future_not_preempted_fn(), 99)
}

class RethrowProgress {
    mut passed_unrelated_await: bool
}

// Records that the unrelated `await` returned before `failing` is awaited, so an
// error delivered early at the unrelated `await` cannot pass for the rethrow.
function rethrow_after_unrelated_await(mut progress: RethrowProgress) -> int throws string {
    scope {
        own failing = spawn { boom_string() };
        own unrelated = spawn { slow_seven() };
        own _ = (await unrelated) catch (e) { baml.errors.Io => 0 };
        progress.passed_unrelated_await = true;
        await failing
    }
}

function rethrown_error_not_preempted_fn() -> int {
    own progress = RethrowProgress { passed_unrelated_await: false };
    own caught = rethrow_after_unrelated_await(mut progress) catch (e) { own e: string => 99 };
    if (progress.passed_unrelated_await) { caught } else { -1 }
}

test "rethrown_error_not_preempted_by_unrelated_await" {
    assert.equal(rethrown_error_not_preempted_fn(), 99)
}

// Throws only when asked to, so it shares `boom_string`'s future type.
function forty_two_unless(fail: bool) -> int throws string {
    if (fail) {
        throw "asked to fail"
    }
    42
}

function combinator_not_preempted_fn() -> int {
    scope {
        own futures = [spawn { boom_string() }, spawn { forty_two_unless(false) }];
        own unrelated = spawn { slow_seven() };
        own _ = await unrelated;
        await baml.future.any(own futures) catch (e) { own e => -1 }
    }
}

test "combinator_observation_not_preempted_by_unrelated_await" {
    assert.equal(combinator_not_preempted_fn(), 42)
}

// A child's error that a sibling task awaits and handles belongs to that
// sibling: it must not also resurface at the spawner's `await` of the sibling.
function handled_child_error_fn() -> int {
    scope {
        own f = spawn { boom_string() };
        own g = spawn |own f| { (await f) catch (e) { own e => 7 } };
        (await g) catch (e) { own e => -1 }
    }
}

test "handled_child_error_does_not_resurface_at_spawner" {
    assert.equal(handled_child_error_fn(), 7)
}

// When the sibling rethrows, the spawner sees the error exactly once, through
// the sibling's future.
function rethrown_child_error_fn() -> int {
    scope {
        own f = spawn { boom_string() };
        own g = spawn |own f| { (await f) catch (e) { own e => throw e } };
        (await g) catch (e) { own e => 9 }
    }
}

test "rethrown_child_error_arrives_via_consumer" {
    assert.equal(rethrown_child_error_fn(), 9)
}

// The child throws while its consumer is already parked on it, so the error is
// observed through the wake-up rather than an already-settled future.
function boom_string_slowly() -> int throws string {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(50n));
    throw "boom"
}

function handled_slow_child_error_fn() -> int {
    scope {
        own f = spawn { boom_string_slowly() };
        own g = spawn |own f| { (await f) catch (e) { own e => 7 } };
        (await g) catch (e) { own e => -1 }
    }
}

test "handled_slow_child_error_does_not_resurface" {
    assert.equal(handled_slow_child_error_fn(), 7)
}
