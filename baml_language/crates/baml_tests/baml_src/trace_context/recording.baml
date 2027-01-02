function context_leaf(fail: bool) -> int throws string {
    if (trace.current_context().metadata["phase"] != "entry") {
        throw "missing entry context";
    }
    (
        () -> {
            assert.equal(trace.current_context().metadata["phase"], "nested");
        }
    )($trace = trace.context(metadata = { "phase": "nested", "remove": null }));
    assert.equal(trace.current_context().metadata["phase"], "entry");
    if (fail) {
        throw "context failure";
    }
    7
}

function recording_options(capture: bool) -> trace.Options {
    trace
        .context(
            metadata = { "phase": "entry", "remove": "yes", "text": "quote=\" backslash=\\ newline=\n tab=\t" },
            distinct_id = "user-42",
        )
        .span(inputs = capture, output = capture, error = capture)
}

function context_record(capture: bool) -> int throws string {
    (
        () -> {
            own initial_metadata = trace.current_context().metadata;
            own options = recording_options(capture);
            scope {
                own child = spawn { context_leaf(false, $trace = options) };
                own value = context_leaf(false, $trace = options);
                if (trace.current_context().metadata != initial_metadata) {
                    throw "child context leaked";
                }
                value + (await child)
            }
        }
    )($trace = trace.context(metadata = { "root": "kept" }))
}

function context_failure() -> int throws string {
    (
        () -> {
            context_leaf(true, $trace = recording_options(false).reserve())
        }
    )($trace = trace.context(metadata = { "root": "kept" }))
}

function context_many() -> int throws string {
    (
        () -> {
            own options = recording_options(false);
            own sum = 0;
            own index = 0;
            while (index < 4096) {
                sum += context_leaf(false, $trace = options);
                index += 1;
            }
            sum
        }
    )($trace = trace.context(metadata = { "root": "kept" }))
}
