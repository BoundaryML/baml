"""Roundtrip coverage for `baml_sdk.unions` — union normalization variants."""

import pytest

import baml_sdk  # noqa: F401  — initializes the BAML runtime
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
    assert await round_trip_optional_plus_null(u=T(v=1)) == T(v=1)
    assert await round_trip_optional_plus_null(u="s") == "s"
    assert await round_trip_optional_plus_null(u=None) is None


async def test_unions_round_trip_str_or_int_list():
    # Differently-typed list arms. The wire's `item_type` (populated by the
    # engine even for an empty list) is what selects the arm; Python drops the
    # union wrapper and returns the bare list, so these assert the value
    # round-trip. A non-empty list of each element type round-trips faithfully.
    assert await round_trip_str_or_int_list(x=[1, 2, 3]) == [1, 2, 3]
    assert await round_trip_str_or_int_list(x=["a", "b"]) == ["a", "b"]
    # An empty list fits both arms as distinct types, and the bridge never
    # picks a union member by declaration order: the call is refused until the
    # value says which member it is.
    with pytest.raises(TypeError, match="fits more than one"):
        await round_trip_str_or_int_list(x=[])


async def test_unions_round_trip_t():
    assert await round_trip_t(t=T(v=4)) == T(v=4)


async def test_unions_round_trip_union_container():
    c = UnionContainer(
        null_to_end=None,
        dedup="d",
        singleton_unwrap=5,
        optional_plus_null=T(v=2),
    )
    assert await round_trip_union_container(c=c) == c
