"""Roundtrip coverage for `baml_sdk.forward_refs` — forward references.

`round_trip_node` is intentionally NOT exercised: `class Node { next Node }`
has a *required* (non-optional) self-reference, so no finite value can be
constructed from the host side. It still emits and type-checks; the
import below proves the symbol exists.
"""

import pytest

import baml_sdk  # noqa: F401  — initializes the BAML runtime
from baml_sdk import ListRef
from baml_sdk.forward_refs import (
    Other,
    GNode,  # noqa: F401
    RecList,
    RecListWithOther,
    round_trip_other,
    round_trip_rec_list,
    round_trip_rec_list_with_other,
    round_trip_node,  # noqa: F401 — uninhabitable (required self-ref); import-only
    round_trip_g_node_int,  # noqa: F401
)


async def test_forward_refs_round_trip_other():
    o = Other(v=7)
    assert await round_trip_other(o=o) is o


async def test_forward_refs_round_trip_rec_list():
    r = ListRef[RecList]([1, ListRef[RecList]([2, 3])])
    res = await round_trip_rec_list(r=r)
    assert res == r
    assert [res[0], list(res[1])] == [1, [2, 3]]


async def test_forward_refs_round_trip_rec_list_with_other():
    # RecListWithOther = int | Other | RecListWithOther[]
    assert await round_trip_rec_list_with_other(r=1) == 1
    r = ListRef[RecListWithOther]([1, 2])
    res = await round_trip_rec_list_with_other(r=r)
    assert res == r
    assert list(res) == [1, 2]


async def test_forward_refs_round_trip_g_node_int():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")
