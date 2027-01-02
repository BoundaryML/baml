// Native identity and environment metadata are available before package
// initialization and inherited by effective contexts; option inspection still
// describes only the authored patch.
global initial_metadata = trace.current_context().metadata;
global initial_metadata_len = initial_metadata.length();
global native_baml_version = match (initial_metadata["baml.ctx.baml_version"]) {
    borrow value: string => value,
    _ => baml.sys.panic("missing native BAML version at package initialization"),
};

function expected_metadata(
    values: map<string, string | int | float | bool>,
) -> map<string, string | int | float | bool> {
    own expected: map<string, string | int | float | bool> = {};
    for (borrow key in initial_metadata.keys()) {
        expected[key] = initial_metadata[key];
    }
    for (borrow key in values.keys()) {
        expected[key] = values[key];
    }
    expected
}

function read() -> trace.Context {
    trace.current_context()
}

function fail() -> void throws string {
    assert.equal(trace.current_context().metadata["failed_child"], true);
    throw "failure";
}

test "context starts with the native language version and IIFEs restore it on return" {
    assert.equal(trace.context().inspect().context.metadata.length(), 0);
    assert.equal(
        trace.current_context().metadata.length(),
        initial_metadata_len,
    );
    (() -> {
        assert.equal(trace.current_context().distinct_id, "root");
        assert.equal(read().distinct_id, "root");
    })($trace = trace.context(distinct_id = "root"));
    assert.equal(trace.current_context().distinct_id, null);
}

test "nested scopes inherit without changing their parent" {
    (() -> {
        own child = read(
            $trace = trace.context(metadata = { "child": true, "remove": null }),
        );
        assert.equal(
            child.metadata,
            expected_metadata({ "parent": 1, "child": true }),
        );
        assert.equal(child.distinct_id, "parent");
        assert.equal(
            trace.current_context().metadata,
            expected_metadata({ "parent": 1, "remove": "yes" }),
        );
    })($trace = trace.context(
        metadata = { "parent": 1, "remove": "yes" },
        distinct_id = "parent",
    ));
    assert.equal(
        trace.current_context().metadata.length(),
        initial_metadata_len,
    );
}

test "builders own input maps and preserve context through mode and span changes" {
    own metadata: map<string, string | int | float | bool | null> = { "count": 1, "remove": null };
    own options = trace
        .context(metadata = metadata, distinct_id = "user")
        .context(metadata = { "flag": true })
        .mode(trace.Mode.Hidden)
        .span(inputs = false, output = false, error = false);
    metadata["count"] = 99;
    own result = (() -> { read($trace = options) })(
        $trace = trace.context(metadata = { "remove": "inherited", "ratio": 1.5 }),
    );
    assert.equal(result.distinct_id, "user");
    assert.equal(
        result.metadata,
        expected_metadata({ "count": 1, "flag": true, "ratio": 1.5 }),
    );
    assert.equal(options.inspect().context.metadata["count"], 1);
    assert.equal(options.inspect().context.metadata["remove"], null);
}

test "inspection is detached from both options and the current frame" {
    (() -> {
        own trace.Context {
            distinct_id,
            metadata,
        } = trace.current_context();
        metadata["live"] = 99;
        distinct_id = "not live";
        assert.equal(trace.current_context().metadata["live"], 1);
        assert.equal(trace.current_context().distinct_id, null);
        own options = trace.context(metadata = { "value": 1 });
        own trace.Settings { context } = options.inspect();
        own trace.ContextOptions {
            metadata: own opts_metadata,
        } = context;
        opts_metadata["value"] = 99;
        assert.equal(read($trace = options).metadata["value"], 1);
    })($trace = trace.context(metadata = { "live": 1 }));
}

test "reservations freeze patches but resolve ambient context when invoked" {
    own reserved = (() -> { trace.context(metadata = { "own": true }).reserve() })(
        $trace = trace.context(metadata = { "ambient": 1 }),
    );
    own result =
        (() -> { read($trace = reserved) })($trace = trace.context(metadata = { "ambient": 2 }));
    assert.equal(
        result.metadata,
        expected_metadata({ "ambient": 2, "own": true }),
    );
    assert.equal(reserved.inspect().context.metadata, { "own": true });
}

