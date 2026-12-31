// `CancelToken.cancel()` returns how many tokens it newly cancelled: one the
// first time, zero once the token is already cancelled.

function ctc_cancel_twice() -> int[] {
    own tok = baml.spawn.CancelToken.new();
    own first = tok.cancel();
    own second = tok.cancel();
    [first, second]
}

function ctc_composite_state() -> bool[] {
    own t1 = baml.spawn.CancelToken.new();
    own t2 = baml.spawn.CancelToken.new();
    own either = baml.spawn.CancelToken.any([t1, t2]);
    own _ = t2.cancel();
    [either.is_cancelled(), !t1.is_cancelled()]
}

test "cancel_returns_one_then_zero" {
    assert.equal(ctc_cancel_twice(), [1, 0])
}

test "cancelling_one_input_fires_the_composite_but_not_the_other_input" {
    assert.equal(ctc_composite_state(), [true, true])
}
