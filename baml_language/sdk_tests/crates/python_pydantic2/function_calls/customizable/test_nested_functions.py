"""Function values inside other values: a class field, an optional field, a
list element. The host calls them (`await scaler.scale(3)`, or
`scaler.scale.call_sync(3)`), and sends the value back with them; a host
function can be one too.
"""

import importlib.util

import pytest

import baml_sdk  # pyright: ignore[reportUnusedImport] — initializes the BAML runtime
from baml_sdk.nested_functions import (
    MaybeFn,
    Scaler,
    apply_all_sync,
    apply_scaler_sync,
    count_records_sync,
    make_fns_sync,
    make_maybe_sync,
    make_scaler_sync,
    reader_with_on_skip_sync,
    run_maybe_sync,
)

CSV = "a,b\n1,2\n3\n5,6\n"  # the second record has one cell: skipped


# SDK_PARITY_LINT(skip): nested function values run in Rust, Go, Python and TypeScript (review/nested-functions.md)
async def test_nested_functions_call_the_field():
    scaler = make_scaler_sync(3)
    assert scaler.factor == 3
    assert await scaler.scale(4) == 12  # pyright: ignore[reportGeneralTypeIssues]
    assert scaler.scale.call_sync(5) == 15  # pyright: ignore[reportFunctionMemberAccess]


# SDK_PARITY_LINT(skip): nested function values run in Rust, Go, Python and TypeScript (review/nested-functions.md)
def test_nested_functions_send_the_instance_back():
    scaler = make_scaler_sync(3)
    assert apply_scaler_sync(scaler, 7) == 21


# SDK_PARITY_LINT(skip): nested function values run in Rust, Go, Python and TypeScript (review/nested-functions.md)
def test_nested_functions_host_function_inside_a_class():
    scaler = Scaler(factor=2, scale=lambda x: x * 100)
    assert apply_scaler_sync(scaler, 3) == 300


# SDK_PARITY_LINT(skip): nested function values run in Rust, Go, Python and TypeScript (review/nested-functions.md)
def test_nested_functions_optional_field():
    with_fn = make_maybe_sync(True)
    assert with_fn.f is not None
    assert with_fn.f.call_sync(1) == 2  # pyright: ignore[reportFunctionMemberAccess]
    assert run_maybe_sync(with_fn, 10) == 11
    without = make_maybe_sync(False)
    assert without.f is None
    assert run_maybe_sync(without, 10) == -1
    assert run_maybe_sync(MaybeFn(name="host", f=lambda x: x * 2), 10) == 20


# SDK_PARITY_LINT(skip): nested function values run in Rust, Go, Python and TypeScript (review/nested-functions.md)
def test_nested_functions_list_elements():
    fns = make_fns_sync(3)
    assert [f.call_sync(2) for f in fns] == [5, 6]  # pyright: ignore[reportFunctionMemberAccess]
    assert apply_all_sync(fns, 2) == 11
    assert apply_all_sync([lambda x: x, fns[0]], 2) == 7


# SDK_PARITY_LINT(skip): nested function values run in Rust, Go, Python and TypeScript (review/nested-functions.md)
@pytest.mark.skipif(
    importlib.util.find_spec("baml_sdk._baml_native") is None,
    reason="the default back end's bridge cannot convert a host closure inside a returned value (SdkPanic)",
)
def test_nested_functions_csv_reader_with_on_skip():
    skipped = []
    reader = reader_with_on_skip_sync(CSV, lambda error: skipped.append(error))
    # The reader, with the host's callback in its `_on_skip` field, goes back
    # to a BAML function that reads it.
    assert count_records_sync(reader) == 2
    assert len(skipped) == 1
