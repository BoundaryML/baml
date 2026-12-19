
from replay_harness import replay_server


def _raising_listener(_event):
    raise RuntimeError("listener boom")


def test_on_event_plain_call_delivers_events():
    import baml_sdk.ai.events as events
    from baml_sdk.lorem import Resume, on_event_probe_sync

    seen = []
    result = on_event_probe_sync("ignored-by-scripted-client", on_event=seen.append)
    assert isinstance(result, Resume)
    assert result.name == "Ada"
    assert [type(e) for e in seen] == [
        events.RunStarted,
        events.AssistantMessage,
        events.ModelCall,
        events.FinalProduced,
    ]
    call = seen[2]
    assert (call.resolved_model.provider, call.resolved_model.model) == ("scripted", "scripted-model")
    assert (call.usage.input_tokens, call.usage.output_tokens) == (3, 5)


def test_on_event_plain_call_delivers_model_call_model():
    import baml_sdk.ai.events as events
    from baml_sdk.lorem import on_event_probe_sync

    seen = []
    on_event_probe_sync("ignored-by-scripted-client", on_event=seen.append)
    calls = [e for e in seen if isinstance(e, events.ModelCall)]
    assert len(calls) == 1, f"expected one ModelCall, got {seen!r}"
    assistant_at = next(
        i for i, e in enumerate(seen) if isinstance(e, events.AssistantMessage)
    )
    call_at = next(i for i, e in enumerate(seen) if e is calls[0])
    assert call_at > assistant_at
    call = calls[0]
    assert isinstance(call.timing, events.Timing)
    assert call.timing.duration.field_nanoseconds == 42_000_000
    assert isinstance(call.http_response, events.HttpResponse)
    assert call.http_response.status == 200
    assert call.http_request is None
    assert call.sse_responses is None


def test_on_event_plain_call_raising_listener_does_not_fail():
    from baml_sdk.lorem import Resume, on_event_probe_sync

    result = on_event_probe_sync("ignored-by-scripted-client", on_event=_raising_listener)
    assert isinstance(result, Resume)
    assert result.name == "Ada"


@replay_server(recording_path="replay_extract_string")
async def test_on_event_stream_delivers_settle_events():
    import baml_sdk.ai.events as events
    from baml_sdk.ai.stream import Done
    from baml_sdk.lorem import stream_e2e_extract_stream

    seen = []
    stream = await stream_e2e_extract_stream(
        "ignored-by-replay-server", on_event=seen.append
    )
    while True:
        if isinstance(await stream.next(), Done):
            break
    assert isinstance(await stream.next(), Done)
    assert isinstance(await stream.final(), str)

    assert isinstance(seen[0], events.RunStarted)
    assistant = [e for e in seen if isinstance(e, events.AssistantMessage)]
    calls = [e for e in seen if isinstance(e, events.ModelCall)]
    assert len(assistant) == 1, f"expected one AssistantMessage, got {seen!r}"
    assert len(calls) == 1, f"expected one ModelCall, got {seen!r}"
    assert (calls[0].resolved_model.provider, calls[0].resolved_model.model) == ("openai", "gpt-5.4-nano")
    assert calls[0].usage is not None
    assert not any(isinstance(e, events.FinalProduced) for e in seen)


@replay_server(recording_path="replay_extract_string")
def test_on_event_stream_raising_listener_does_not_fail():
    from baml_sdk.ai.stream import Done
    from baml_sdk.lorem import stream_e2e_extract_stream_sync

    stream = stream_e2e_extract_stream_sync(
        "ignored-by-replay-server", on_event=_raising_listener
    )
    while True:
        if isinstance(stream.next_sync(), Done):
            break
    assert isinstance(stream.final_sync(), str)
