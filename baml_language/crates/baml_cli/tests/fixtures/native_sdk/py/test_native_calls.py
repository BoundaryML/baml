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
from baml_sdk.baml import cancellation_reason
from baml_sdk import Address, Counter, MyError, Person
from baml_sdk._baml_native import (
    BamlCancelledError, BamlError, BamlPanic, BamlTimeoutError, release, set_unhandled_spawn_error_handler,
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
        asyncio.run(s.churn(20_000))
        asyncio.run(s.collect())
        time.sleep(0.01)
    return cond()


# -- host functions ---------------------------------------------------------------


def test_a_python_function_is_called_back():
    async def main():
        assert await s.apply(lambda x: x * 3, 14) == 42
        assert await s.apply_person(lambda p: p.model_copy(update={"name": p.name + "!"}), ADA) == "Ada!"
        assert await s.apply(lambda x: x + 1, 1) == 2

        async def slow(x):
            await asyncio.sleep(0.01)
            return x * 10

        # A coroutine function: awaited on the call's loop.
        assert await s.apply(slow, 4) == 40
        assert await s.apply(slow, 5) == 50

    asyncio.run(main())


def test_callbacks_run_on_the_calling_loop():
    async def main():
        loop = asyncio.get_running_loop()

        def cb(x):
            assert asyncio.get_running_loop() is loop
            return x

        return await s.apply(cb, 9)

    assert asyncio.run(main()) == 9


def test_callbacks_reenter_baml():
    async def inner(x):
        return await s.apply(lambda y: y + 100, x)

    assert asyncio.run(s.apply(inner, 1)) == 101

    async def double_then_add(x):
        return await s.apply(lambda y: y * 2, x) + 1

    assert asyncio.run(s.apply(double_then_add, 5)) == 11


def test_a_callback_called_many_times_and_from_many_concurrent_calls():
    assert asyncio.run(s.call_many(lambda i: i, 2000)) == sum(range(2000))
    seen = []

    def cb(i):
        seen.append(i)
        return 1

    async def main():
        return await asyncio.gather(*(s.call_many(cb, 100) for _ in range(50)))

    assert asyncio.run(main()) == [100] * 50
    assert len(seen) == 5000


def test_a_callback_from_a_spawned_task_and_after_the_call_returned():
    assert asyncio.run(s.call_in_task(lambda x: x + 1, 1)) == 2
    assert asyncio.run(s.call_in_task(lambda x: x + 2, 1)) == 3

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

    async def main():
        # Uncaught, the caller gets the same exception object,
        # with the callback's type declaring no throws or HostCallable.
        with pytest.raises(ValueError) as e:
            await s.apply(boom, 1)
        assert e.value is raised
        with pytest.raises(ValueError) as e:
            await s.pass_host_error(boom, 1)
        assert e.value is raised

        # Caught in BAML as baml.errors.HostCallable, with the Python class name.
        # The message is the exception's display with its class name, as today.
        assert await s.call_catch_host(boom, 1) == "caught ValueError: ValueError: nope"
        assert await s.call_catch_host(boom, 2) == "caught ValueError: ValueError: nope"
        assert await s.call_catch_host(lambda x: x, 3) == "ok 3"

        # Under `throws never`, or a wrong result, a contract violation, as today.
        with pytest.raises(BamlPanic) as p:
            await s.apply_never(boom, 1)
        assert p.value.class_name == "baml.panics.HostContractViolation"
        with pytest.raises(BamlPanic) as p:
            await s.apply(lambda x: "not an int", 1)
        assert p.value.class_name == "baml.panics.HostContractViolation"

        # A BamlError of the declared throws type is thrown into BAML code.
        def typed(x):
            raise BamlError(MyError(code=x, message="m"))

        assert await s.call_catch(typed, 4) == "caught 4"
        assert await s.call_catch(typed, 5) == "caught 5"
        assert await s.call_catch(lambda x: x, 6) == "ok 6"
        # Usable afterwards, and the exceptions' host values are let go once
        # BAML drops them.
        assert await s.apply(lambda x: x, 7) == 7

    asyncio.run(main())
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
    assert isinstance(cancellation_reason(e.value), BamlTimeoutError)
    with pytest.raises(asyncio.CancelledError) as e2:
        asyncio.run(s.nap_then_apply(lambda x: x, 5000, _baml={"timeout_ms": 50}))
    assert isinstance(cancellation_reason(e2.value), BamlTimeoutError)
    assert time.perf_counter() - t < 1.9


def test_host_functions_are_released_when_baml_drops_them():
    from baml_sdk import _baml_native as rt

    st = rt.ensure()
    before = len(st.host_fns)

    async def main():
        for i in range(200):
            assert await s.apply(lambda x, i=i: x + i, 1) == 1 + i

    asyncio.run(main())
    # Each call passed a new function; once BAML's collector frees the
    # closures, the library says so and the Python functions are let go.
    assert until(lambda: (st.drain(None), len(st.host_fns))[1] < before + 50)


# -- refused arguments ---------------------------------------------------------------


def test_a_refused_argument_says_where():
    # Values pydantic did not check (set after validation): the SDK refuses
    # them while it encodes, and names the parameter and the path in it.
    bad = Person(name="Ada", age=36, tags=["a", "b"], address=Address(street="x", zip=1), nick=None)
    bad.tags[1] = 7
    with pytest.raises(TypeError, match=r"birthday: invalid argument: p\.tags\[1\]: expected str, got int 7$"):
        asyncio.run(s.birthday(bad))
    deep = ADA.model_copy(update={"address": Address.model_construct(street="x", zip="1")})
    with pytest.raises(TypeError, match=r"invalid argument: p\.address\.zip: expected int, got str '1'$"):
        asyncio.run(s.birthday(deep))
    with pytest.raises(TypeError, match=r"invalid argument: words\[2\]: expected str, got int 3$"):
        asyncio.run(s.counts(["a", "b", 3]))
    # The second of two parameters, and a value that is wrong as a whole.
    with pytest.raises(TypeError, match=r"invalid argument: b: expected int, got str 'x'$"):
        asyncio.run(s.divide(1, "x"))
    with pytest.raises(TypeError, match=r"invalid argument: p: Person requires field 'tags'$"):
        asyncio.run(s.birthday({"name": "Ada", "age": 1, "address": {"street": "x", "zip": 1}, "nick": None}))


# -- function values -----------------------------------------------------------------


def test_function_values_are_called_sync_and_async_and_passed_back():
    add = asyncio.run(s.make_adder(10))
    assert add.call_sync(5) == 15
    assert asyncio.run(add(1)) == 11
    assert asyncio.run(s.apply(add, 7)) == 17
    greet = asyncio.run(s.make_greeter("hi"))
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
    # A callback kept in a function value BAML returned (a handle).
    h = asyncio.run(s.make_holder(lambda x: x + 1))
    assert callable(h)
    assert asyncio.run(s.holder_run(h, 41)) == 42
    assert asyncio.run(s.holder_run(h, 1)) == 2

    t = asyncio.run(s.new_token())
    assert not asyncio.run(s.token_fired(t))
    asyncio.run(s.fire_token(t))
    assert asyncio.run(s.token_fired(t))

    # A handle released while a call uses it: the call holds its own
    # reference; the released value cannot be sent again.
    d = asyncio.run(s.new_token())

    async def main():
        task = asyncio.create_task(s.token_fired(d))
        await asyncio.sleep(0)
        release(d)
        gc.collect()
        return await task

    assert asyncio.run(main()) is False
    with pytest.raises(TypeError, match="closed"):
        asyncio.run(s.token_fired(d))
    # A time value is a plain class: one built in Python crosses too.
    from baml_sdk.baml.time import Duration

    assert asyncio.run(s.nap_for(Duration(field_nanoseconds=5))) == "slept"
    handles = stats()["handles"]
    del h, t
    gc.collect()
    assert stats()["handles"] <= handles - 2


# -- methods ---------------------------------------------------------------------------


def test_methods():
    async def main():
        assert not hasattr(Counter, "zero_sync")
        assert not hasattr(Counter, "bump_sync")
        c = await Counter.zero()
        assert isinstance(c, Counter) and c.n == 0
        assert (await (await c.bump(2)).bump(by=3)).n == 5
        assert await Counter(n=3).wait_and_read(5) == 3

    asyncio.run(main())


# -- unions, panics, failures nobody awaited -------------------------------------------


def test_unions_of_two_list_members_pick_as_today():
    assert asyncio.run(s.pick_lists([1])) == [1] and asyncio.run(s.pick_lists(["a"])) == ["a"]
    with pytest.raises(TypeError):
        asyncio.run(s.pick_lists([]))


def test_a_runtime_panic_has_its_class():
    with pytest.raises(BamlPanic) as e:
        asyncio.run(s.divide(1, 0))
    assert e.value.class_name == "baml.panics.DivisionByZero"


def test_failures_nobody_awaited_go_to_the_handler():
    seen = []
    previous = set_unhandled_spawn_error_handler(lambda error, cancelled: seen.append((error, cancelled)))
    try:
        assert asyncio.run(s.fail_unawaited(9)) == 0
        assert until(lambda: seen != [])
        error, cancelled = seen[0]
        assert isinstance(error, BamlError) and error.value.code == 9 and not cancelled
    finally:
        set_unhandled_spawn_error_handler(previous)


# -- handles inside function types, unknown and thrown values -----------------


def test_a_handle_as_a_callback_argument_and_result():
    from baml_sdk.baml.time import Duration

    seen = []

    def cb(d, n):
        seen.append(d)
        return n

    async def main():
        assert await s.cb_dur(cb, 5) == 42
        assert all(isinstance(d, Duration) for d in seen)
        # The callback's argument can be passed back, inside the callback too.
        async def cb_nap(d, n):
            return len(await s.nap_for(d)) + n

        assert await s.cb_dur(cb_nap, 6) == 47
        # An identity callback returns the handle it was given.
        assert await s.cb_dur_back(lambda d: d, 8) == "slept"

        async def cb_make(d):
            return await s.make_duration(1)

        assert await s.cb_dur_back(cb_make, 8) == "slept"
        assert await s.cb_dur_list(lambda ds: len(ds) if all(isinstance(d, Duration) for d in ds) else -1, 3) == 2

    asyncio.run(main())


def test_a_handle_in_a_function_value():
    from baml_sdk.baml.time import Duration

    async def main():
        d = (await s.mk_dur_fn()).call_sync(3)
        assert isinstance(d, Duration) and await s.nap_for(d) == "slept"
        pair = await (await s.mk_dur_pair_fn())(3)
        assert isinstance(pair[0], Duration) and pair[1] == 7
        nap = await s.mk_nap_fn()
        assert nap.call_sync(await s.make_duration(2), 9) == 9
        assert await nap(d, 10) == 10

    asyncio.run(main())


def test_a_handle_through_unknown_and_thrown():
    from baml_sdk.baml.time import Duration

    async def main():
        d = await s.dur_in_unknown(4)
        assert isinstance(d, Duration) and await s.nap_for(d) == "slept"
        assert await s.nap_unknown(d) == "got"
        # A plain class: one built in Python crosses too.
        assert await s.nap_unknown(Duration(field_nanoseconds=5)) == "got"
        with pytest.raises(BamlError) as e:
            await s.throw_dur(5)
        assert isinstance(e.value.value, Duration) and await s.nap_for(e.value.value) == "slept"

    asyncio.run(main())


def test_a_panic_passes_through_a_callback():
    # A BAML panic inside a callback (a nested call that panicked) stays that
    # panic, whatever the callback's throws type, and BAML code cannot catch it.
    async def inner(x):
        return await s.do_panic("inner")

    async def main():
        for f in (s.apply, s.apply_never, s.call_catch_host):
            with pytest.raises(BamlPanic) as p:
                await f(inner, 1)
            assert p.value.class_name == "baml.panics.UserPanic", f

    asyncio.run(main())


def test_a_runtime_panic_passes_through_a_callback():
    # A runtime panic arrives in the tag 13 form; sent back unchanged, the
    # outer call ends with the same panic.
    async def inner(x):
        return await s.divide(1, 0)

    async def main():
        for f in (s.apply, s.apply_never, s.call_catch_host):
            with pytest.raises(BamlPanic) as p:
                await f(inner, 1)
            assert p.value.class_name == "baml.panics.DivisionByZero", f

    asyncio.run(main())


def test_a_panic_built_in_python_is_thrown_as_its_value():
    # As today: a BamlPanic a callback builds itself (not one a nested BAML
    # call raised) is thrown as its value, against the declared throws type.
    def boom(x):
        raise BamlPanic("p")

    async def main():
        with pytest.raises(BamlError) as e:
            await s.apply(boom, 1)
        assert e.value.value == "p"
        with pytest.raises(BamlPanic) as p:
            await s.apply_never(boom, 1)
        assert p.value.class_name == "baml.panics.HostContractViolation"

    asyncio.run(main())


def test_callback_failures_as_today():
    # A result that cannot be written at all is a contract violation.
    bad = Person.model_construct(name=1, age="x", tags=[], address=None, nick=None)

    async def main():
        with pytest.raises(BamlPanic) as p:
            await s.apply_person(lambda q: bad, ADA)
        assert p.value.class_name == "baml.panics.HostContractViolation"
        with pytest.raises(BamlPanic) as p:
            await s.cb_map(lambda m: {1: 2}, {"a": 1})
        assert p.value.class_name == "baml.panics.HostContractViolation"
        # BamlError(None) is a host error, as today.
        def none_error(x):
            raise BamlError(None)

        assert (await s.call_catch_host(none_error, 1)).startswith("caught BamlError: ")

        # An async callback that raises CancelledError itself: a host error BAML
        # code catches (only a cancelled task cancels the call).
        async def raises_cancelled(x):
            raise asyncio.CancelledError("mine")

        assert await s.call_catch_host(raises_cancelled, 1) == "caught CancelledError: CancelledError: mine"
        # Classes are not callbacks, as today.
        for cls in (int, str, bool):
            with pytest.raises(TypeError):
                await s.apply(cls, 3)

    asyncio.run(main())


def test_function_value_argument_errors_as_today():
    greet = asyncio.run(s.make_greeter("hi"))
    with pytest.raises(BamlError) as e:
        greet.call_sync("ada")
    assert e.value.class_name == "baml.errors.InvalidArgument"


def test_handle_objects_copy_and_print():
    import copy
    import pickle

    async def main():
        t = await s.new_token()
        assert not await s.token_fired(copy.deepcopy(t))
        assert not await s.token_fired(copy.copy(t))
        with pytest.raises(TypeError, match="cannot be pickled"):
            pickle.dumps(t)
        assert repr(t) == "<CancelToken>"
        # A time value is a plain class now: it pickles.
        d = await s.make_duration(5)
        assert pickle.loads(pickle.dumps(d)) == d

    asyncio.run(main())


# -- union positions: tag 16 ---------------------------------------------------


def test_empty_list_and_map_under_two_members():
    # Today the library sends these plain; with tag 16 it names the member.
    # Either way: a callback argument and a function value's result.
    seen = []

    def cb(xs, m):
        seen.append((xs, m))
        return len(xs) + len(m)

    async def acb(xs, m):
        seen.append((xs, m))
        return 0

    async def main():
        assert await s.cb_union_empty(cb, False) == 0
        assert await s.cb_union_empty(cb, True) == 3
        await s.cb_union_empty(acb, False)
        assert seen == [([], {}), ([1, 2], {"a": 1}), ([], {})]
        assert (await s.mk_union_list_fn()).call_sync(False) == []
        assert (await s.mk_union_list_fn()).call_sync(True) == [1, 2]
        assert (await s.mk_union_map_fn()).call_sync(False) == {}
        assert await (await s.mk_union_map_fn())(True) == {"a": 1}

    asyncio.run(main())


def test_tag_16_reads_the_member_typed_form():
    """The bytes the library will send at a union position: tag 16, the
    member index into describe's flat member list, the member's typed form;
    read against the declared type of a callback's parameter and of a
    function value's result (before the library sends them)."""
    import struct

    from baml_sdk import _baml_native as rt

    st = rt.ensure()

    def is_lists(t):
        return t.get("kind") == "union" and all(m.get("kind") == "list" for m in t["members"])

    def is_maps(t):
        return t.get("kind") == "union" and all(m.get("kind") == "map" for m in t["members"])

    cb_spec = next(k for k, t in st.fn_types.items() if len(t["params"]) == 2 and is_lists(t["params"][0]) and is_maps(t["params"][1]))
    lst_spec = next(k for k, t in st.fn_types.items() if is_lists(t["returns"]))
    map_spec = next(k for k, t in st.fn_types.items() if is_maps(t["returns"]))
    ft = st.fn_types[cb_spec]
    li = next(i for i, m in enumerate(ft["params"][0]["members"]) if m["of"]["kind"] == "int")
    mi = next(i for i, m in enumerate(ft["params"][1]["members"]) if m["value"]["kind"] == "int")
    u32 = lambda n: struct.pack("<I", n)  # noqa: E731
    i64 = lambda n: struct.pack("<q", n)  # noqa: E731
    empty_list = b"\x10" + u32(li) + u32(0)
    empty_map = b"\x10" + u32(mi) + u32(0)
    full_list = b"\x10" + u32(li) + u32(2) + i64(1) + i64(2)
    full_map = b"\x10" + u32(mi) + u32(1) + u32(1) + b"a" + i64(5)

    args = st._host_args(u32(2) + empty_list + empty_map, cb_spec)
    assert args == [[], {}]
    args = st._host_args(u32(2) + full_list + full_map, cb_spec)
    assert args == [[1, 2], {"a": 5}]
    # The plain form is still read.
    plain = b"\x07" + u32(0) + b"\x08" + u32(0)
    assert st._host_args(u32(2) + plain, cb_spec) == [[], {}]

    lt = st.fn_types[lst_spec]["returns"]
    mt = st.fn_types[map_spec]["returns"]
    li2 = next(i for i, m in enumerate(lt["members"]) if m["of"]["kind"] == "int")
    mi2 = next(i for i, m in enumerate(mt["members"]) if m["value"]["kind"] == "int")
    assert st.fn_result(lst_spec)(b"\x10" + u32(li2) + u32(0)) == []
    assert st.fn_result(lst_spec)(b"\x10" + u32(li2) + u32(1) + i64(9)) == [9]
    assert st.fn_result(map_spec)(b"\x10" + u32(mi2) + u32(0)) == {}
    # Not a union position: tag 16 is refused.
    with pytest.raises(ValueError):
        st.decode_at({"kind": "int"}, b"\x10" + u32(0) + i64(1), 0)


def test_function_value_thrown_union_names_its_member():
    # The thrown value of a call through a function value whose throws type
    # is a union comes in the member form; read against the declared type.
    f = asyncio.run(s.mk_throw_union_fn())
    with pytest.raises(BamlError) as e:
        f.call_sync(0)
    assert isinstance(e.value.value, MyError) and e.value.value.code == 4
    with pytest.raises(BamlError) as e:
        asyncio.run(f(1))
    assert getattr(e.value.value, "why") == "fv"


def test_function_types_that_differ_only_in_member_order():
    # Each function type is read with the member order of its own site: the
    # library names a union member by its index there (tag 16).
    seen = []

    def cb(m):
        seen.append(dict(m))
        return 1

    async def main():
        assert await s.order_ab(cb) == 2
        assert await s.order_ba(cb) == 2
        assert await s.order_ab(cb) == 2
        assert seen == [{"k": 1}, {"s": "v"}, {"k": 2}, {"s": "w"}, {"k": 1}, {"s": "v"}]
        assert dict((await s.order_fab()).call_sync(True)) == {"k": 1}
        assert dict((await s.order_fab()).call_sync(False)) == {"s": "v"}
        assert dict((await s.order_fba()).call_sync(True)) == {"k": 2}
        assert dict(await (await s.order_fba())(False)) == {"s": "w"}

    asyncio.run(main())


def test_a_changed_panic_is_sent_as_changed():
    # A nested panic the callback changed before re-raising it is no longer
    # that panic: as today, it is thrown as a value.
    async def cb(x):
        try:
            await s.do_panic("inner")
        except BamlPanic as p:
            p.args = ("changed",)
            p._value = "changed"
            raise

    with pytest.raises(BamlError) as e:
        asyncio.run(s.apply(cb, 1))
    assert e.value.value == "changed"


def test_an_exception_whose_class_has_no_usable_name():
    # The caller gets the same object back and BAML reads a message (today's
    # back end panicked here and lost the object).
    class Meta(type):
        def __getattribute__(cls, k):
            if k in ("__qualname__", "__name__"):
                raise RuntimeError("no name")
            return super().__getattribute__(k)

    class NoName(Exception, metaclass=Meta):
        pass

    err = NoName("z")

    def cb(x):
        raise err

    async def main():
        assert await s.call_catch_host(cb, 1) == "caught <unknown exception type>: <unknown exception type>: z"
        with pytest.raises(NoName) as e:
            await s.pass_host_error(cb, 1)
        assert e.value is err

    asyncio.run(main())


def test_a_nested_error_outside_the_callback_throws_type_is_a_contract_violation():
    # As today: a callback lets through a BamlError whose value its declared
    # throws type (HostCallable) does not hold: an uncatchable panic, not a
    # host error BAML code could catch.
    async def cb(x):
        return await s.throw_my_error(1)

    with pytest.raises(BamlPanic) as e:
        asyncio.run(s.call_catch_host(cb, 1))
    assert e.value.class_name == "baml.panics.HostContractViolation"


def test_an_error_forwarded_through_a_callback_names_the_member_at_the_callbacks_site():
    # throw_order.baml: the nested function throws OrdB | OrdA (int | float),
    # the callback declares OrdA | OrdB (float | int). The SDK re-encodes the
    # decoded value against the callback's throws type, so BAML gets the
    # member at the callback's site. Expected values from today's back end.
    async def ord_cb(x):
        return await s.ord_inner(x)

    async def ord_num_cb(x):
        return await s.ord_num_inner(x)

    async def main():
        assert await s.ord_outer(ord_cb, 0) == "OrdA x"
        assert await s.ord_outer(ord_cb, 1) == "OrdB 7"
        for k, want in ((0, "int 3"), (1, "float 2.5"), (2, "float 2.0")):
            assert await s.ord_num_outer(ord_num_cb, k) == want, (k, want)

    asyncio.run(main())


def test_a_forwarded_member_the_callbacks_throws_union_lacks_is_a_contract_violation():
    async def ord_cb(x):
        return await s.ord_inner(x)

    async def main():
        assert await s.ord_lacks_outer(ord_cb, 0) == "OrdA x"
        with pytest.raises(BamlPanic) as e:
            await s.ord_lacks_outer(ord_cb, 1)
        assert e.value.class_name == "baml.panics.HostContractViolation"

    asyncio.run(main())


# -- cancel tokens (`_baml={"cancel": token}`) ----------------------------------


def test_cancel_tokens_are_the_librarys_own():
    # `baml.spawn.CancelToken` is bound from the library's describe: made,
    # fired and read from Python, and the same object as BAML code's.
    from baml_sdk.baml.spawn import CancelToken

    async def main():
        t = await CancelToken.new()
        assert await t.is_cancelled() is False
        assert await s.token_fired(t) is False
        assert await t.cancel() == 1
        assert await t.cancel() == 0
        assert await s.token_fired(t) is True
        u = await s.new_token()
        assert isinstance(u, CancelToken) and await u.is_cancelled() is False
        assert await (await CancelToken.new()).is_cancelled() is False
        with pytest.raises(TypeError, match="cancel must be a generated baml.spawn.CancelToken"):
            await s.nap(1, _baml={"cancel": object()})

    asyncio.run(main())


def test_a_token_fired_before_the_call_cancels_it_before_it_runs():
    from baml_sdk.baml.spawn import CancelToken

    async def main():
        t = await CancelToken.new()
        await t.cancel()
        with pytest.raises(asyncio.CancelledError) as e:
            await s.churn(10, _baml={"cancel": t})
        assert isinstance(cancellation_reason(e.value), BamlCancelledError)
        # Fired by BAML code: the same.
        u = await CancelToken.new()
        await s.fire_token(u)
        with pytest.raises(asyncio.CancelledError) as e2:
            await s.nap(10, _baml={"cancel": u})
        assert isinstance(cancellation_reason(e2.value), BamlCancelledError)
        assert await s.nap(1) == 1

    asyncio.run(main())


def test_a_token_fired_during_a_wait_from_another_thread():
    # Through the token's own method, from a timer thread.
    from baml_sdk.baml.spawn import CancelToken

    async def main():
        u = await CancelToken.new()
        timer = threading.Timer(0.05, lambda: asyncio.run(u.cancel()))
        start = time.monotonic()
        timer.start()
        try:
            with pytest.raises(asyncio.CancelledError) as e:
                await s.nap(5000, _baml={"cancel": u})
            assert isinstance(cancellation_reason(e.value), BamlCancelledError)
        finally:
            timer.cancel()
        assert time.monotonic() - start < 2.5

    asyncio.run(main())


def test_a_token_fired_during_a_callback():
    from baml_sdk.baml.spawn import CancelToken

    async def main():
        t = await CancelToken.new()
        entered, exited = asyncio.Event(), asyncio.Event()

        async def cb(x):
            entered.set()
            try:
                await asyncio.Event().wait()
            finally:
                exited.set()

        task = asyncio.create_task(s.apply(cb, 1, _baml={"cancel": t}))
        await asyncio.wait_for(entered.wait(), 10)
        await t.cancel()
        with pytest.raises(asyncio.CancelledError) as e:
            await task
        assert isinstance(cancellation_reason(e.value), BamlCancelledError)
        await asyncio.wait_for(exited.wait(), 10)
        assert await s.apply(lambda x: x, 2) == 2

    asyncio.run(main())


def test_a_token_shared_by_several_calls():
    from baml_sdk.baml.spawn import CancelToken

    async def main():
        t = await CancelToken.new()
        tasks = [asyncio.create_task(s.nap(5000, _baml={"cancel": t})) for _ in range(5)]
        other = asyncio.create_task(s.nap(50))
        await asyncio.sleep(0.05)
        await t.cancel()
        for task in tasks:
            with pytest.raises(asyncio.CancelledError):
                await task
        assert await other == 50

    asyncio.run(main())


def test_a_call_with_two_tokens():
    # Today's option takes one token; `CancelToken.any` combines two, and
    # the call ends when either fires.
    from baml_sdk.baml.spawn import CancelToken

    async def main():
        a, b = await CancelToken.new(), await CancelToken.new()
        both = await CancelToken.any([a, b])
        timer = threading.Timer(0.05, lambda: asyncio.run(b.cancel()))
        timer.start()
        try:
            with pytest.raises(asyncio.CancelledError) as e:
                await s.nap(5000, _baml={"cancel": both})
            assert isinstance(cancellation_reason(e.value), BamlCancelledError)
        finally:
            timer.cancel()
        assert await a.is_cancelled() is False and await b.is_cancelled() is True

    asyncio.run(main())


def test_cancelling_the_call_leaves_its_token_untouched():
    # The call cancelled on its own (the task, a deadline): its token does
    # not fire, and stays usable for other calls.
    from baml_sdk.baml.spawn import CancelToken

    async def main():
        t = await CancelToken.new()
        task = asyncio.create_task(s.nap(5000, _baml={"cancel": t}))
        await asyncio.sleep(0.05)
        task.cancel()
        with pytest.raises(asyncio.CancelledError):
            await task
        assert await t.is_cancelled() is False
        with pytest.raises(asyncio.CancelledError) as e:
            await s.nap(5000, _baml={"cancel": t, "timeout_ms": 30})
        assert isinstance(cancellation_reason(e.value), BamlTimeoutError)
        assert await t.is_cancelled() is False
        assert await s.nap(1, _baml={"cancel": t}) == 1

    asyncio.run(main())


# -- recursive aliases ---------------------------------------------------------------


def test_recursive_aliases_cross_at_every_depth():
    from baml_sdk import RecHolder, Win

    async def main():
        deep = [1, [2, [3, [4]]], []]
        assert await s.echo_rec(deep) == deep
        assert await s.echo_rec(5) == 5
        # BAML reads the value at every depth, and builds one.
        assert await s.sum_rec(deep) == 10
        assert await s.nest_rec(3) == [[[3]]]
        assert await s.sum_rec(await s.nest_rec(4)) == 4
        # A class among the members, at any depth.
        r = [1, Win(code=2), [Win(code=3), [4]]]
        assert await s.echo_result(r) == r
        assert await s.echo_result(Win(code=7)) == Win(code=7)
        # Mutual recursion: a MutualA list holds MutualB values, and back.
        m = ["a", [1, ["b", [2]]]]
        assert await s.echo_mutual(m) == m
        # As class fields, in a list and in a map.
        h = RecHolder(rec=[1, [2]], many=[3, [4, [5]]], named={"x": [Win(code=1), 2], "y": 3}, mutual=["a", [1]])
        assert await s.echo_holder(h) == h

    asyncio.run(main())


def test_a_recursive_alias_refuses_what_it_does_not_take():
    async def main():
        # At the top: the SDK's own check.
        with pytest.raises(TypeError, match=r"invalid argument: xs: str is not a member of int \| list\(unknown\)"):
            await s.echo_rec("x")
        # At an inner reference: the value crosses self-described and the library
        # checks it against the alias.
        with pytest.raises((TypeError, BamlError)):
            await s.echo_rec([1, ["x"]])
        with pytest.raises((TypeError, BamlError)):
            await s.echo_mutual([1, [2]])

    asyncio.run(main())


# -- projections ---------------------------------------------------------------------


def test_a_generic_result_typed_by_an_unpinned_projection():
    # `take_any<T extends Source>(source: T) -> T.Item`: the result's type is
    # known once T is, from the instance the library derives.
    from baml_sdk import CountSource, TextSource

    async def main():
        assert await s.take_any(TextSource(text="hi")) == "hi"
        assert await s.take_any(CountSource(n=3)) == 3
        assert await s.take_any(TextSource(text="yo")) == "yo"
        assert await s.take_any(CountSource(n=4)) == 4

    asyncio.run(main())


def test_an_empty_tuple_is_the_unit_value():
    async def main():
        assert await s.same(None) is None
        assert await s.same(()) is None
        assert await s.same([()]) == [None]
        assert await s.same([(), 1]) == [None, 1]
        assert await s.same((1, ())) == (1, None)
        # A tuple with a slot is still a tuple.
        assert await s.same((1,)) == (1,)
        # A declared type reads it the same way, and a list takes it as empty.
        assert await s.absent((), (), ()) == [True, True, False]
        assert await s.absent(None, 1, None) == [True, False, True]
        # It says no more about `T` than `None` does.
        assert await s.first_or((), [1]) == 1

    asyncio.run(main())


# -- identity ------------------------------------------------------------------------


def test_one_baml_object_is_one_reference():
    # The same object crosses with the same handle id while the host holds
    # it: references to it are equal (same load, same id) and hash alike.
    async def main():
        t = await s.new_token()
        assert await s.same_token(t) == t
        assert hash(await s.same_token(t)) == hash(t)
        assert await s.new_token() != t
        a, b = await s.tokens_twice(t)
        assert a == b == t
        assert {t: 1}[await s.same_token(t)] == 1

    asyncio.run(main())


def test_receiving_one_object_many_times_balances_the_library_count():
    # Each received reference is one count; each gives one back when it is
    # collected or released: the library's handles go back to where they were.
    gc.collect()
    base = stats()["handles"]

    async def setup():
        t = await s.new_token()
        got = [await s.same_token(t) for _ in range(2000)]
        got += [x for _ in range(500) for x in await s.tokens_twice(t)]
        return t, got

    t, got = asyncio.run(setup())
    assert all(g == t for g in got)
    assert stats()["handles"] == base + 1
    release(got[0])
    del got
    gc.collect()
    assert stats()["handles"] == base + 1
    release(t)
    assert until(lambda: stats()["handles"] == base)


# -- the handle rule: classes with an underscore field cross by their fields --------


def test_a_class_with_an_underscore_field_crosses_by_its_fields():
    from baml_sdk import Sealed

    async def main():
        s1 = Sealed(_key="k", label="l")
        back = await s.echo_sealed(s1)
        assert back == s1 and back.label == "l"
        assert await s.sealed_key(s1) == "k"
        made = await s.make_sealed("key", "label")
        assert isinstance(made, Sealed) and await s.sealed_key(made) == "key"

    asyncio.run(main())


def test_time_values_cross_by_their_fields():
    from baml_sdk.baml.time import Duration

    async def main():
        # Built in the host, and returned by a BAML constructor.
        t = time.perf_counter()
        assert await s.nap_for(Duration(_nanoseconds=20_000_000)) == "slept"
        assert await s.nap_for(await s.make_duration(20)) == "slept"
        assert time.perf_counter() - t >= 0.04
        d = await s.make_duration(1500)
        assert isinstance(d, Duration)
        assert await s.echo_duration(d) == d
        assert await s.duration_ms(d) == 1500
        assert await s.duration_ms(Duration(_nanoseconds=2_000_000)) == 2

    asyncio.run(main())


def test_an_http_response_has_plain_fields_and_its_body_is_a_handle():
    import http.server

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            body = b"hello from the host"
            self.send_response(200)
            self.send_header("Content-Type", "text/plain")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *a):
            pass

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        url = f"http://127.0.0.1:{server.server_address[1]}/x"

        async def main():
            r = await s.fetch_url(url)
            assert r.status_code == 200
            assert r.url.startswith("http://127.0.0.1")
            assert {k.lower(): v for k, v in r.headers.items()}["content-type"] == "text/plain"
            assert await s.response_text(r) == "hello from the host"

        asyncio.run(main())
    finally:
        server.shutdown()
