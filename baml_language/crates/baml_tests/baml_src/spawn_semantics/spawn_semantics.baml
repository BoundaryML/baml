// Tests for spawn/await semantic invariants beyond the basic round-trip.
//
// Converted from crates/baml_tests/tests/spawn_semantics.rs.
//
// `parent_throw_cancels_running_children` is NOT converted: it asserts on
// wall-clock timing (elapsed < 5s) to verify cascade-cancel fires promptly.
// A test block can only assert a deterministic value, not scheduling/timing.
// It remains in the Rust file.

function compute() -> int {
    42
}

function multiple_awaits_on_same_future_return_cached_value_fn() -> int {
    own f = spawn { compute() };
    own a = await f;
    own b = await f;
    own c = await f;
    a + b + c
}

test "multiple_awaits_on_same_future_return_cached_value" {
    assert.equal(multiple_awaits_on_same_future_return_cached_value_fn(), 126)
}

function leaf() -> int {
    1
}

function mid() -> int {
    own l = spawn { leaf() };
    (await l) + 10
}

function top() -> int {
    own m = spawn { mid() };
    (await m) + 100
}

function three_level_nested_spawn_sum_fn() -> int {
    own t = spawn { top() };
    await t
}

test "three_level_nested_spawn_sum" {
    assert.equal(three_level_nested_spawn_sum_fn(), 111)
}

function spawn_child() -> baml.future.Future<int, never> {
    spawn { 99 }
}

function function_can_return_future_typed_value_fn() -> int {
    own f = spawn_child();
    await f
}

test "function_can_return_future_typed_value" {
    assert.equal(function_can_return_future_typed_value_fn(), 99)
}

function never_awaited_successful_spawn_returns_cleanly_fn() -> string {
    own successful = spawn { 42 };
    baml.sys.sleep(baml.time.Duration.from_milliseconds(250));
    "done"
}

test "never_awaited_successful_spawn_returns_cleanly" {
    assert.equal(never_awaited_successful_spawn_returns_cleanly_fn(), "done")
}
