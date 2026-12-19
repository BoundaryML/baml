
from __future__ import annotations

import asyncio
import re
import subprocess
import sys
import textwrap
import traceback

import pytest

import baml_sdk  # noqa: F401  — importing initializes the BAML runtime
from baml_bridge import BamlCancelledError, call_function, get_runtime
from baml_sdk.baml.spawn import CancelToken
from baml_sdk import hello_world_sync
from baml_sdk.baml import BamlError, BamlPanic
from baml_sdk.baml.errors import InvalidArgument
from baml_sdk.baml import json as baml_json
from baml_sdk.baml.panics import UserPanic
from baml_sdk.raises_test import LoadDoc_sync, ParseError, Reparse_sync
from baml_sdk.throws_test import MyError, ParseJson_sync, SleepMs_sync, ThrowMyError_sync

_BAD_JSON = "{not valid json"


def test_errors_stdlib_error_surfaces_as_baml_error():
    with pytest.raises(BamlError) as exc_info:
        ParseJson_sync(_BAD_JSON)
    assert isinstance(exc_info.value.value, baml_json.ParseError)


def test_errors_user_throw_surfaces_declared_instance():
    with pytest.raises(BamlError) as exc_info:
        ThrowMyError_sync()
    assert isinstance(exc_info.value.value, MyError)


def test_errors_union_throws_preserves_class_name():
    with pytest.raises(BamlError) as single:
        Reparse_sync("x")
    with pytest.raises(BamlError) as union:
        LoadDoc_sync("x")

    assert single.value.class_name == "user.raises_test.ParseError"
    assert union.value.class_name == single.value.class_name
    assert isinstance(union.value.value, ParseError)


def test_errors_host_invalid_argument_wraps_baml_errors_invalid_argument():
    with pytest.raises(BamlError) as exc_info:
        hello_world_sync(not_a_param=2)  # type: ignore[call-arg]
    assert isinstance(exc_info.value.value, InvalidArgument)


def test_errors_user_panic_surfaces_as_baml_panic():
    from baml_sdk.throws_test import DoPanic_sync

    with pytest.raises(BamlPanic) as exc_info:
        DoPanic_sync("user-initiated boom")
    assert isinstance(exc_info.value.value, UserPanic)


async def test_errors_cancellation_surfaces_as_baml_panic():
    rt = get_runtime()
    ctx = CancelToken.new_sync()

    async def _abort_soon():
        await asyncio.sleep(0.1)
        ctx.cancel_sync()

    abort_task = asyncio.create_task(_abort_soon())
    with pytest.raises(asyncio.CancelledError) as exc_info:
        await call_function(rt, "user.throws_test.SleepMs", {"ms": 2000}, _baml={"cancel": ctx})

    await abort_task
    assert isinstance(exc_info.value.reason, BamlCancelledError)


def test_errors_str_is_non_empty():
    with pytest.raises(BamlError) as exc_info:
        ParseJson_sync(_BAD_JSON)
    assert str(exc_info.value)


_TRACE_LINE = r'File "(?P<file>[^"]*)", line (?P<line>\d+), in (?P<func>[^"]+)'


def _python_traceback_line(line: str) -> str:
    m = re.fullmatch(_TRACE_LINE, line)
    if m is None:
        return line
    lineno = max(int(m["line"]), 1)
    return f'File "{m["file"]}", line {lineno}, in {m["func"]}'


def test_errors_baml_error_carries_baml_trace():
    with pytest.raises(BamlError) as exc_info:
        ThrowMyError_sync()
    trace = exc_info.value.baml_trace
    assert isinstance(trace, list) and trace, f"expected a non-empty list, got {trace!r}"
    m = re.fullmatch(_TRACE_LINE, trace[-1])
    assert m is not None, f"trace line not in `File ..., line N, in fn` form: {trace[-1]!r}"
    assert m["file"].endswith("types.baml"), m["file"]
    assert m["func"] == "user.throws_test.ThrowMyError", m["func"]
    assert int(m["line"]) >= 1


def test_errors_baml_trace_spliced_into_python_traceback():
    try:
        ParseJson_sync(_BAD_JSON)
    except BamlError as e:
        rendered = "".join(traceback.format_exception(type(e), e, e.__traceback__))
        wire_trace = list(e.baml_trace)
    else:
        pytest.fail("ParseJson did not raise BamlError")

    for line in wire_trace:
        expected = _python_traceback_line(line)
        assert expected in rendered, f"{expected!r} not spliced into:\n{rendered}"
    assert re.search(
        r'File "[^"]*types\.baml", line \d+, in user\.throws_test\.ParseJson',
        rendered,
    ), rendered


_EXIT_SNIPPET = textwrap.dedent(
    """
    import baml_sdk  # initializes the runtime
    from baml_sdk.throws_test import DoExit_sync
    DoExit_sync({code})
    print("UNREACHABLE")  # os._exit must fire before this
    """
)


def _assert_clean_exit_terminates_process_with_code(code: int) -> None:
    result = subprocess.run(
        [sys.executable, "-c", _EXIT_SNIPPET.format(code=code)],
        capture_output=True,
    )
    assert result.returncode == code, (
        f"expected exit code {code}, got {result.returncode}; "
        f"stdout={result.stdout!r} stderr={result.stderr!r}"
    )
    assert b"UNREACHABLE" not in result.stdout


def test_errors_clean_exit_terminates_process_with_code_0():
    _assert_clean_exit_terminates_process_with_code(0)


def test_errors_clean_exit_terminates_process_with_code_7():
    _assert_clean_exit_terminates_process_with_code(7)
