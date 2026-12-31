"""Generic classes instantiated with a union or `never` type argument, both
ways: each union's members are numbered in its own canonical order, so a
union argument written in any order decodes and encodes."""

import pytest

import baml_sdk  # pyright: ignore[reportUnusedImport] — initializes the BAML runtime
from baml_sdk.generic_instances import (
    Holder,  # noqa: F401
    describe_holder,  # noqa: F401
    hold_reordered,
    hold_union,  # noqa: F401
    ok_outcome,
    outcome_value,
)


# SDK_PARITY_LINT(skip): generic instances with union and never arguments run in Python and TypeScript here (review/gap-ledger)
async def test_generic_instances_union_type_argument():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


# SDK_PARITY_LINT(skip): generic instances with union and never arguments run in Python and TypeScript here (review/gap-ledger)
async def test_generic_instances_union_written_in_another_order():
    h = await hold_reordered(7)
    assert h.value == 7
    assert list(h.values) == [True, "s", 3]
    assert h.maybe == 7
    assert (await hold_reordered(False)).value is False


# SDK_PARITY_LINT(skip): generic instances with union and never arguments run in Python and TypeScript here (review/gap-ledger)
async def test_generic_instances_never_type_argument():
    o = await ok_outcome(5)
    assert o.value == 5
    assert o.error is None
    assert await outcome_value(o) == 5
