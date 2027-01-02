class OffCounts {
    mut hooks: int,
    mut defaults: int,
    mut bodies: int,
}

function off_default(mut counts: OffCounts) -> int {
    counts.defaults += 1;
    17
}

function off_hook(
    mut counts: OffCounts,
    value: int,
    settings: trace.Settings,
) -> trace.Options throws never {
    counts.hooks += 1;
    baml.sys.panic("telemetry-off engine executed a declared hook")
}

/// baml:$trace=off_hook
function off_target(mut counts: OffCounts, value: int = off_default(mut counts)) -> int {
    counts.bodies += 1;
    value
}

function off_generic_hook<T>(
    mut counts: OffCounts,
    value: T,
    settings: trace.Settings,
) -> trace.Options throws never {
    counts.hooks += 1;
    baml.sys.panic("telemetry-off engine executed a generic hook")
}

/// baml:$trace=off_generic_hook
function off_generic<T>(mut counts: OffCounts, own value: T) -> T {
    counts.bodies += 1;
    value
}

class OffReceiver {
    mut counts: OffCounts,
    /// baml:$trace=off_method_hook
    function run(mut self, value: int) -> int {
        self.counts.bodies += 1;
        value
    }
}

function off_method_hook(
    mut receiver: OffReceiver,
    value: int,
    settings: trace.Settings,
) -> trace.Options throws never {
    receiver.counts.hooks += 1;
    baml.sys.panic("telemetry-off engine executed a receiver hook")
}

function off_main() -> int {
    own counts = OffCounts { hooks: 0, defaults: 0, bodies: 0 };
    assert.equal(off_target(mut counts), 17);
    own callback = off_target;
    assert.equal(callback(mut counts, value = 18), 18);
    own receiver = OffReceiver { counts: own counts };
    borrow mut bound = receiver.run;
    assert.equal(bound(19), 19);
    assert.equal(off_generic(mut receiver.counts, "value"), "value");
    scope {
        own child = spawn |mut receiver| { off_target(mut receiver.counts, value = 20) };
        assert.equal(await child, 20);
    };
    assert.equal(off_builtin(mut receiver.counts), 21);
    assert.equal(receiver.counts.hooks, 0);
    assert.equal(receiver.counts.defaults, 1);
    assert.equal(receiver.counts.bodies, 6);
    42
}

/// baml:$trace=trace.empty_span
function off_builtin(mut counts: OffCounts) -> int {
    counts.bodies += 1;
    assert.equal(trace.current_span_id(), null);
    21
}

test "disabled telemetry skips declared hooks and preserves argument defaults" {
    assert.equal(off_main(), 42);
}
