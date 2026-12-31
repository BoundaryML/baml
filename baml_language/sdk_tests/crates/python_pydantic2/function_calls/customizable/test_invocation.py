"""BEP-81 public invocation conformance, through the generated Python SDK."""

from __future__ import annotations

import asyncio

import pytest

from baml_sdk import (
    BamlOptions,
    ListRef,
    OptBox,
    hello_world,
    optional_args_probe,
)
from baml_sdk import host_callable_tests as baml
from baml_sdk.baml import BamlCancelledError, BamlError
from baml_sdk.baml.spawn import CancelToken


# invocation_options: the four forms, empty controls, and omission.
async def test_four_call_forms():
    opts: BamlOptions = {"timeout_ms": 1000}
    assert list(await optional_args_probe(1)) == [1, 5, 99]
    assert list(await optional_args_probe(1, opt1=7)) == [1, 7, 99]
    assert list(await optional_args_probe(1, _baml=opts)) == [1, 5, 99]
    assert list(await optional_args_probe(1, opt1=7, _baml=opts)) == [1, 7, 99]


async def test_four_call_forms_async():
    opts: BamlOptions = {"timeout_ms": 1000}
    assert list(await optional_args_probe(1)) == [1, 5, 99]
    assert list(await optional_args_probe(1, opt1=7)) == [1, 7, 99]
    assert list(await optional_args_probe(1, _baml=opts)) == [1, 5, 99]
    assert list(await optional_args_probe(1, opt1=7, _baml=opts)) == [1, 7, 99]


async def test_empty_controls():
    assert await hello_world() == "hello world"
    assert await hello_world(_baml={}) == "hello world"
    assert await hello_world(_baml=None) == "hello world"
    assert (
        await hello_world(_baml={"trace": None, "cancel": None, "timeout_ms": None})
        == "hello world"
    )


async def test_omitted_argument_is_not_null():
    assert list(await optional_args_probe(1, _baml={})) == [1, 5, 99]
    assert list(await optional_args_probe(1, opt1=None, _baml={})) == [1, None, 99]


async def test_unknown_control_rejected():
    try:
        await hello_world(_baml={"unknown": True})  # type: ignore[typeddict-unknown-key]
    except (TypeError, ValueError):
        pass
    else:
        raise AssertionError("Unknown control must reject before admission")


async def test_invalid_timeout_rejected():
    for value in [-1, 0.5, float("inf"), float("nan"), 2147483648]:
        try:
            await hello_world(_baml={"timeout_ms": value})  # type: ignore[typeddict-item]
        except (TypeError, ValueError):
            pass
        else:
            raise AssertionError(f"Invalid timeout accepted: {value}")


async def test_timeout_upper_bound_accepted():
    assert await hello_world(_baml={"timeout_ms": 2147483647}) == "hello world"


async def test_boolean_timeout_rejected_python_only():
    try:
        await hello_world(_baml={"timeout_ms": True})
    except (TypeError, ValueError):
        pass
    else:
        raise AssertionError("bool is not an integer timeout")


@pytest.mark.parametrize("options", [[], 3, {"cancel": object()}])
async def test_invalid_controls_rejected(options):
    with pytest.raises(TypeError):
        await hello_world(_baml=options)


async def test_legacy_controls_rejected():
    for name in ("_ctx", "_trace", "_call"):
        with pytest.raises(BamlError):
            await hello_world(**{name: None})


# invocation_surfaces: each surface shares controls and argument binding.
async def test_methods_accept_controls():
    box = await OptBox.make(1, _baml={})
    assert box.base == 8
    assert list(await box.probe(2, _baml={})) == [8, 2, 5]
    assert list(await box.probe(2, opt1=None, _baml={})) == [8, 2, None]


async def test_methods_accept_controls_async():
    box = await OptBox.make(1, _baml={})
    assert box.base == 8
    assert list(await box.probe(2, _baml={})) == [8, 2, 5]


async def test_returned_callable_accepts_controls():
    add = await baml.make_adder(3)
    assert add.call_sync(4, _baml={}) == 7
    assert await add(4, _baml={}) == 7


# invocation_lifecycle: admission, linked sources, and live cancellation.
async def test_pre_cancelled_call_does_not_enter_callback():
    token = await CancelToken.new()
    await token.cancel()
    calls = []

    def callback(value):
        calls.append(value)
        return value

    try:
        await baml.call_int_callback(callback, 1, _baml={"cancel": token})
    except asyncio.CancelledError as error:
        assert isinstance(error.reason, BamlCancelledError)
    else:
        raise AssertionError("Pre-cancelled call must reject")
    assert calls == []


async def test_zero_timeout_does_not_enter_callback():
    calls = []

    def callback(value):
        calls.append(value)
        return value

    try:
        await baml.call_int_callback(callback, 1, _baml={"timeout_ms": 0})
    except asyncio.CancelledError as error:
        assert isinstance(error.reason, BamlCancelledError)
    else:
        raise AssertionError("Explicit zero expires immediately")
    assert calls == []


async def test_composite_token_observes_every_source():
    for index in [0, 1]:
        sources = [await CancelToken.new(), await CancelToken.new()]
        combined = await CancelToken.any(ListRef[CancelToken](sources))
        await sources[index].cancel()
        assert await combined.is_cancelled()
        try:
            await hello_world(_baml={"cancel": combined})
        except asyncio.CancelledError as error:
            assert isinstance(error.reason, BamlCancelledError)
        else:
            raise AssertionError("Every composite source must cancel admission")
        assert not await sources[1 - index].is_cancelled()


async def test_live_token_cancels_after_admission():
    token = await CancelToken.new()
    entered = asyncio.Event()
    release = asyncio.Event()
    exited = False

    async def callback(value):
        nonlocal exited
        entered.set()
        await release.wait()
        exited = True
        return value

    task = asyncio.create_task(
        baml.call_int_callback(callback, 1, _baml={"cancel": token})
    )
    try:
        await entered.wait()
        await token.cancel()
        with pytest.raises(asyncio.CancelledError):
            await task
        assert not exited
    finally:
        release.set()
        await asyncio.gather(task, return_exceptions=True)


async def test_options_snapshot_when_coroutine_starts_python_only():
    opts: BamlOptions = {"timeout_ms": 1000}
    pending = hello_world(_baml=opts)
    opts["timeout_ms"] = 0
    try:
        await pending
    except asyncio.CancelledError:
        pass
    else:
        raise AssertionError("Edits before first coroutine execution must apply")