test "unwind restores the caller context across IIFEs" {
    (() -> {
        fail($trace = trace.context(metadata = { "failed_child": true })) catch (error) {
            _ => null,
        };
        assert.equal(
            trace.current_context().metadata,
            expected_metadata({ "parent": true }),
        );
        (() -> {
            throw "nested";
        })($trace = trace.context(metadata = { "nested": true })) catch (error) {
            _ => null,
        };
        assert.equal(
            trace.current_context().metadata,
            expected_metadata({ "parent": true }),
        );
    })($trace = trace.context(metadata = { "parent": true }));
    assert.equal(
        trace.current_context().metadata.length(),
        initial_metadata_len,
    );
}

test "closures and optional calls inherit isolated contexts" {
    (() -> {
        own closure = () -> { trace.current_context() };
        assert.equal(
            closure(
                $trace = trace.hidden().context(metadata = { "closure": true }),
            ).metadata,
            expected_metadata({ "parent": true, "closure": true }),
        );
        own maybe: (() -> trace.Context throws never)? = read;
        assert.equal(
            maybe?.($trace = trace.context(metadata = { "optional": true }))?.metadata,
            expected_metadata({ "parent": true, "optional": true }),
        );
        assert.equal(
            trace.current_context().metadata,
            expected_metadata({ "parent": true }),
        );
    })($trace = trace.context(metadata = { "parent": true }));
}

test "spawn retains launch context after its IIFE returns" {
    own ch = baml.sync.Channel.unbounded<trace.Context>();
    own tx = ch.sender();
    ((own tx: baml.sync.Sender<trace.Context>) -> {
        global_spawn |own tx| {
            tx.send(read($trace = trace.context(metadata = { "child": true })))
        }
    })(own tx, $trace = trace.context(metadata = { "version": 1 }));
    (() -> {
        own result = ch.recv();
        assert.equal(
            result.metadata,
            expected_metadata({ "version": 1, "child": true }),
        );
        assert.equal(
            trace.current_context().metadata,
            expected_metadata({ "version": 2 }),
        );
    })($trace = trace.context(metadata = { "version": 2 }));
    assert.equal(
        trace.current_context().metadata.length(),
        initial_metadata_len,
    );
}

test "null identity inherits and repeated patches replace or remove metadata keys" {
    (() -> {
        own options = trace.context(metadata = { "key": 2 }).context(metadata = {
            "key": null,
            "missing": null,
        });
        assert.equal(
            read($trace = options).metadata.length(),
            initial_metadata_len,
        );
        assert.equal(read($trace = options).distinct_id, "parent");
    })(
        $trace = trace.context(metadata = { "key": 1 }, distinct_id = "parent"),
    );
}

class TraceContextModifier {}

implement<T, E> baml.spawn.Modifier<T, E> for TraceContextModifier {
    function apply(self, own plan: baml.spawn.Plan<T, E>) -> baml.spawn.Plan<T, E> throws never {
        ((own plan: baml.spawn.Plan<T, E>) -> {
            assert.equal(trace.current_context().metadata["phase"], "modifier");
            plan
        })(
            own plan,
            $trace = trace.context(metadata = { "phase": "modifier" }),
        )
    }
}

test "spawn modifier calls do not leak their local context into the launched task" {
    (() -> {
        scope {
            own modifier = TraceContextModifier {};
            own child = spawn with modifier { trace.current_context() };
            assert.equal((await child).metadata["phase"], "parent");
            assert.equal(trace.current_context().metadata["phase"], "parent");
        }
    })($trace = trace.context(metadata = { "phase": "parent" }));
}

test "rooted spawns retain context even though their cancellation parent changes" {
    own ch = baml.sync.Channel.unbounded<trace.Context>();
    own tx = ch.sender();
    ((own tx: baml.sync.Sender<trace.Context>) -> {
        global_spawn |own tx| with baml.spawn.Root.new() {
            tx.send(trace.current_context())
        }
    })(own tx, $trace = trace.context(metadata = { "version": 1 }));
    (() -> {
        assert.equal(ch.recv().metadata["version"], 1);
        assert.equal(trace.current_context().metadata["version"], 2);
    })($trace = trace.context(metadata = { "version": 2 }));
}
