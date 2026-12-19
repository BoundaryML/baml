

def test_main_root_imports_cleanly():
    import baml_sdk  # noqa: F401


def test_main_namespaces_reachable_via_explicit_import():
    import baml_sdk.lorem  # noqa: F401
    import baml_sdk.ipsum  # noqa: F401


def test_main_lorem_resume_class_shape():
    import pydantic
    from baml_sdk.lorem import Resume

    assert issubclass(Resume, pydantic.BaseModel)
    fields = Resume.model_fields
    assert set(fields) == {"name", "email"}


def test_main_nullable_model_field_can_be_omitted():
    from baml_sdk.lorem import Resume

    resume = Resume(name="Ada")
    assert resume.email is None


def test_main_lorem_streaming_doc_class_shape():
    import pydantic
    from baml_sdk.lorem import StreamingDoc

    assert issubclass(StreamingDoc, pydantic.BaseModel)
    assert set(StreamingDoc.model_fields) == {"title", "body", "word_count"}


def test_main_ipsum_sentiment_enum_shape():
    import enum
    from baml_sdk.ipsum import Sentiment

    assert issubclass(Sentiment, enum.Enum)
    assert {v.name for v in Sentiment} == {"POSITIVE", "NEGATIVE", "NEUTRAL"}
    assert Sentiment.POSITIVE.value == "POSITIVE"
    assert isinstance(Sentiment.POSITIVE, str)


def test_main_extract_resume_factory_bindings():
    from baml_sdk import lorem

    assert callable(lorem.ExtractResume_sync)
    assert callable(lorem.ExtractResume)


def test_main_extract_resume_operation_bindings():
    from baml_sdk import lorem

    for name in (
        "ExtractResume_spec",
        "ExtractResume_spec_sync",
        "ExtractResume_stream",
        "ExtractResume_stream_sync",
    ):
        binding = getattr(lorem, name)
        assert callable(binding), f"missing operation binding {name}"

    for removed in (
        "ExtractResume__render_prompt",
        "ExtractResume__render_prompt_sync",
        "ExtractResume__build_request",
        "ExtractResume__build_request_sync",
        "ExtractResume__parse",
        "ExtractResume__parse_sync",
    ):
        assert not hasattr(lorem, removed), f"obsolete companion leaked: {removed}"


def test_main_streaming_extract_factory_bindings():
    from baml_sdk import lorem

    assert callable(lorem.StreamingExtract_sync)
    assert callable(lorem.StreamingExtract)


def test_main_streaming_extract_operation_bindings():
    from baml_sdk import lorem

    for name in (
        "StreamingExtract_spec",
        "StreamingExtract_spec_sync",
        "StreamingExtract_stream",
        "StreamingExtract_stream_sync",
    ):
        binding = getattr(lorem, name)
        assert callable(binding), f"missing operation binding {name}"

    for removed in (
        "StreamingExtract__render_prompt",
        "StreamingExtract__render_prompt_sync",
        "StreamingExtract__build_request",
        "StreamingExtract__build_request_sync",
        "StreamingExtract__parse",
        "StreamingExtract__parse_sync",
    ):
        assert not hasattr(lorem, removed), f"obsolete companion leaked: {removed}"


def test_main_classify_sentiment_factory_bindings():
    from baml_sdk import ipsum

    assert callable(ipsum.ClassifySentiment_sync)
    assert callable(ipsum.ClassifySentiment)


def test_main_replay_server_namespace_bindings():
    from baml_sdk import replay

    for name in (
        "replay_serve_until_shutdown",
        "replay_serve_until_shutdown_sync",
        "replay_serve_detached",
        "replay_serve_detached_sync",
    ):
        binding = getattr(replay, name)
        assert callable(binding), f"missing replay-server binding {name}"


