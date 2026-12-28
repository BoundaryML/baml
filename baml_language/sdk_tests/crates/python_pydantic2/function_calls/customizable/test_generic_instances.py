"""Generic classes instantiated with a union or `never` type argument, both
ways: each union's members are numbered in its own canonical order, so a
union argument written in any order decodes and encodes."""

import baml_sdk  # pyright: ignore[reportUnusedImport] — initializes the BAML runtime
from baml_sdk.generic_instances import (
    Holder,
    describe_holder_sync,
    hold_reordered_sync,
    hold_union_sync,
    ok_outcome_sync,
    outcome_value_sync,
)


# SDK_PARITY_LINT(skip): generic instances with union and never arguments run in Python and TypeScript here (review/gap-ledger)
def test_generic_instances_union_type_argument():
    h = hold_union_sync("x")
    assert h.value == "x"
    assert h.values == [1, "two", "x"]
    assert h.maybe is None
    assert describe_holder_sync(h) == "1;two;x;"
    # Built in the host and sent.
    assert describe_holder_sync(Holder[int | str](value=3, values=["a", 2], maybe=None)) == "a;2;"


# SDK_PARITY_LINT(skip): generic instances with union and never arguments run in Python and TypeScript here (review/gap-ledger)
def test_generic_instances_union_written_in_another_order():
    h = hold_reordered_sync(7)
    assert h.value == 7
    assert h.values == [True, "s", 3]
    assert h.maybe == 7
    assert hold_reordered_sync(False).value is False


# SDK_PARITY_LINT(skip): generic instances with union and never arguments run in Python and TypeScript here (review/gap-ledger)
def test_generic_instances_never_type_argument():
    o = ok_outcome_sync(5)
    assert o.value == 5
    assert o.error is None
    assert outcome_value_sync(o) == 5
