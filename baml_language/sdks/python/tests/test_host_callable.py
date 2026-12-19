
from __future__ import annotations

import gc
import weakref
from pathlib import Path

import pytest

import baml_bridge.proto as _proto

from baml_bridge import (
    BamlClassInstance,
    BamlPyHandle,
    BamlRuntime,
    BamlTypeMap,
    call_function_sync,
    call_function,
    get_type_map,
    set_type_map,
)
from baml_bridge.baml_py import (
    _live_handle_count,
    _seed_media_handle,
)
from baml_bridge.errors import BamlError, BamlPanic


CALLBACK_BAML = """\
function CallCb(callback: (int) -> string, x: int) -> string {
    callback(x)
}

function CallIntCb(callback: (int) -> int, x: int) -> int {
    callback(x)
}

// Starts its callback, then does what the callback waits for.
function SignalAfterCallbackStarts(callback: (string) -> bool throws never, path: string) -> bool {
    let started = spawn { callback(path) };
    baml.sys.sleep(baml.time.Duration.from_milliseconds(50n));
    baml.fs.write(path, "go");
    await started
}

function ConsumeUnknownCb(callback: (int) -> unknown, x: int) -> int {
    let _ = callback(x);
    x
}

function Collect() -> int {
    baml.sys.collect_garbage();
    0
}

function UnionCbs(callbacks: ((int) -> int throws never)[] | string[]) -> int {
    match (callbacks) {
        let cbs: ((int) -> int throws never)[] => cbs[0](1),
        _ => 0,
    }
}

function AmbiguousCbs(callbacks: ((int) -> int throws never)[] | ((int) -> string throws never)[]) -> int {
    0
}

function TakeUnknown(value: unknown) -> int {
    0
}
"""


_DESCRIPTOR = (
    Path(__file__).resolve().parents[3]
    / "crates"
    / "bridge_encode"
    / "fixtures"
    / "host_callable_program.descriptor"
).read_bytes().strip()


@pytest.fixture(autouse=True, scope="module")
def _program_descriptor():
    previous = get_type_map()
    set_type_map(BamlTypeMap.from_lazy_entries({}, {}, {}, descriptor=_DESCRIPTOR))
    yield
    set_type_map(previous)


def _make_runtime() -> BamlRuntime:
    return BamlRuntime.initialize_runtime(".", {"main.baml": CALLBACK_BAML})


def test_sync_callable_round_trip():
    rt = _make_runtime()

    def cb(x: int) -> str:
        return f"got {x}"

    result = call_function_sync(rt, "CallCb", {"callback": cb, "x": 5})
    assert result.result() == "got 5"


def test_sync_int_callable_round_trip():
    rt = _make_runtime()

    def cb(x: int) -> int:
        return x + 1

    result = call_function_sync(rt, "CallIntCb", {"callback": cb, "x": 41})
    assert result.result() == 42


def test_throwing_callable_surfaces_as_exception():
    rt = _make_runtime()

    def cb(_x: int) -> str:
        raise ValueError("oops")

    with pytest.raises(Exception) as exc_info:
        call_function_sync(rt, "CallCb", {"callback": cb, "x": 1})
    msg = str(exc_info.value)
    assert "oops" in msg or "ValueError" in msg


def test_lambda_round_trip():
    rt = _make_runtime()

    result = call_function_sync(
        rt, "CallCb", {"callback": lambda x: f"lambda-{x}", "x": 12}
    )
    assert result.result() == "lambda-12"


def test_sync_call_keeps_running_while_its_callback_runs(tmp_path: Path):
    import time

    rt = _make_runtime()
    signal = tmp_path / "go"

    def wait_for_signal(path: str) -> bool:
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            if Path(path).exists():
                return True
            time.sleep(0.01)
        return False

    result = call_function_sync(
        rt,
        "SignalAfterCallbackStarts",
        {"callback": wait_for_signal, "path": str(signal)},
    )
    assert result.result() is True


