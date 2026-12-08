"""Host tracing acceptance cases from sdk_tests/specs/host_tracing.py."""

import asyncio
import contextvars
import enum
import inspect
import json
import threading
from concurrent.futures import ThreadPoolExecutor

import pytest

from baml_sdk import host_callable_tests as baml
from baml_sdk import trace
from baml_sdk import execution_context_tests as context_baml
from baml_sdk.baml.spawn import CancelToken
from baml_bridge import _host_capture
from baml_bridge.typemap import BamlTypeMap, get_type_map, set_type_map


ALLOWED_SYSTEM_CTX_KEYS = {
    "baml.ctx.baml_version",
    "baml.ctx.app_version",
    "baml.ctx.os",
    "baml.ctx.os_version",
    "baml.ctx.os_distro",
    "baml.ctx.architecture",
    "baml.ctx.is_ci",
    "baml.ctx.agent_harness",
}


def assert_metadata(actual, expected):
    """Require native identity and env metadata while comparing authored context."""
    version = actual.get("baml.ctx.baml_version")
    assert isinstance(version, str) and version
    assert isinstance(actual.get("baml.ctx.os"), str) and actual["baml.ctx.os"]
    assert (
        isinstance(actual.get("baml.ctx.architecture"), str)
        and actual["baml.ctx.architecture"]
    )
    assert isinstance(actual.get("baml.ctx.is_ci"), bool)
    system = {k: v for k, v in actual.items() if k.startswith("baml.ctx.")}
    assert set(system) <= ALLOWED_SYSTEM_CTX_KEYS, system
    authored = {k: v for k, v in actual.items() if not k.startswith("baml.ctx.")}
    assert authored == expected


# SDK_PARITY_LINT(skip): Python instrumentation defaults Python-to-BAML span/capture requests
@pytest.mark.parametrize("asynchronous", [False, True], ids=["sync", "async"])
async def test_host_defaults_baml_span_and_error_capture_python_only(monkeypatch, asynchronous):
    from baml_bridge import BamlError, _invocation
    from baml_bridge.cffi.v1.baml_inbound_pb2 import TRACE_MODE_SPAN
    from baml_sdk.ai.errors import ParseFailed
    from baml_sdk.ai_error_test import ExtractInt_sync, ExtractInt

    tags = trace.span_sync(error=True).context_sync(
        metadata={"feature": "chat.title", "user_id": "u1"}, distinct_id="u1"
    )
    observed = []
    normalize = _invocation.normalize

    def observe(options, call_id):
        result = normalize(options, call_id)
        observed.append(result[0])
        return result

    monkeypatch.setattr(_invocation, "normalize", observe)

    # A context-only inner decorator must preserve the outer capture defaults.
    @trace.instrument(trace.context_sync(metadata={"nested": True}))
    def sync_body():
        assert context_baml.leaf_has_span_sync()
        current = context_baml.current_context_sync()
        assert current.distinct_id == "u1"
        assert_metadata(current.metadata, {"feature": "chat.title", "user_id": "u1", "nested": True})
        ExtractInt_sync()  # deterministic client returns "not a number"; no network

    @trace.instrument(tags)
    def sync_parent():
        sync_body()

    @trace.instrument(tags)
    async def async_parent():
        assert await context_baml.leaf_has_span()
        current = await context_baml.current_context()
        assert current.distinct_id == "u1"
        assert_metadata(current.metadata, {"feature": "chat.title", "user_id": "u1"})
        await ExtractInt()

    # Ignore the options-builder calls above; inspect the real failing call's
    # controls as well as the span ID observed inside an actual BAML function.
    observed.clear()
    with pytest.raises(BamlError) as caught:
        if asynchronous:
            await async_parent()
        else:
            sync_parent()
    assert isinstance(caught.value.value, ParseFailed)
    assert caught.value.value.raw_output == "not a number"
    assert observed[-1].trace.options.mode == TRACE_MODE_SPAN
    assert observed[-1].trace.options.error is True
    assert not observed[-1].trace.options.metadata
    assert not observed[-1].trace.options.HasField("distinct_id")

    # A failure restores both the tags and the Python call defaults.
    context_baml.current_context_sync()
    assert not observed[-1].HasField("trace")
    assert trace.current_context_sync().metadata == {}
    assert trace.current_cancel_token() is None


