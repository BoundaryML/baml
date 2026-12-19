from replay_harness import replay_server


@replay_server(recording_path="replay_extract_string")
def test_streaming_e2e_stream():
    from baml_sdk.ai.stream import Done
    from baml_sdk.lorem import stream_e2e_extract_stream_sync

    stream = stream_e2e_extract_stream_sync("ignored-by-replay-server")
    results = 0
    while True:
        v = stream.next_sync()
        if isinstance(v, Done):
            break
        results += 1
        assert isinstance(v, str)
        assert results < 10_000, "stream.next_sync() failed to terminate"
    assert results >= 10, "expected stream.next_sync() to yield at least 10 partials"
    assert isinstance(stream.final_sync(), str)


@replay_server(recording_path="replay_extract_string")
async def test_streaming_e2e_stream_async():
    from baml_sdk.ai.stream import Done
    from baml_sdk.lorem import stream_e2e_extract_stream

    stream = await stream_e2e_extract_stream("ignored-by-replay-server")
    results = 0
    while True:
        v = await stream.next()
        if isinstance(v, Done):
            break
        results += 1
        assert isinstance(v, str)
        assert results < 10_000, "stream.next() failed to terminate"
    assert results >= 10, "expected stream.next() to yield at least 10 partials"
    assert isinstance(await stream.final(), str)


@replay_server(recording_path="replay_extract_string")
def test_streaming_e2e_stream_collect_in_baml():
    from baml_sdk.lorem import stream_e2e_collect_sync, StreamE2ECollectResult

    result = stream_e2e_collect_sync("ignored-by-replay-server")
    assert isinstance(result, StreamE2ECollectResult)
    assert len(result.next_calls) >= 10, "expected at least 10 collected partials"
    for item in result.next_calls:
        assert isinstance(item, str)
    assert isinstance(result.final_call, str)


@replay_server(recording_path="replay_extract_doc")
def test_streaming_e2e_stream_doc():
    from baml_sdk.ai.stream import Done
    from baml_sdk.lorem import stream_e2e_extract_doc_stream_sync, StreamingDoc

    stream = stream_e2e_extract_doc_stream_sync("ignored-by-replay-server")
    results = 0
    while True:
        v = stream.next_sync()
        if isinstance(v, Done):
            break
        results += 1
        assert isinstance(v, StreamingDoc), f"unexpected partial: {v!r}"
        assert results < 10_000, "stream.next_sync() failed to terminate"
    assert results >= 10, "expected stream.next_sync() to yield at least 10 partials"
    assert isinstance(stream.final_sync(), StreamingDoc)


@replay_server(recording_path="replay_extract_doc")
async def test_streaming_e2e_stream_doc_async():
    from baml_sdk.ai.stream import Done
    from baml_sdk.lorem import stream_e2e_extract_doc_stream, StreamingDoc

    stream = await stream_e2e_extract_doc_stream("ignored-by-replay-server")
    results = 0
    while True:
        v = await stream.next()
        if isinstance(v, Done):
            break
        results += 1
        assert isinstance(v, StreamingDoc), f"unexpected partial: {v!r}"
        assert results < 10_000, "stream.next() failed to terminate"
    assert results >= 10, "expected stream.next() to yield at least 10 partials"
    assert isinstance(await stream.final(), StreamingDoc)


@replay_server(recording_path="replay_extract_doc")
def test_streaming_e2e_stream_doc_collect_in_baml():
    from baml_sdk.lorem import stream_e2e_collect_doc_sync, StreamingDoc

    result = stream_e2e_collect_doc_sync("ignored-by-replay-server")
    assert isinstance(result, StreamingDoc)
    assert hasattr(result, "title")
