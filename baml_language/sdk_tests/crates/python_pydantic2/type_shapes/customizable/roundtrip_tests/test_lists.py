"""Roundtrip coverage for `baml_sdk.lists` — list Ty variants."""

import baml_sdk  # noqa: F401  — initializes the BAML runtime
from baml_sdk.lists import (
    ListContainer,
    round_trip_ints,
    round_trip_optional_strings,
    round_trip_union_list,
    round_trip_list_container,
)


async def test_lists_round_trip_ints():
    assert await round_trip_ints(xs=[1, 2, 3]) == [1, 2, 3]


async def test_lists_round_trip_empty_list():
    # Regression for Bug A (35b), fixed by `SetInParent()` on the
    # `list_value` oneof arm in proto.py: an empty list used to encode as
    # an unset oneof, which the engine read as null and returned as `None`.
    assert await round_trip_ints(xs=[]) == []


async def test_lists_round_trip_optional_strings():
    assert await round_trip_optional_strings(xs=["a", None, "b"]) == ["a", None, "b"]


async def test_lists_round_trip_union_list():
    assert await round_trip_union_list(xs=[1, "two", 3]) == [1, "two", 3]


async def test_lists_round_trip_list_container():
    c = ListContainer(
        ints=[1, 2],
        optional_strings=[None, "z"],
        union_list=[1, "x"],
    )
    assert await round_trip_list_container(c=c) == c
