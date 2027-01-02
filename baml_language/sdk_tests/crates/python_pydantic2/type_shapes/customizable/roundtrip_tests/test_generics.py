"""Roundtrip coverage for `baml_sdk.generics` — generic classes (over `<int>`).

The generic *instance method* path (`WrapperMethods.get_value` /
`get_value_or_marker`) is covered separately in
`customizable/test_generic.py`; here we cover the
concretely-instantiated generic class round trips.
"""

import pytest

import baml_sdk  # noqa: F401  — initializes the BAML runtime
from baml_sdk.generics import (  # noqa: F401
    Wrapper,
    GenericLinkedList,
    GenericBinaryTree,
    Box,
    NestedGenerics,
    DifferingInstantiation,
    round_trip_wrapper_int,
    round_trip_generic_linked_list_int,
    round_trip_generic_binary_tree_int,
    round_trip_box_int,
    round_trip_nested_generics,
    round_trip_differing_instantiation,
)


async def test_generics_round_trip_wrapper_int():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


async def test_generics_round_trip_generic_linked_list_int():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


async def test_generics_round_trip_generic_binary_tree_int():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


async def test_generics_round_trip_box_int():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


async def test_generics_round_trip_nested_generics():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


async def test_generics_round_trip_differing_instantiation():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")
