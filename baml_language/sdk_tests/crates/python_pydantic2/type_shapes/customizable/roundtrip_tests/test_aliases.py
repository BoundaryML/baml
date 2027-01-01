"""Roundtrip coverage for `baml_sdk.aliases` — type aliases (incl. recursive)."""

import baml_sdk  # noqa: F401  — initializes the BAML runtime
from baml_sdk import ListRef
from baml_sdk.aliases import (
    AliasContainer,
    RecList,
    round_trip_string_list,
    round_trip_rec_list,
    round_trip_alias_container,
)


async def test_aliases_round_trip_string_list():
    s = ListRef[str](["a", "b"])
    res = await round_trip_string_list(s=s)
    assert res is s
    assert list(res) == ["a", "b"]


async def test_aliases_round_trip_rec_list():
    # RecList = int | RecList[]
    assert await round_trip_rec_list(r=1) == 1
    r = ListRef[RecList]([1, ListRef[RecList]([2, 3])])
    res = await round_trip_rec_list(r=r)
    assert res == r
    assert [res[0], list(res[1])] == [1, [2, 3]]


async def test_aliases_round_trip_alias_container():
    c = AliasContainer(
        list_field=ListRef[str](["x"]),
        rec_field=ListRef[RecList]([1, ListRef[RecList]([2])]),
    )
    assert await round_trip_alias_container(c=c) is c
