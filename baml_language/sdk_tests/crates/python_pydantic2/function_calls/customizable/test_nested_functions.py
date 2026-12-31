"""Function values inside other values: a class field, an optional field, a
list element. The host calls them (`await scaler.scale(3)`, or
`scaler.scale.call_sync(3)`), and sends the value back with them; a host
function can be one too.
"""

import importlib.util
import typing

import pytest

import baml_sdk  # pyright: ignore[reportUnusedImport] — initializes the BAML runtime
from baml_sdk import ListRef
from baml_sdk.nested_functions import (
    MaybeFn,
    Scaler,
    apply_all,
    apply_scaler,
    count_records,
    make_fns,
    make_maybe,
    make_scaler,
    reader_with_on_skip,
    run_maybe,
)

CSV = "a,b\n1,2\n3\n5,6\n"  # the second record has one cell: skipped


# SDK_PARITY_LINT(skip): nested function values run in Rust, Go, Python and TypeScript (review/nested-functions.md)
async def test_nested_functions_call_the_field():
    scaler = await make_scaler(3)
    assert scaler.factor == 3
    assert await scaler.scale(4) == 12  # pyright: ignore[reportGeneralTypeIssues]
    assert scaler.scale.call_sync(5) == 15  # pyright: ignore[reportFunctionMemberAccess]


# SDK_PARITY_LINT(skip): nested function values run in Rust, Go, Python and TypeScript (review/nested-functions.md)
async def test_nested_functions_send_the_instance_back():
    scaler = await make_scaler(3)
    assert await apply_scaler(scaler, 7) == 21


# SDK_PARITY_LINT(skip): nested function values run in Rust, Go, Python and TypeScript (review/nested-functions.md)
async def test_nested_functions_host_function_inside_a_class():
    scaler = Scaler(factor=2, scale=lambda x: x * 100)
    assert await apply_scaler(scaler, 3) == 300


# SDK_PARITY_LINT(skip): nested function values run in Rust, Go, Python and TypeScript (review/nested-functions.md)
async def test_nested_functions_optional_field():
    with_fn = await make_maybe(True)
    assert with_fn.f is not None
    assert with_fn.f.call_sync(1) == 2  # pyright: ignore[reportFunctionMemberAccess]
    assert await run_maybe(with_fn, 10) == 11
    without = await make_maybe(False)
    assert without.f is None
    assert await run_maybe(without, 10) == -1
    assert await run_maybe(MaybeFn(name="host", f=lambda x: x * 2), 10) == 20


# SDK_PARITY_LINT(skip): nested function values run in Rust, Go, Python and TypeScript (review/nested-functions.md)
async def test_nested_functions_list_elements():
    fns = await make_fns(3)
    assert [f.call_sync(2) for f in fns] == [5, 6]  # pyright: ignore[reportFunctionMemberAccess]
    assert await apply_all(fns, 2) == 11
    mixed = ListRef[typing.Callable[[int], int]]([lambda x: x, fns[0]])
    assert await apply_all(mixed, 2) == 7


@pytest.mark.skipif(
    importlib.util.find_spec("baml_sdk._baml_native") is None,
    reason="the default back end's bridge cannot convert a host closure inside a returned value (SdkPanic)",
)
# SDK_PARITY_LINT(skip): nested function values run in Rust, Go, Python and TypeScript (review/nested-functions.md)
async def test_nested_functions_csv_reader_with_on_skip():
    skipped = []
    reader = await reader_with_on_skip(CSV, lambda error: skipped.append(error))
    # The reader, with the host's callback in its `_on_skip` field, goes back
    # to a BAML function that reads it.
    assert await count_records(reader) == 2
    assert len(skipped) == 1
