// `any` happy path: all inputs succeed; the first success is returned.

function five() -> int {
    5
}

function six() -> int {
    6
}

function main() -> int {
    own fs = [spawn { five() }, spawn { six() }];
    await baml.future.any(fs) catch (e) {
        own e => -1
    }
}

test "any_all_success_returns_a_value" {
    own result = main();
    assert.is_true(result == 5 || result == 6)
}