# SDK_PARITY_LINT(skip): explicit Python call controls override instrumentation defaults
async def test_host_baml_trace_override_and_callback_context_python_only():
    hidden = trace.hidden_sync()
    tags = trace.span_sync(error=True).context_sync(metadata={"phase": "root", "keep": 7, "remove": 9})

    @trace.instrument(tags)
    async def parent():
        assert await context_baml.leaf_has_span(_baml={"timeout_ms": 1000})
        assert not await context_baml.leaf_has_span(_baml={"trace": hidden})
        assert not await context_baml.leaf_has_span(_baml={"trace": None})

        async def callback(value):
            # Inherited capture options must not reapply the parent's tag patch.
            current = await context_baml.current_context()
            assert current.distinct_id == "internal-id"
            assert_metadata(current.metadata, {"phase": "internal", "keep": 7})
            assert await context_baml.leaf_has_span()
            return value

        assert await context_baml.internal_context(callback, 7) == 7
        assert_metadata(trace.current_context_sync().metadata, {"phase": "root", "keep": 7, "remove": 9})

    await parent()
    assert trace.current_context_sync().metadata == {}


# SDK_PARITY_LINT(skip): covers Python decorator forms
def test_instrument_decorator_forms_python_only():
    @trace.instrument
    def bare():
        return 1

    @trace.instrument()
    def factory():
        return 2

    @trace.instrument(None)
    def null_options():
        return 3

    @trace.instrument(trace.options_sync(), name="display")
    def configured():
        return 4

    assert (bare(), factory(), null_options(), configured()) == (1, 2, 3, 4)
    assert trace.current_cancel_token() is None


# SDK_PARITY_LINT(skip): covers Python signatures and positional argument binding
def test_instrument_preserves_sync_execution_python_only():
    caller = threading.get_ident()
    result = object()

    @trace.instrument
    def work(first, /, second=2, *rest, flag=True, **kwargs):
        assert threading.get_ident() == caller
        assert (first, second, rest, flag, kwargs) == (1, 3, (4,), False, {"extra": 6})
        return result

    assert work(1, 3, 4, flag=False, extra=6) is result
    assert (
        str(inspect.signature(work))
        == "(first, /, second=2, *rest, flag=True, **kwargs)"
    )
    with pytest.raises(TypeError):
        work(first=1)
    assert trace.current_cancel_token() is None


def test_host_context_inherits_and_restores():
    options = trace.hidden_sync().context_sync(
        distinct_id="alice", metadata={"keep": 1, "drop": 2}
    )

    @trace.instrument(trace.context_sync(metadata={"drop": None, "child": True}))
    def child():
        observed = context_baml.current_context_sync()
        assert observed.distinct_id == "alice"
        assert_metadata(observed.metadata, {"keep": 1, "child": True})
        observed.metadata["keep"] = 99
        assert_metadata(trace.current_context_sync().metadata, {"keep": 1, "child": True})

    @trace.instrument(options)
    def parent():
        child()
        assert_metadata(trace.current_context_sync().metadata, {"keep": 1, "drop": 2})

    parent()
    assert trace.current_context_sync().metadata == {}


async def test_host_callback_reentry_context():
    @trace.instrument(trace.context_sync(metadata={"phase": "host"}))
    async def parent():
        async def callback(value):
            assert_metadata(trace.current_context_sync().metadata, {"phase": "callback"})
            observed = await context_baml.current_context()
            assert_metadata(observed.metadata, {"phase": "callback"})
            return value

        assert (
            await baml.call_int_callback(
                callback,
                7,
                _baml={
                    "trace": trace.context_sync(metadata={"phase": "callback"}),
                },
            )
            == 7
        )
        assert_metadata(trace.current_context_sync().metadata, {"phase": "host"})

    await parent()
    assert trace.current_cancel_token() is None


