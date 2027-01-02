// Invocation identity tests run with BAML_TELEMETRY=medium.
test "defaults preserve automatic capture" {
    own settings = trace.options().inspect();
    assert.equal(settings.mode, null);
    assert.equal(settings.capture.inputs, null);
    assert.equal(settings.capture.output, null);
    assert.equal(settings.capture.error, null);
    assert.equal(
        trace.options(mode = trace.Mode.Hidden).inspect().mode,
        trace.Mode.Hidden,
    );
    assert.equal(trace.hidden().inspect().mode, trace.Mode.Hidden);
    assert.equal(trace.timing().inspect().mode, trace.Mode.Timing);
    assert.equal(trace.span().inspect().mode, trace.Mode.Span);
}

test "span defaults capture inputs outputs and errors" {
    own direct = trace.span().inspect();
    own chained = trace.options().span().inspect();
    assert.equal(direct.capture.inputs, true);
    assert.equal(direct.capture.output, true);
    assert.equal(direct.capture.error, true);
    assert.equal(chained.capture.inputs, true);
    assert.equal(chained.capture.output, true);
    assert.equal(chained.capture.error, true);
    assert.equal(trace.span(inputs = false).inspect().capture.inputs, false);
    assert.equal(trace.span(inputs = null).inspect().capture.inputs, null);
    assert.equal(
        trace
            .span(output = null, error = null)
            .inspect()
            .capture.output,
        null,
    );
    assert.equal(
        trace
            .span(output = null, error = null)
            .inspect()
            .capture.error,
        null,
    );
}

test "empty spans clear capture requests and preserve context" {
    own direct = trace.empty_span().inspect();
    own base = trace
        .context(metadata = { "key": "value" })
        .span(inputs = true);
    own empty = base.empty_span();
    own chained = empty.inspect();
    assert.equal(direct.mode, trace.Mode.Span);
    assert.equal(direct.capture.inputs, false);
    assert.equal(direct.capture.output, false);
    assert.equal(direct.capture.error, false);
    assert.equal(chained.mode, trace.Mode.Span);
    assert.equal(chained.capture.inputs, false);
    assert.equal(chained.capture.output, false);
    assert.equal(chained.capture.error, false);
    assert.equal(chained.context.metadata["key"], "value");
    assert.equal(base.inspect().capture.inputs, true);
    assert.equal(base.inspect().capture.output, true);
    assert.equal(base.inspect().capture.error, true);
    assert.equal(empty.reserve().inspect().capture.output, false);
}

test "builders are immutable and mode preserves capture" {
    own base = trace.span(inputs = false, output = true, error = null);
    own hidden = base.mode(trace.Mode.Hidden);
    own restored = hidden.mode(null);
    own replaced = base.span(error = true);
    base.mode(trace.Mode.Timing);
    assert.equal(base.inspect().mode, trace.Mode.Span);
    assert.equal(hidden.inspect().mode, trace.Mode.Hidden);
    assert.equal(restored.inspect().mode, null);
    assert.equal(restored.inspect().capture.inputs, false);
    assert.equal(restored.inspect().capture.output, true);
    assert.equal(restored.inspect().capture.error, null);
    assert.equal(replaced.inspect().capture.inputs, true);
    assert.equal(replaced.inspect().capture.output, true);
    assert.equal(replaced.inspect().capture.error, true);
    assert.equal(base.inspect().capture.error, null);
}

test "inspection snapshots are detached at every level" {
    own options = trace
        .context(metadata = { "k": "orig" })
        .span(inputs = true, output = false);
    own first = options.inspect();
    own second = options.inspect();
    own trace.Settings {
        context: own first_ctx,
    } = first;
    own trace.ContextOptions {
        metadata: own first_meta,
    } = first_ctx;
    first_meta["k"] = "mutated";
    assert.equal(second.mode, trace.Mode.Span);
    assert.equal(second.capture.inputs, true);
    assert.equal(second.capture.output, false);
    assert.equal(second.context.metadata["k"], "orig");
    assert.equal(options.inspect().capture.inputs, true);
    assert.equal(options.inspect().capture.output, false);
    assert.equal(options.inspect().context.metadata["k"], "orig");
}

test "reservation snapshots force span without changing options" {
    own options = trace
        .context(metadata = { "k": "orig" })
        .span(error = true)
        .mode(trace.Mode.Hidden);
    own reserved = options.reserve();
    own trace.Settings {
        context: own inspected_ctx,
    } = reserved.inspect();
    own trace.ContextOptions {
        metadata: own inspected_meta,
    } = inspected_ctx;
    inspected_meta["k"] = "mutated";
    assert.equal(options.inspect().mode, trace.Mode.Hidden);
    assert.equal(reserved.inspect().mode, trace.Mode.Span);
    assert.equal(reserved.inspect().capture.error, true);
    assert.equal(reserved.inspect().context.metadata["k"], "orig");
    own first = reserved.id();
    borrow alias = first;
    assert.equal(first == alias, true);
    assert.equal(first == reserved.id(), true);
    assert.equal(first != options.reserve().id(), true);
}

