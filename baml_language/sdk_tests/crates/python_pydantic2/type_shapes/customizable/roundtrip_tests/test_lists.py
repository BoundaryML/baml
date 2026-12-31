"""Roundtrip coverage for `baml_sdk.lists` — list Ty variants."""

import baml_sdk  # noqa: F401  — initializes the BAML runtime
from baml_sdk import ListRef
from baml_sdk.lists import (
    ListContainer,
    round_trip_ints,
    round_trip_optional_strings,
    round_trip_union_list,
    round_trip_list_container,
)


async def test_lists_round_trip_ints():
    xs = ListRef[int]([1, 2, 3])
    res = await round_trip_ints(xs=xs)
    assert res is xs
    assert list(res) == [1, 2, 3]


async def test_lists_round_trip_empty_list():
    xs = ListRef[int]()
    res = await round_trip_ints(xs=xs)
    assert res is xs
    assert list(res) == []


async def test_lists_round_trip_optional_strings():
    xs = ListRef[str | None](["a", None, "b"])
    res = await round_trip_optional_strings(xs=xs)
    assert res is xs
    assert list(res) == ["a", None, "b"]


async def test_lists_round_trip_union_list():
    xs = ListRef[int | str]([1, "two", 3])
    res = await round_trip_union_list(xs=xs)
    assert res is xs
    assert list(res) == [1, "two", 3]


async def test_lists_round_trip_list_container():
    c = ListContainer(
        ints=ListRef[int]([1, 2]),
        optional_strings=ListRef[str | None]([None, "z"]),
        union_list=ListRef[int | str]([1, "x"]),
    )
    assert await round_trip_list_container(c=c) is c