async def test_host_callback_cleanup_retains_context():
    source = CancelToken.new_sync()
    entered = asyncio.Event()
    cleaning = asyncio.Event()
    release = asyncio.Event()
    exited = asyncio.Event()
    failures = []

    @trace.instrument
    async def callback(value):
        active = trace.current_cancel_token()
        assert active is not None
        entered.set()
        try:
            await asyncio.Event().wait()
        finally:
            cleaning.set()
            try:
                await release.wait()
                assert_metadata(trace.current_context_sync().metadata, {"request": 7})
                assert active.is_cancelled_sync() is True
            except Exception as error:
                failures.append(error)
                raise
            finally:
                exited.set()
        return value

    pending = asyncio.create_task(
        baml.call_int_callback(
            callback,
            7,
            _baml={"cancel": source, "trace": trace.context_sync(metadata={"request": 7})},
        )
    )
    try:
        await asyncio.wait_for(entered.wait(), 5)
        source.cancel_sync()
        with pytest.raises(asyncio.CancelledError):
            await pending
        await asyncio.wait_for(cleaning.wait(), 5)
        assert exited.is_set() is False
        assert trace.current_cancel_token() is None
    finally:
        release.set()
    await asyncio.wait_for(exited.wait(), 5)
    assert failures == []


async def test_host_baml_cancellation_remains_live_after_exit():
    source = CancelToken.new_sync()
    source.cancel_sync()
    retained = None

    @trace.instrument
    async def work():
        nonlocal retained
        retained = trace.current_cancel_token()
        assert retained is not None
        assert retained.is_cancelled_sync() is False
        await context_baml.current_context(_baml={"cancel": source})

    with pytest.raises(asyncio.CancelledError):
        await work()
    assert retained is not None
    assert retained.is_cancelled_sync() is True
    assert trace.current_cancel_token() is None


# SDK_PARITY_LINT(skip): covers Python asyncio task and event-loop identity
async def test_async_host_runs_in_calling_task_python_only():
    task = asyncio.current_task()
    loop = asyncio.get_running_loop()

    @trace.instrument
    async def work():
        assert asyncio.current_task() is task
        assert asyncio.get_running_loop() is loop
        await asyncio.sleep(0)
        assert asyncio.current_task() is task
        return 7

    assert await work() == 7


# SDK_PARITY_LINT(skip): covers Python coroutine creation versus first execution
async def test_coroutine_entry_uses_execution_context_python_only():
    @trace.instrument
    async def work():
        return trace.current_context_sync().metadata

    @trace.instrument(trace.context_sync(metadata={"phase": "creator"}))
    def create():
        return work()

    @trace.instrument(trace.context_sync(metadata={"phase": "consumer"}))
    async def consume(coroutine):
        return await coroutine

    coroutine = create()
    assert trace.current_cancel_token() is None
    assert_metadata(await consume(coroutine), {"phase": "consumer"})


async def test_concurrent_host_invocations_isolate_context():
    ready = [asyncio.Event(), asyncio.Event()]
    release = asyncio.Event()

    async def request(index):
        @trace.instrument(trace.context_sync(metadata={"request": index}))
        async def work():
            ready[index].set()
            await release.wait()
            return (await context_baml.current_context()).metadata

        return await work()

    tasks = [asyncio.create_task(request(index)) for index in range(2)]
    try:
        await asyncio.wait_for(asyncio.gather(*(event.wait() for event in ready)), 5)
    finally:
        release.set()
    results = await asyncio.gather(*tasks)
    assert len(results) == 2
    for index, metadata in enumerate(results):
        assert_metadata(metadata, {"request": index})
    assert trace.current_cancel_token() is None


async def test_host_child_outlives_parent():
    release = asyncio.Event()

    @trace.instrument
    async def child():
        await release.wait()
        return (await context_baml.current_context()).metadata

    @trace.instrument(trace.context_sync(metadata={"request": 7}))
    async def parent():
        return asyncio.create_task(child())

    task = await parent()
    assert trace.current_cancel_token() is None
    release.set()
    assert_metadata(await task, {"request": 7})


