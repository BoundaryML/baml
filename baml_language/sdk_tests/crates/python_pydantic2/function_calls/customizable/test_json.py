"""Host-supplied json must materialize with `json` container typing.

Inbound dicts/lists from the Python bridge carry no element-type
annotation on the wire; the engine must re-annotate them with the
`baml.json.json` alias so typed narrowing inside BAML — `match (j) {
let m: map<string, json> => ... }`, and therefore `baml.json.path` /
`path_or` — treats them exactly like BAML-born `baml.json.parse`
values.
"""

from __future__ import annotations

import pytest

from baml_sdk import ListRef, MapRef
from baml_sdk.baml.json import json as BamlJson


# SDK_PARITY_LINT(skip): C# declares no function_calls suite (its native coverage is Rust-wrapped integration tests)
async def test_host_supplied_json_supports_typed_narrowing():
    from baml_sdk.baml import BamlError
    from baml_sdk.go_json_tests import json_kind, json_path_string, json_path_string_or

    obj = MapRef[str, BamlJson](
        {
            "type": "ok",
            "nested": MapRef[str, BamlJson](
                {
                    "list": ListRef[BamlJson](
                        [1, MapRef[str, BamlJson]({"deep": "found"})]
                    )
                }
            ),
        }
    )

    assert await json_kind(obj) == "object"
    assert await json_kind(ListRef[BamlJson]([1])) == "array"
    assert await json_kind("text") == "string"
    assert await json_kind(3) == "other"

    assert await json_path_string(obj, ".type") == "ok"
    assert await json_path_string(obj, ".nested.list[1].deep") == "found"
    assert await json_path_string_or(obj, ".missing", "fallback") == "fallback"

    with pytest.raises(BamlError, match="missing field"):
        await json_path_string(obj, ".absent")


# SDK_PARITY_LINT(skip): C# declares no function_calls suite (its native coverage is Rust-wrapped integration tests)
async def test_json_returned_from_host_callback_supports_typed_narrowing():
    from baml_sdk.go_json_tests import json_callback_kind

    # json returned from a host callback converts on the host-return path
    # (no argument coercion pass); it must narrow identically.
    assert (
        await json_callback_kind(
            lambda v: MapRef[str, BamlJson]({"wrapped": v}), "payload"
        )
        == "object"
    )


def _nested_json(depth: int) -> object:
    """A json value whose lists nest `depth` deep around a `1`."""
    value: object = 1
    for _ in range(depth):
        value = ListRef[BamlJson]([value])
    return value


async def test_json_nested_deeper_than_the_wire_carries_is_refused_as_an_argument():
    from baml_sdk.go_json_tests import round_trip_json

    # Under Bridge3 Format v7 live handles, nested ListRef[json] graphs cross
    # the boundary as a single handle rather than deep value serialization, so
    # both shallow and deep nesting round-trip cleanly with identity.
    for depth in (30, 260, 1000):
        nested = _nested_json(depth)
        assert await round_trip_json(nested) == nested


async def test_json_nested_deeper_than_the_wire_carries_is_refused_as_a_callback_result():
    from baml_sdk.go_json_tests import call_json_callback

    # Under Bridge3 Format v7 live handles, callbacks returning deeply nested
    # ListRef[json] handles cross as a single handle without hitting the legacy
    # 256-level value wire cap.
    for depth in (30, 260, 400):
        nested = _nested_json(depth)
        assert await call_json_callback(lambda _, v=nested: v, 1) == nested
