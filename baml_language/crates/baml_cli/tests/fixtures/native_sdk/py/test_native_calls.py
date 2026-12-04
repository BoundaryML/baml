"""End to end: calls beyond plain values (calls.baml). Python functions BAML
calls back, BAML function values, handles, methods, deadlines, failures
nobody awaited."""

import asyncio
import gc
import json
import threading
import time

import pytest

import baml_sdk as s
from baml_sdk import Address, Counter, MyError, Person
from baml_sdk._baml_native import (
    BamlError, BamlPanic, BamlTimeoutError, release, set_unhandled_spawn_error_handler,
)

ADA = Person(name="Ada", age=36, tags=[], address=Address(street="x", zip=1), nick=None)


def stats():
    from baml_sdk import _baml_native as rt
    import ctypes

    lib = rt.ensure().lib
    lib.baml_lib_stats.restype = ctypes.c_size_t
    lib.baml_lib_stats.argtypes = [ctypes.c_char_p, ctypes.c_size_t]
    n = lib.baml_lib_stats(None, 0)
    buf = ctypes.create_string_buffer(n + 256)
    n = lib.baml_lib_stats(buf, n + 256)
    return json.loads(buf.raw[:n])


def until(cond, seconds=20.0):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if cond():
            return True
        s.churn_sync(20_000)
        s.collect_sync()
        time.sleep(0.01)
    return cond()


# -- host functions ---------------------------------------------------------------


def test_a_python_function_is_called_back_sync_and_async():
    assert s.apply_sync(lambda x: x * 3, 14) == 42
    assert s.apply_person_sync(lambda p: p.model_copy(update={"name": p.name + "!"}), ADA) == "Ada!"
    assert asyncio.run(s.apply(lambda x: x + 1, 1)) == 2

    async def slow(x):
        await asyncio.sleep(0.01)
        return x * 10

    # A coroutine function: awaited on the call's loop (async), or run on a
    # loop of its own (sync).
    assert asyncio.run(s.apply(slow, 4)) == 40
    assert s.apply_sync(slow, 5) == 50


def test_sync_callbacks_run_on_the_calling_thread_and_async_ones_on_its_loop():
    me = threading.get_ident()
    assert s.apply_sync(lambda x: threading.get_ident() == me and x, 3) == 3

    async def main():
        loop = asyncio.get_running_loop()

        def cb(x):
            assert asyncio.get_running_loop() is loop
            return x

        return await s.apply(cb, 9)

    assert asyncio.run(main()) == 9


def test_callbacks_reenter_baml():
    # sync inside sync, async inside async, sync inside async.
    assert s.apply_sync(lambda x: s.apply_sync(lambda y: y * 2, x) + 1, 5) == 11

    async def inner(x):
        return await s.apply(lambda y: y + 100, x)

    assert asyncio.run(s.apply(inner, 1)) == 101
    assert asyncio.run(s.apply(lambda x: s.echo_int_sync(x) * 2, 4)) == 8


def test_a_callback_called_many_times_and_from_many_concurrent_calls():
    assert s.call_many_sync(lambda i: i, 2000) == sum(range(2000))
    seen = []

    def cb(i):
        seen.append(i)
        return 1

    async def main():
        return await asyncio.gather(*(s.call_many(cb, 100) for _ in range(50)))

    assert asyncio.run(main()) == [100] * 50
    assert len(seen) == 5000


def test_a_callback_from_a_spawned_task_and_after_the_call_returned():
    assert s.call_in_task_sync(lambda x: x + 1, 1) == 2
    assert asyncio.run(s.call_in_task(lambda x: x + 2, 1)) == 3
    got = threading.Event()
    box = []

    def later(ms):
        box.append(ms)
        got.set()
        return 0

    assert s.call_later_sync(later, 20) == 0
    assert got.wait(20), "the callback of a task that outlived its sync call never ran"
    assert box == [20]

    async def main():
        loop = asyncio.get_running_loop()
        ev = asyncio.Event()

        def cb(ms):
            assert asyncio.get_running_loop() is loop
            ev.set()
            return 0

        assert await s.call_later(cb, 20) == 0
        await asyncio.wait_for(ev.wait(), 20)

    asyncio.run(main())


def test_a_callback_that_raises():
    raised = ValueError("nope")

    def boom(x):
        raise raised

    # Uncaught, the caller gets the same exception object, sync and async,
    # with the callback's type declaring no throws or HostCallable.
    with pytest.raises(ValueError) as e:
        s.apply_sync(boom, 1)
    assert e.value is raised
    with pytest.raises(ValueError) as e:
        asyncio.run(s.apply(boom, 1))
    assert e.value is raised
    with pytest.raises(ValueError) as e:
        s.pass_host_error_sync(boom, 1)
    assert e.value is raised

    # Caught in BAML as baml.errors.HostCallable, with the Python class name.
    assert s.call_catch_host_sync(boom, 1) == "caught ValueError: nope"
    assert asyncio.run(s.call_catch_host(boom, 2)) == "caught ValueError: nope"
    assert s.call_catch_host_sync(lambda x: x, 3) == "ok 3"

    # Under `throws never`, or a wrong result, a contract violation, as today.
    with pytest.raises(BamlPanic) as p:
        s.apply_never_sync(boom, 1)
    assert p.value.class_name == "baml.panics.HostContractViolation"
    with pytest.raises(BamlPanic) as p:
        s.apply_sync(lambda x: "not an int", 1)
    assert p.value.class_name == "baml.panics.HostContractViolation"

    # A BamlError of the declared throws type is thrown into BAML code.
    def typed(x):
        raise BamlError(MyError(code=x, message="m"))

    assert s.call_catch_sync(typed, 4) == "caught 4"
    assert asyncio.run(s.call_catch(typed, 5)) == "caught 5"
    assert s.call_catch_sync(lambda x: x, 6) == "ok 6"
    # Usable afterwards, and the exceptions' host values are let go once
    # BAML drops them.
    assert s.apply_sync(lambda x: x, 7) == 7
    from baml_sdk import _baml_native as rt

    st = rt.ensure()
    assert until(lambda: (st.drain(None), len(st.host_values))[1] == 0)