# SDK_PARITY_LINT(skip): covers Python ContextVar handoff to a thread pool
def test_host_thread_context_handoff_python_only():
    @trace.instrument
    def child():
        return context_baml.current_context_sync().metadata

    @trace.instrument(trace.context_sync(metadata={"request": 7}))
    def parent(pool):
        copied = contextvars.copy_context()
        assert_metadata(pool.submit(copied.run, child).result(timeout=5), {"request": 7})
        assert_metadata(pool.submit(child).result(timeout=5), {})

    with ThreadPoolExecutor(max_workers=1) as pool:
        parent(pool)


def test_host_errors_preserve_identity_and_restore_context():
    failure = ValueError("application failure")

    @trace.instrument(trace.context_sync(metadata={"phase": "child"}))
    def child():
        raise failure

    @trace.instrument(trace.context_sync(metadata={"phase": "parent"}))
    def parent():
        with pytest.raises(ValueError) as caught:
            child()
        assert caught.value is failure
        assert_metadata(trace.current_context_sync().metadata, {"phase": "parent"})

    parent()
    assert trace.current_cancel_token() is None


# SDK_PARITY_LINT(skip): covers Python task cancellation and asynchronous finally cleanup
async def test_host_cancellation_waits_for_cleanup_python_only():
    entered = asyncio.Event()
    cleaning = asyncio.Event()
    release = asyncio.Event()
    exited = asyncio.Event()

    @trace.instrument(trace.context_sync(metadata={"phase": "host"}))
    async def work():
        entered.set()
        try:
            await asyncio.Event().wait()
        finally:
            cleaning.set()
            await release.wait()
            assert_metadata(trace.current_context_sync().metadata, {"phase": "host"})
            exited.set()

    task = asyncio.create_task(work())
    await asyncio.wait_for(entered.wait(), 5)
    task.cancel()
    try:
        await asyncio.wait_for(cleaning.wait(), 5)
        assert not task.done()
        assert not exited.is_set()
    finally:
        release.set()
    with pytest.raises(asyncio.CancelledError):
        await task
    assert exited.is_set()
    assert trace.current_cancel_token() is None


# SDK_PARITY_LINT(skip): covers unsupported Python generator/decorator shapes
def test_host_rejects_unsupported_configuration_python_only():
    def ordinary():
        return 1

    def generator():
        yield 1

    with pytest.raises(trace.TraceUsageError):
        trace.instrument(trace.span_sync().reserve_sync())  # type: ignore
    with pytest.raises(trace.TraceUsageError):
        trace.instrument(generator)
    with pytest.raises(trace.TraceUsageError):
        trace.instrument(ordinary, name="")
    with pytest.raises(trace.TraceUsageError):
        trace.instrument({"metadata": {}})  # type: ignore


def test_host_capture_preserves_application_values():
    class Opaque:
        def __repr__(self):
            raise AssertionError("capture must not call repr")

        def __iter__(self):
            raise AssertionError("capture must not consume an iterator")

    failure = ValueError(Opaque())
    result = Opaque()
    cycle = []
    cycle.append(cycle)

    @trace.instrument(trace.span_sync(inputs=True, output=True, error=True))
    def work(value, default=7):
        assert default == 7
        if value is failure:
            raise failure
        return result

    assert work(cycle) is result
    assert work("x" * 100_000) is result
    assert work("\U0001f600" * 100_000) is result
    with pytest.raises(ValueError) as caught:
        work(failure)
    assert caught.value is failure
    assert trace.current_cancel_token() is None


def test_host_current_exposes_generated_cancel_token():
    @trace.instrument
    def work():
        active = trace.current_cancel_token()
        assert active is not None
        assert active.is_cancelled_sync() is False
        active.cancel_sync()
        assert active.is_cancelled_sync() is True

    work()
    assert trace.current_cancel_token() is None


