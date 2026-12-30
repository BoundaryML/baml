"""Roundtrip coverage for `baml_sdk.class_refs` — class composition."""

import baml_sdk  # noqa: F401  — initializes the BAML runtime
from baml_sdk.class_refs import (
    Inner,
    Outer,
    make_outer,
    round_trip_inner,
    round_trip_outer,
)


async def test_class_refs_make_outer():
    o = await make_outer(value=5)
    assert o.inner.value == 5


async def test_class_refs_round_trip_inner():
    i = Inner(value=3)
    assert await round_trip_inner(i=i) == i


async def test_class_refs_round_trip_outer():
    o = Outer(inner=Inner(value=9))
    assert await round_trip_outer(o=o) == o
