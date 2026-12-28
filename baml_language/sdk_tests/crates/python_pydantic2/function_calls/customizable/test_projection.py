"""A generic function whose result is a projection the bound does not fix.

``projection.take_any<T extends Source>(source: T) -> T.Item``: each call's
type argument decides the result's type (``str`` for ``TextSource``, ``int``
for ``CountSource``, ``list[int]`` for ``Wrap[int]``). The stubs type it
with one overload per implementation of ``Source``; ``assert_type`` checks
each result's static type under pyright.
"""

import pytest
from typing_extensions import assert_type

import baml_sdk  # pyright: ignore[reportUnusedImport] — initializes the BAML runtime
from baml_sdk.baml import BamlPanic
from baml_sdk.projection import (
    CountSource,
    Plain,
    TextSource,
    Wrap,
    take_any,
    take_any_sync,
    take_list_sync,
    take_pair_sync,
    take_pinned_sync,
)


# SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
def test_projection_take_any_text_source():
    got = take_any_sync(TextSource(text="hi"))
    assert_type(got, str)
    assert got == "hi"


# SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
def test_projection_take_any_count_source():
    got = take_any_sync(CountSource(count=3))
    assert_type(got, int)
    assert got == 3


# SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
async def test_projection_take_any_async():
    assert await take_any(TextSource(text="async")) == "async"
    assert await take_any(CountSource(count=4)) == 4


# SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
def test_projection_take_pinned():
    assert take_pinned_sync(TextSource(text="pinned")) == "pinned"


# SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
def test_projection_generic_implementor():
    got = take_any_sync(Wrap[int](items=[1, 2, 3]))
    assert_type(got, list[int])
    assert got == [1, 2, 3]
    assert take_any_sync(Wrap[str](items=["a"])) == ["a"]


# SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
def test_projection_list():
    got = take_list_sync(TextSource(text="x"))
    assert_type(got, list[str])
    assert got == ["x", "x"]
    assert take_list_sync(CountSource(count=2)) == [2, 2]


# SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
def test_projection_parameter():
    got = take_pair_sync(CountSource(count=1), 5)
    assert_type(got, list[int])
    assert got == [1, 5]
    assert take_pair_sync(TextSource(text="a"), "b") == ["a", "b"]


# SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
def test_projection_broken_bound_refused():
    # `Plain` implements no `Source`: the call is refused (a `TypeError` from
    # the native library; the default back end's VM refuses it with a panic).
    with pytest.raises((TypeError, BamlPanic)):
        take_any_sync(Plain(text="no"))  # type: ignore[arg-type]
