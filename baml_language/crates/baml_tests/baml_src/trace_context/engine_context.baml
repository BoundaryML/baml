function engine_context_check(expected: string?) -> bool {
    assert.equal(trace.current_context().distinct_id, expected);
    if (expected != null) {
        assert.equal(trace.current_context().metadata["owner"], expected);
    } else {
        assert.is_true(!trace.current_context().metadata.has("owner"));
        for (borrow key in trace.current_context().metadata.keys()) {
            assert.is_true(key.starts_with("baml.ctx."));
        }
    }
    scope {
        own child = spawn {
            assert.equal(trace.current_context().distinct_id, expected);
            (
                () -> {
                    assert.equal(trace.current_context().distinct_id, "nested");
                    assert.equal(trace.current_context().metadata["owner"], "nested");
                }
            )($trace = trace.context(distinct_id = "nested", metadata = { "owner": "nested" }));
            assert.equal(trace.current_context().distinct_id, expected);
            true
        };
        (
            () -> {
                assert.equal(trace.current_context().distinct_id, "override");
                assert.equal(trace.current_context().metadata["owner"], "override");
            }
        )($trace = trace.context(distinct_id = "override", metadata = { "owner": "override" }));
        assert.equal(trace.current_context().distinct_id, expected);
        await child
    }
}

test "engine context inheritance and override isolation" {
    assert.equal(
        engine_context_check("native", $trace = trace.context(distinct_id = "native", metadata = { "owner": "native" })),
        true,
    );
}