async def test_callback_marker_context_precedence():
    @trace.instrument(
        trace.context_sync(
            distinct_id="marker", metadata={"stage": "marker", "keep": 1, "remove": 2}
        )
    )
    async def callback(value):
        expected = {"stage": "call", "keep": 1, "caller": True}
        assert trace.current_context_sync().distinct_id == "call"
        assert_metadata(trace.current_context_sync().metadata, expected)
        assert_metadata((await context_baml.current_context()).metadata, expected)
        return value

    assert (
        await baml.call_configured_callback(
            callback,
            7,
            trace.context_sync(
                distinct_id="call", metadata={"stage": "call", "remove": None}
            ),
            _baml={
                "trace": trace.context_sync(
                    distinct_id="caller", metadata={"stage": "caller", "caller": True}
                )
            },
        )
        == 7
    )
    assert trace.current_cancel_token() is None


async def test_callback_marker_adopts_sync_body():
    @trace.instrument(trace.context_sync(metadata={"stage": "marker"}))
    def callback(value):
        assert_metadata(trace.current_context_sync().metadata, {"stage": "call"})
        return value

    assert (
        await baml.call_configured_callback(
            callback, 7, trace.context_sync(metadata={"stage": "call"})
        )
        == 7
    )
    assert trace.current_cancel_token() is None


async def test_callback_marker_defaults_override_inherited_context():
    @trace.instrument(trace.context_sync(metadata={"stage": "marker"}))
    async def callback(value):
        assert_metadata(trace.current_context_sync().metadata, {"stage": "marker", "keep": 1})
        return value

    assert (
        await baml.call_int_callback(
            callback,
            7,
            _baml={
                "trace": trace.context_sync(metadata={"stage": "caller", "keep": 1}),
            },
        )
        == 7
    )
    assert trace.current_cancel_token() is None


async def test_callback_marker_adopts_once_during_recursion():
    stages = []

    @trace.instrument(trace.context_sync(metadata={"stage": "marker"}))
    async def callback(value):
        stages.append(trace.current_context_sync().metadata["stage"])
        if value:
            child = await callback(value - 1)
            assert trace.current_context_sync().metadata["stage"] == "call"
            return child + 1
        return 0

    assert (
        await baml.call_configured_callback(
            callback, 1, trace.context_sync(metadata={"stage": "call"})
        )
        == 1
    )
    assert stages == ["call", "marker"]
    assert trace.current_cancel_token() is None


async def test_callback_marker_only_outer_wrapper_adopts():
    @trace.instrument(trace.context_sync(metadata={"stage": "inner"}))
    async def inner(value):
        assert_metadata(trace.current_context_sync().metadata, {
            "stage": "inner",
            "outer": True,
            "call": True,
        })
        return value

    outer = trace.instrument(trace.context_sync(metadata={"stage": "outer", "outer": True}))(
        inner
    )
    assert (
        await baml.call_configured_callback(
            outer, 7, trace.context_sync(metadata={"stage": "call", "call": True})
        )
        == 7
    )
    assert trace.current_cancel_token() is None


async def test_callback_marker_concurrent_reuse_and_later_direct_call():
    ready = [asyncio.Event(), asyncio.Event()]
    release = asyncio.Event()

    @trace.instrument(trace.context_sync(metadata={"stage": "marker"}))
    async def callback(value):
        if value < 2:
            ready[value].set()
            await release.wait()
        expected = "marker" if value == 2 else value
        assert_metadata(trace.current_context_sync().metadata, {"stage": expected})
        return value

    pending = [
        asyncio.create_task(
            baml.call_configured_callback(
                callback, index, trace.context_sync(metadata={"stage": index})
            )
        )
        for index in range(2)
    ]
    try:
        await asyncio.wait_for(asyncio.gather(*(event.wait() for event in ready)), 5)
    finally:
        release.set()
    assert await asyncio.gather(*pending) == [0, 1]
    assert await callback(2) == 2
    assert trace.current_cancel_token() is None


async def test_callback_third_party_wrapper_is_not_adopted():
    @trace.instrument(trace.context_sync(metadata={"stage": "marker"}))
    async def marked(value):
        assert_metadata(trace.current_context_sync().metadata, {"stage": "marker"})
        return value

    # SDK identity must not follow __wrapped__ or copied marker attributes.
    import functools

    @functools.wraps(marked)
    async def third_party(value):
        assert_metadata(trace.current_context_sync().metadata, {"stage": "call"})
        return await marked(value)

    assert (
        await baml.call_configured_callback(
            third_party, 7, trace.context_sync(metadata={"stage": "call"})
        )
        == 7
    )
    assert trace.current_cancel_token() is None


