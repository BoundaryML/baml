"""Roundtrip coverage for `baml_sdk.unions` — union normalization variants."""

import pytest

import baml_sdk  # noqa: F401  — initializes the BAML runtime
from baml_sdk import ListRef
from baml_sdk.unions import (
    T,
    UnionContainer,
    round_trip_null_to_end,
    round_trip_dedup,
    round_trip_singleton_unwrap,
    round_trip_optional_plus_null,
    round_trip_str_or_int_list,
    round_trip_t,
    round_trip_union_container,
)


async def test_unions_round_trip_null_to_end():
    assert await round_trip_null_to_end(u=1) == 1
    assert await round_trip_null_to_end(u="s") == "s"
    assert await round_trip_null_to_end(u=None) is None


async def test_unions_round_trip_dedup():
    assert await round_trip_dedup(u=2) == 2
    assert await round_trip_dedup(u="x") == "x"


async def test_unions_round_trip_singleton_unwrap():
    # `int | int` collapses to plain `int`.
    assert await round_trip_singleton_unwrap(u=7) == 7


async def test_unions_round_trip_optional_plus_null():
    t = T(v=1)
    assert await round_trip_optional_plus_null(u=t) is t
    assert await round_trip_optional_plus_null(u="s") == "s"
    assert await round_trip_optional_plus_null(u=None) is None


async def test_unions_round_trip_str_or_int_list():
    # Differently-typed list arms use explicit ListRef[T] handles in Bridge3 v7.
    ints = ListRef[int]([1, 2, 3])
    assert list(await round_trip_str_or_int_list(x=ints)) == [1, 2, 3]
    strs = ListRef[str](["a", "b"])
    assert list(await round_trip_str_or_int_list(x=strs)) == ["a", "b"]
    # Empty typed handles are unambiguous; plain Python `[]` is refused.
    assert list(await round_trip_str_or_int_list(x=ListRef[int]())) == []
    assert list(await round_trip_str_or_int_list(x=ListRef[str]())) == []
    with pytest.raises(TypeError):
        await round_trip_str_or_int_list(x=[])


async def test_unions_round_trip_t():
    t = T(v=4)
    assert await round_trip_t(t=t) is t


async def test_unions_round_trip_union_container():
    c = UnionContainer(
        null_to_end=None,
        dedup="d",
        singleton_unwrap=5,
        optional_plus_null=T(v=2),
    )
    assert await round_trip_union_container(c=c) is c