@pytest.mark.xfail(
    reason="host-callable release fires only when the engine GCs the "
    "Object::HostClosure on its heap; one BAML call rarely triggers "
    "the GC heuristic. v1 leaks until the engine collects.",
    strict=False,
)
def test_release_fires_on_drop():
    rt = _make_runtime()

    class CallableObj:
        def __call__(self, x: int) -> str:
            return str(x)

    cb = CallableObj()
    wr = weakref.ref(cb)
    result = call_function_sync(rt, "CallCb", {"callback": cb, "x": 3})
    assert result.result() == "3"
    del cb
    for _ in range(64):
        _ = call_function_sync(rt, "CallCb", {"callback": lambda _x: "", "x": 0})
    gc.collect()
    assert wr() is None, (
        "expected the host callable to be released after BAML drops its HostClosure"
    )


def test_multiple_callables_have_distinct_keys():
    rt = _make_runtime()
    seen = {"a": 0, "b": 0}

    def cb_a(x: int) -> str:
        seen["a"] += 1
        return f"a:{x}"

    def cb_b(x: int) -> str:
        seen["b"] += 1
        return f"b:{x}"

    assert (
        call_function_sync(rt, "CallCb", {"callback": cb_a, "x": 1}).result() == "a:1"
    )
    assert (
        call_function_sync(rt, "CallCb", {"callback": cb_b, "x": 2}).result() == "b:2"
    )
    assert seen == {"a": 1, "b": 1}


def test_async_callable_runs_to_completion():
    rt = _make_runtime()

    async def cb(x: int) -> str:
        import asyncio

        await asyncio.sleep(0)
        return f"async-{x}"

    result = call_function_sync(rt, "CallCb", {"callback": cb, "x": 4})
    assert result.result() == "async-4"


@pytest.mark.asyncio
async def test_async_outer_call_with_sync_callback():
    rt = _make_runtime()

    def cb(x: int) -> str:
        return f"x{x}"

    result = await call_function(rt, "CallCb", {"callback": cb, "x": 9})
    assert result.result() == "x9"


def test_callable_returning_unencodable_breaks_the_contract():
    rt = _make_runtime()

    def cb(_x: int):
        return object()

    with pytest.raises(BamlPanic, match="HostContractViolation") as exc_info:
        call_function_sync(rt, "CallCb", {"callback": cb, "x": 1})
    assert "expected string" in str(exc_info.value)


def test_callable_raising_while_its_result_is_read_raises_that_error():
    rt = _make_runtime()
    raised = RuntimeError("hostile iter")

    class Hostile(list):
        def __iter__(self):
            raise raised

    def cb(_x: int):
        return Hostile()

    with pytest.raises(Exception) as exc_info:
        call_function_sync(rt, "CallCb", {"callback": cb, "x": 1})
    assert exc_info.value is raised


def test_host_result_successful_encode_transfers_capability_clone_to_engine():
    rt = _make_runtime()
    key, handle_type = _seed_media_handle()
    handle = BamlPyHandle(key, handle_type)
    before = _live_handle_count()

    with pytest.raises(BamlPanic, match="string"):
        call_function_sync(
            rt,
            "CallCb",
            {"callback": lambda _x: handle, "x": 7},
        )

    assert _live_handle_count() == before


def test_host_result_encode_failure_releases_capability_clone():
    rt = _make_runtime()
    key, handle_type = _seed_media_handle()
    handle = BamlPyHandle(key, handle_type)
    before = _live_handle_count()

    def cb(_x: int):
        return [handle, object()]

    with pytest.raises(BamlPanic, match="no BAML type"):
        call_function_sync(rt, "ConsumeUnknownCb", {"callback": cb, "x": 1})

    assert _live_handle_count() == before


def test_a_panic_a_callback_raises_stays_that_panic_whatever_it_declares():
    rt = _make_runtime()
    panic = BamlPanic(
        BamlClassInstance(
            class_name="baml.panics.UserPanic", fields={"message": "tripped"}
        ),
        class_name="baml.panics.UserPanic",
    )

    def cb(_x: int) -> int:
        raise panic

    with pytest.raises(BamlPanic) as exc_info:
        call_function_sync(rt, "UnionCbs", {"callbacks": [cb]})
    message = str(exc_info.value)
    assert "UserPanic" in message and "tripped" in message, message
    assert "HostContractViolation" not in message, message


