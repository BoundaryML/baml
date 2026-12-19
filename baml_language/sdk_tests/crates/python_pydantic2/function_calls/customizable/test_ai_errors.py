
import pytest

from baml_bridge import BamlError
from baml_sdk.ai.errors import InvalidResponse, ParseFailed, ProviderError
from baml_sdk.ai_error_test import (
    ExtractInt_stream_sync,
    ExtractInt_stream,
    ThrowInvalidResponse_sync,
    ThrowProviderError_sync,
)


def test_invalid_response_preserves_wire_diagnostics():
    with pytest.raises(BamlError) as raised:
        ThrowInvalidResponse_sync()
    assert raised.value.class_name == "ai.errors.InvalidResponse"
    failure = raised.value.value
    assert isinstance(failure, InvalidResponse)
    assert failure.provider == "test-provider"
    assert failure.message == "invalid provider envelope"
    assert failure.raw_body == "not JSON"
    assert failure.status_code == 200


def test_provider_error_preserves_native_error_metadata():
    with pytest.raises(BamlError) as raised:
        ThrowProviderError_sync()
    assert raised.value.class_name == "ai.errors.ProviderError"
    failure = raised.value.value
    assert isinstance(failure, ProviderError)
    assert failure.error_type == "overloaded_error"
    assert failure.error_code == "server_error"
    assert failure.message == "provider overloaded"
    assert failure.status_code is None
    assert failure.raw_body == '{"error":{"type":"overloaded_error"}}'


def test_stream_schema_failure_is_parse_failed():
    stream = ExtractInt_stream_sync()
    with pytest.raises(BamlError) as raised:
        stream.final_sync()
    assert raised.value.class_name == "ai.errors.ParseFailed"
    failure = raised.value.value
    assert isinstance(failure, ParseFailed)
    assert failure.provider == "test-provider"
    assert failure.raw_output == "not a number"
    assert failure.message


async def test_async_stream_schema_failure_is_parse_failed():
    stream = await ExtractInt_stream()
    with pytest.raises(BamlError) as raised:
        await stream.final()
    assert isinstance(raised.value.value, ParseFailed)
    assert raised.value.value.raw_output == "not a number"
    assert raised.value.value.message