async def test_unmarked_callback_explicit_context_and_reentry():
    async def callback(value):
        assert_metadata(trace.current_context_sync().metadata, {"stage": "call"})
        child = await context_baml.current_context(
            _baml={"trace": trace.context_sync(metadata={"stage": "child"})}
        )
        assert_metadata(child.metadata, {"stage": "child"})
        assert_metadata(trace.current_context_sync().metadata, {"stage": "call"})
        return value

    assert (
        await baml.call_configured_callback(
            callback, 7, trace.context_sync(metadata={"stage": "call"})
        )
        == 7
    )
    assert trace.current_cancel_token() is None


# SDK_PARITY_LINT(skip): covers Python bound method identity via its exact SDK function
async def test_callback_bound_method_adoption_python_only():
    class Service:
        @trace.instrument(trace.context_sync(metadata={"stage": "marker"}))
        async def callback(self, value):
            assert_metadata(trace.current_context_sync().metadata, {"stage": "call"})
            return value

    assert (
        await baml.call_configured_callback(
            Service().callback, 7, trace.context_sync(metadata={"stage": "call"})
        )
        == 7
    )
    assert trace.current_cancel_token() is None


# SDK_PARITY_LINT(skip): covers Python synchronous BAML entry and inline callback dispatch
def test_callback_marker_sync_entry_python_only():
    @trace.instrument(trace.context_sync(metadata={"stage": "marker"}))
    def callback(value):
        assert_metadata(trace.current_context_sync().metadata, {"stage": "call"})
        return value

    assert (
        baml.call_configured_callback_sync(
            callback, 7, trace.context_sync(metadata={"stage": "call"})
        )
        == 7
    )
    assert trace.current_cancel_token() is None


class CaptureSeverity(str, enum.Enum):
    None_ = "None"
    Low = "Low"


class CountingMeta(type):
    compared = 0

    def __eq__(cls, other):
        CountingMeta.compared += 1
        return NotImplemented

    __hash__ = type.__hash__


class MetaCompared(metaclass=CountingMeta):
    pass


# SDK_PARITY_LINT(skip): checks the Python capture adapter's wire output directly
def test_host_capture_wire_stays_decodable_python_only():
    # A lone surrogate drops only its own string, not the whole observation.
    assert json.loads(_host_capture.capture({"ok": 1, "path": "file\udcff.txt"})) == [
        "map",
        [["ok", ["number", 1]], ["path", ["unavailable"]]],
    ]

    # Depth markers count against the value budget, so the wire stays small.
    nested = [[0] * 255] * 256
    for _ in range(7):
        nested = [nested]
    wire = _host_capture.capture(nested)
    assert len(wire) < 16 * 1024 and '["values"]' in wire

    # Enum captures carry the BAML variant, not a renamed Python member name.
    previous = get_type_map()
    set_type_map(
        BamlTypeMap.from_lazy_entries(
            classes={},
            enums={"user.CaptureSeverity": (__name__, "CaptureSeverity")},
            type_aliases={},
        )
    )
    try:
        assert json.loads(_host_capture.capture(CaptureSeverity.None_)) == [
            "enum",
            "user.CaptureSeverity",
            "None",
        ]
    finally:
        set_type_map(previous)

    # Base-class checks never call an application metaclass's __eq__.
    assert json.loads(_host_capture.capture(MetaCompared())) == ["unavailable"]
    assert CountingMeta.compared == 0


def test_host_instrumented_function_survives_runtime_replacement():
    from baml_bridge import BamlRuntime
    from baml_sdk import _inlinedbaml

    # The options are read once, when the function is instrumented: a call
    # reads nothing of the runtime that built them.
    @trace.instrument(trace.span_sync(output=True))
    def double(value):
        return value * 2

    assert double(2) == 4
    BamlRuntime.initialize_runtime_from_blob(
        _inlinedbaml.BYTECODE, _inlinedbaml.EMBEDDED_BAML_TOML
    )
    assert double(3) == 6