def test_host_throw_encode_failure_releases_capability_clone():
    rt = _make_runtime()
    call_function_sync(rt, "Collect", {})
    gc.collect()
    key, handle_type = _seed_media_handle()
    handle = BamlPyHandle(key, handle_type)
    before = _live_handle_count()

    def cb(_x: int):
        raise BamlError([handle, object()])

    with pytest.raises(BamlPanic, match="HostContractViolation"):
        call_function_sync(rt, "ConsumeUnknownCb", {"callback": cb, "x": 1})

    call_function_sync(rt, "Collect", {})
    gc.collect()
    assert _live_handle_count() == before


def test_union_members_register_only_what_ships():
    from baml_bridge.baml_py import _host_value_registry_len

    rt = _make_runtime()
    call_function_sync(rt, "Collect", {})
    gc.collect()
    before = _host_value_registry_len()

    def cb(x: int) -> int:
        return x

    for _ in range(5):
        assert call_function_sync(rt, "UnionCbs", {"callbacks": [cb]}).result() == 1
    assert _host_value_registry_len() == before + 5
    with pytest.raises(TypeError, match="fits more than one"):
        call_function_sync(rt, "AmbiguousCbs", {"callbacks": [cb]})
    assert _host_value_registry_len() == before + 5
    call_function_sync(rt, "Collect", {})
    gc.collect()
    assert _host_value_registry_len() == before


def test_leaves_nest_under_an_open_slot():
    from baml_bridge.proto import BamlImage

    rt = _make_runtime()
    image = BamlImage.from_url("https://example.com/a.png", None)
    assert call_function_sync(rt, "TakeUnknown", {"value": [image]}).result() == 0
    assert call_function_sync(rt, "TakeUnknown", {"value": {"k": image}}).result() == 0


def test_a_value_nested_deeper_than_the_wire_carries_is_refused_at_once():
    rt = _make_runtime()
    value: object = 1
    for _ in range(200):
        value = [value]
    with pytest.raises(TypeError, match="nested too deeply"):
        call_function_sync(rt, "TakeUnknown", {"value": value})


def test_encode_error_releases_registered_callables():
    from baml_bridge.baml_py import _host_value_registry_len

    rt = _make_runtime()

    def cb(x: int) -> str:
        return str(x)

    before = _host_value_registry_len()
    with pytest.raises(TypeError, match="argument `x`"):
        call_function_sync(rt, "CallCb", {"callback": cb, "x": object()})

    assert _host_value_registry_len() == before


def test_normal_user_exception_is_reraised_and_is_not_a_BamlPanic():
    rt = _make_runtime()
    raised = ValueError("ordinary user error")

    def cb(_x: int) -> str:
        raise raised

    with pytest.raises(Exception) as exc_info:
        call_function_sync(rt, "CallCb", {"callback": cb, "x": 1})

    assert exc_info.value is raised


def test_sdk_panic_wire_envelope_decodes_to_BamlPanic():
    from baml_bridge.errors import BamlError, BamlPanic
    from baml_bridge.cffi.v1 import baml_outbound_pb2

    _make_runtime()

    envelope = baml_outbound_pb2.BamlOutboundResult()
    envelope.panic.value.class_value.name = "baml.panics.SdkPanic"
    msg_field = envelope.panic.value.class_value.fields.add()
    msg_field.key = "message"
    msg_field.value.string_value = "synthetic bridge failure"

    with pytest.raises(BaseException) as exc_info:
        _proto.decode_call_result(envelope.SerializeToString())

    assert isinstance(exc_info.value, BamlPanic), (
        f"expected BamlPanic for a panic-arm envelope, got "
        f"{type(exc_info.value).__name__}"
    )
    assert not isinstance(exc_info.value, BamlError), (
        "BamlPanic must NOT also be a BamlError — they're disjoint"
    )




