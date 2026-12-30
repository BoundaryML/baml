"""Generic classes instantiated with a union or `never` type argument, both
ways: each union's members are numbered in its own canonical order, so a
union argument written in any order decodes and encodes."""

import baml_sdk  # pyright: ignore[reportUnusedImport] — initializes the BAML runtime
from baml_sdk.generic_instances import (
    Holder,
    describe_holder,
    hold_reordered,
    hold_union,
    ok_outcome,
    outcome_value,
)


# SDK_PARITY_LINT(skip): generic instances with union and never arguments run in Python and TypeScript here (review/gap-ledger)
async def test_generic_instances_union_type_argument():
    h = await hold_union("x")
    assert h.value == "x"
    assert h.values == [1, "two", "x"]
    assert h.maybe is None
    assert await describe_holder(h) == "1;two;x;"
    # Built in the host and sent.
    assert await describe_holder(Holder[int | str](value=3, values=["a", 2], maybe=None)) == "a;2;"


# SDK_PARITY_LINT(skip): generic instances with union and never arguments run in Python and TypeScript here (review/gap-ledger)
async def test_generic_instances_union_written_in_another_order():
    h = await hold_reordered(7)
    assert h.value == 7
    assert h.values == [True, "s", 3]
    assert h.maybe == 7
    assert (await hold_reordered(False)).value is False


# SDK_PARITY_LINT(skip): generic instances with union and never arguments run in Python and TypeScript here (review/gap-ledger)
async def test_generic_instances_never_type_argument():
    o = await ok_outcome(5)
    assert o.value == 5
    assert o.error is None
    assert await outcome_value(o) == 5
