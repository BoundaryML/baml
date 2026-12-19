
from __future__ import annotations

import pytest


def test_host_supplied_json_supports_typed_narrowing():
    from baml_sdk.baml import BamlError
    from baml_sdk.go_json_tests import json_kind_sync, json_path_string_sync, json_path_string_or_sync

    obj = {
        "type": "ok",
        "nested": {"list": [1, {"deep": "found"}]},
    }

    assert json_kind_sync(obj) == "object"
    assert json_kind_sync([1]) == "array"
    assert json_kind_sync("text") == "string"
    assert json_kind_sync(3) == "other"

    assert json_path_string_sync(obj, ".type") == "ok"
    assert json_path_string_sync(obj, ".nested.list[1].deep") == "found"
    assert json_path_string_or_sync(obj, ".missing", "fallback") == "fallback"

    with pytest.raises(BamlError, match="missing field"):
        json_path_string_sync(obj, ".absent")


def test_json_returned_from_host_callback_supports_typed_narrowing():
    from baml_sdk.go_json_tests import json_callback_kind_sync

    assert json_callback_kind_sync(lambda v: {"wrapped": v}, "payload") == "object"


def _nested_json(depth: int) -> object:
    value: object = 1
    for _ in range(depth):
        value = [value]
    return value


def test_json_nested_deeper_than_the_wire_carries_is_refused_as_an_argument():
    from baml_sdk.go_json_tests import round_trip_json_sync

    assert round_trip_json_sync(_nested_json(30)) == _nested_json(30)
    for depth in (60, 1000):
        with pytest.raises(TypeError, match="nested too deeply"):
            round_trip_json_sync(_nested_json(depth))


def test_json_nested_deeper_than_the_wire_carries_is_refused_as_a_callback_result():
    from baml_sdk.baml import BamlPanic
    from baml_sdk.baml.panics import SdkPanic
    from baml_sdk.go_json_tests import call_json_callback_sync

    assert call_json_callback_sync(lambda _: _nested_json(30), 1) == _nested_json(30)
    for depth in (60, 200):
        with pytest.raises(BamlPanic) as exc_info:
            call_json_callback_sync(lambda _, depth=depth: _nested_json(depth), 1)
        panic = exc_info.value.value
        assert isinstance(panic, SdkPanic)
        assert "nested too deeply" in panic.message