function own_id() -> trace.SpanId? {
    own first = trace.current_span_id();
    assert.equal(first == trace.current_span_id(), true);
    first
}

function non_span_children() -> bool {
    own parent = trace.current_span_id();
    assert.equal(parent != null, true);
    own hidden = own_id($trace = trace.hidden());
    own timing = own_id($trace = trace.timing());
    assert.equal(hidden, null);
    assert.equal(timing, null);
    assert.equal(parent == trace.current_span_id(), true);
    true
}

test "hidden and timing children never expose ancestor identity" {
    assert.equal(non_span_children($trace = trace.span()), true);
}

function check_reserved(reserved: trace.ReservedSpan) -> bool {
    own actual = own_id($trace = reserved);
    assert.equal(actual == reserved.id(), true);
    assert.equal(reserved.id() == reserved.id(), true);
    assert.equal(reserved.inspect().mode, trace.Mode.Span);
    true
}

test "reservations retain identity and inspection after attachment" {
    assert.equal(check_reserved(trace.span(output = true).reserve()), true);
    own shared = trace.span().reserve();
    own res = scope {
        own task = spawn { check_reserved(shared) };
        await task
    };
    assert.equal(res, true);
}

function reservation_reuse_fails() -> bool {
    own reserved = trace.span().reserve();
    borrow alias = reserved;
    own_id($trace = reserved);
    {
        own_id($trace = alias);
        false
    } catch_all_panics (error) {
        _ => true,
    }
}

test "reservation aliases cannot attach twice" {
    assert.equal(reservation_reuse_fails(), true);
}

function copied_reservation_reuse_fails() -> bool {
    own reserved = trace.span().reserve();
    borrow copied = reserved;
    own_id($trace = reserved);
    {
        own_id($trace = copied);
        false
    } catch_all_panics (error) {
        _ => true,
    }
}

test "deep copy cannot duplicate reservation attachment authority" {
    assert.equal(copied_reservation_reuse_fails(), true);
}

function reusable_options() -> bool {
    own options = trace.span();
    own first = own_id($trace = options);
    own second = own_id($trace = options);
    first != null && second != null && first != second
}

test "reusable options produce independent invocation identities" {
    assert.equal(reusable_options(), true);
}

function record_value(mut order: int[], value: int) -> int {
    order.push(value);
    value
}

function record_options(mut order: int[]) -> trace.Options {
    order.push(2);
    trace.span()
}

function sum(first: int, second: int) -> int {
    first + second
}

test "reserved arguments retain source evaluation order" {
    own order: int[] = [];
    assert.equal(
        sum(
            second = record_value(mut order, 1),
            $trace = record_options(mut order),
            first = record_value(mut order, 3),
        ),
        4,
    );
    assert.equal(order, [1, 2, 3]);
}

class Counter {
    value: int,

    function add(self, amount: int, expected: trace.SpanId) -> int {
        assert.equal(trace.current_span_id() == expected, true);
        self.value + amount
    }
}

test "attachments work on methods closures and nested calls" {
    own counter = Counter { value: 10 };
    own direct = trace.span().reserve();
    assert.equal(counter.add(3, direct.id(), $trace = direct), 13);
    borrow method = counter.add;
    own bound = trace.span().reserve();
    assert.equal(method(4, bound.id(), $trace = bound), 14);
    own closure = (value: int, expected: trace.SpanId) -> int {
        assert.equal(trace.current_span_id() == expected, true);
        value + 1
    };
    own closed = trace.span().reserve();
    assert.equal(closure(5, closed.id(), $trace = closed), 6);
    own nested = trace.span().reserve();
    assert.equal(
        sum(
            if (own_id($trace = trace.hidden()) == null) {
                1
            } else {
                0
            },
            closure(2, nested.id(), $trace = nested),
            $trace = trace.span(),
        ),
        4,
    );
}

function unsupported_native_does_not_leak(native: () -> trace.SpanId?) -> bool {
    own observed_before = own_id() != null;
    own rejected = {
        native($trace = trace.span());
        false
    } catch_all_panics (error) {
        _ => true,
    };
    assert.equal(own_id() != null, observed_before);
    rejected
}

test "native attachment rejection does not leak pending options" {
    own native = trace.current_span_id;
    assert.equal(unsupported_native_does_not_leak(native), true);
}