def test_cancelling_a_call_during_its_callback():
    async def main():
        entered, exited = asyncio.Event(), asyncio.Event()

        async def cb(x):
            entered.set()
            try:
                await asyncio.Event().wait()
            finally:
                exited.set()

        task = asyncio.create_task(s.apply(cb, 1))
        await asyncio.wait_for(entered.wait(), 10)
        task.cancel()
        with pytest.raises(asyncio.CancelledError):
            await task
        await asyncio.wait_for(exited.wait(), 10)
        assert await s.apply(lambda x: x, 2) == 2

    asyncio.run(main())


def test_a_deadline_during_a_callback():
    async def slow(x):
        await asyncio.sleep(2)
        return x

    t = time.perf_counter()
    with pytest.raises(asyncio.CancelledError) as e:
        asyncio.run(s.apply(slow, 1, _baml={"timeout_ms": 50}))
    assert isinstance(e.value.reason, BamlTimeoutError)
    with pytest.raises(BamlTimeoutError):
        s.nap_then_apply_sync(lambda x: x, 5000, _baml={"timeout_ms": 50})
    assert time.perf_counter() - t < 1.9


def test_host_functions_are_released_when_baml_drops_them():
    from baml_sdk import _baml_native as rt

    st = rt.ensure()
    before = len(st.host_fns)
    for i in range(200):
        assert s.apply_sync(lambda x, i=i: x + i, 1) == 1 + i
    # Each call passed a new function; once BAML's collector frees the
    # closures, the library says so and the Python functions are let go.
    assert until(lambda: (st.drain(None), len(st.host_fns))[1] < before + 50)


# -- function values -----------------------------------------------------------------


def test_function_values_are_called_sync_and_async_and_passed_back():
    add = s.make_adder_sync(10)
    assert add.call_sync(5) == 15
    assert asyncio.run(add(1)) == 11
    assert s.apply_sync(add, 7) == 17
    greet = s.make_greeter_sync("hi")
    assert greet.call_sync("ada", 2) == "hi ada;hi ada;"
    assert greet.call_sync(times=1, name="bo") == "hi bo;"
    with pytest.raises(TypeError):
        greet.call_sync("x", times=1, name="y")
    handles = stats()["handles"]
    del add, greet
    gc.collect()
    assert stats()["handles"] <= handles - 2


# -- handles -------------------------------------------------------------------------


def test_values_that_cross_as_handles():
    h = s.make_holder_sync(lambda x: x + 1)
    assert isinstance(h, s.Holder)
    assert s.holder_run_sync(h, 41) == 42
    assert asyncio.run(s.holder_run(h, 1)) == 2

    t = s.new_token_sync()
    assert not s.token_fired_sync(t)
    s.fire_token_sync(t)
    assert s.token_fired_sync(t)

    # A handle released while a call uses it: the call holds its own
    # reference; the released value cannot be sent again.
    d = s.make_duration_sync(30)

    async def main():
        task = asyncio.create_task(s.nap_for(d))
        await asyncio.sleep(0)
        release(d)
        gc.collect()
        return await task

    assert asyncio.run(main()) == "slept"
    with pytest.raises(TypeError, match="closed"):
        s.nap_for_sync(d)
    # One built in Python has no handle to send.
    from baml_sdk.baml.time import Duration

    with pytest.raises(TypeError, match="only a value the library returned"):
        s.nap_for_sync(Duration(field_nanoseconds=5))
    handles = stats()["handles"]
    del h, t
    gc.collect()
    assert stats()["handles"] <= handles - 2


# -- methods ---------------------------------------------------------------------------


def test_methods():
    c = Counter.zero_sync()
    assert isinstance(c, Counter) and c.n == 0
    assert c.bump_sync(2).bump_sync(by=3).n == 5
    assert asyncio.run(Counter(n=3).wait_and_read(5)) == 3
    assert asyncio.run(Counter.zero()).n == 0


# -- unions, panics, failures nobody awaited -------------------------------------------


def test_unions_of_two_list_members_pick_as_today():
    assert s.pick_lists_sync([1]) == [1] and s.pick_lists_sync(["a"]) == ["a"]
    with pytest.raises(TypeError):
        s.pick_lists_sync([])


def test_a_runtime_panic_has_its_class():
    with pytest.raises(BamlPanic) as e:
        s.divide_sync(1, 0)
    assert e.value.class_name == "baml.panics.DivisionByZero"


def test_failures_nobody_awaited_go_to_the_handler():
    seen = []
    previous = set_unhandled_spawn_error_handler(lambda error, cancelled: seen.append((error, cancelled)))
    try:
        assert s.fail_unawaited_sync(9) == 0
        assert until(lambda: (s.collect_sync(), seen)[1] != [])
        error, cancelled = seen[0]
        assert isinstance(error, BamlError) and error.value.code == 9 and not cancelled
    finally:
        set_unhandled_spawn_error_handler(previous)