HOST_VALUE_BAML = """\
function ConsumeUnknownCb(callback: (int) -> unknown, x: int) -> unknown {
    callback(x) catch (e) {
        let thrown: baml.errors.HostCallable => thrown._handle,
        _ => null,
    }
}

function TakeUnknown(value: unknown) -> int {
    0
}

function Collect() -> int {
    baml.sys.collect_garbage();
    0
}
"""


def _host_value_runtime() -> BamlRuntime:
    return BamlRuntime.initialize_runtime(".", {"main.baml": HOST_VALUE_BAML})


def _collect(rt: BamlRuntime) -> None:
    call_function_sync(rt, "Collect", {})
    gc.collect()


def _raising(error: BaseException):
    def callback(_x: int):
        raise error

    return callback


def test_a_returned_host_value_outlives_the_engine_and_goes_back_in():
    from baml_bridge.baml_py import _host_value_registry_len, lookup_host_value

    rt = _host_value_runtime()
    _collect(rt)
    before = _host_value_registry_len()
    error = ValueError("kept")
    handle = call_function_sync(
        rt, "ConsumeUnknownCb", {"callback": _raising(error), "x": 0}
    ).result()
    assert isinstance(handle, BamlPyHandle)
    _collect(rt)
    assert lookup_host_value(handle) is error
    for _ in range(3):
        assert call_function_sync(rt, "TakeUnknown", {"value": handle}).result() == 0
    _collect(rt)
    assert lookup_host_value(handle) is error
    del handle
    _collect(rt)
    assert _host_value_registry_len() == before


def test_a_host_value_decoded_twice_is_the_same_object():
    from baml_bridge.baml_py import _host_value_registry_len, lookup_host_value

    rt = _host_value_runtime()
    _collect(rt)
    before = _host_value_registry_len()
    error = ValueError("one")
    callback = _raising(error)
    first = call_function_sync(
        rt, "ConsumeUnknownCb", {"callback": callback, "x": 0}
    ).result()
    second = call_function_sync(
        rt, "ConsumeUnknownCb", {"callback": callback, "x": 0}
    ).result()
    assert lookup_host_value(first) is error
    assert lookup_host_value(second) is error
    del first, second
    _collect(rt)
    assert _host_value_registry_len() == before


def test_an_outbound_host_value_is_pinned_until_it_is_decoded():
    from baml_bridge.baml_py import (
        _host_value_registry_len,
        lookup_host_value,
        new_function_call,
    )

    rt = _host_value_runtime()
    _collect(rt)
    before = _host_value_registry_len()
    error = ValueError("pinned")
    args = _proto.encode_call_args(
        {"callback": _raising(error), "x": 0},
        new_function_call(),
        function_name="ConsumeUnknownCb",
    )
    result = rt.call_function_sync(args, args.kwargs, args.cancel)
    del args
    _collect(rt)
    rows = _live_handle_count()
    handle = _proto.decode_call_result(result)
    assert _live_handle_count() == rows - 1
    assert lookup_host_value(handle) is error
    del handle
    _collect(rt)
    assert _host_value_registry_len() == before


def test_a_refused_send_of_a_received_key_gives_back_only_its_reference():
    from baml_bridge.baml_py import _host_value_registry_len, lookup_host_value

    rt = _host_value_runtime()
    _collect(rt)
    before = _host_value_registry_len()
    error = ValueError("rolled back")
    handle = call_function_sync(
        rt, "ConsumeUnknownCb", {"callback": _raising(error), "x": 0}
    ).result()
    _collect(rt)
    key, kind = _seed_media_handle()
    _proto._release_wire_handle(key)
    stale = BamlPyHandle(key, kind)
    for _ in range(3):
        with pytest.raises(RuntimeError, match="invalid handle"):
            call_function_sync(rt, "TakeUnknown", {"value": [handle, stale]})
        assert _host_value_registry_len() == before + 1
    assert lookup_host_value(handle) is error
    assert call_function_sync(rt, "TakeUnknown", {"value": handle}).result() == 0
    del handle
    _collect(rt)
    assert _host_value_registry_len() == before
