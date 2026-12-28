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
    # The message is the exception's display with its class name, as today.
    assert s.call_catch_host_sync(boom, 1) == "caught ValueError: ValueError: nope"
    assert asyncio.run(s.call_catch_host(boom, 2)) == "caught ValueError: ValueError: nope"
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
    assert isinstance(cancellation_reason(e.value), BamlTimeoutError)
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


# -- refused arguments ---------------------------------------------------------------


def test_a_refused_argument_says_where():
    # Values pydantic did not check (set after validation): the SDK refuses
    # them while it encodes, and names the parameter and the path in it.
    bad = Person(name="Ada", age=36, tags=["a", "b"], address=Address(street="x", zip=1), nick=None)
    bad.tags[1] = 7
    with pytest.raises(TypeError, match=r"birthday: invalid argument: p\.tags\[1\]: expected str, got int 7$"):
        s.birthday_sync(bad)
    deep = ADA.model_copy(update={"address": Address.model_construct(street="x", zip="1")})
    with pytest.raises(TypeError, match=r"invalid argument: p\.address\.zip: expected int, got str '1'$"):
        s.birthday_sync(deep)
    with pytest.raises(TypeError, match=r"invalid argument: words\[2\]: expected str, got int 3$"):
        s.counts_sync(["a", "b", 3])
    # The second of two parameters, and a value that is wrong as a whole.
    with pytest.raises(TypeError, match=r"invalid argument: b: expected int, got str 'x'$"):
        s.divide_sync(1, "x")
    with pytest.raises(TypeError, match=r"invalid argument: p: Person requires field 'tags'$"):
        s.birthday_sync({"name": "Ada", "age": 1, "address": {"street": "x", "zip": 1}, "nick": None})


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
    # A callback kept in a function value BAML returned (a handle).
    h = s.make_holder_sync(lambda x: x + 1)
    assert callable(h)
    assert s.holder_run_sync(h, 41) == 42
    assert asyncio.run(s.holder_run(h, 1)) == 2

    t = s.new_token_sync()
    assert not s.token_fired_sync(t)
    s.fire_token_sync(t)
    assert s.token_fired_sync(t)

    # A handle released while a call uses it: the call holds its own
    # reference; the released value cannot be sent again.
    d = s.new_token_sync()

    async def main():
        task = asyncio.create_task(s.token_fired(d))
        await asyncio.sleep(0)
        release(d)
        gc.collect()
        return await task

    assert asyncio.run(main()) is False
    with pytest.raises(TypeError, match="closed"):
        s.token_fired_sync(d)
    # A time value is a plain class: one built in Python crosses too.
    from baml_sdk.baml.time import Duration

    assert s.nap_for_sync(Duration(field_nanoseconds=5)) == "slept"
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


# -- handles inside function types, unknown and thrown values -----------------


def test_a_handle_as_a_callback_argument_and_result():
    from baml_sdk.baml.time import Duration

    seen = []

    def cb(d, n):
        seen.append(d)
        return n

    assert s.cb_dur_sync(cb, 5) == 42
    assert asyncio.run(s.cb_dur(cb, 5)) == 42
    assert all(isinstance(d, Duration) for d in seen)
    # The callback's argument can be passed back, inside the callback too.
    assert s.cb_dur_sync(lambda d, n: len(s.nap_for_sync(d)) + n, 6) == 47
    # An identity callback returns the handle it was given.
    assert s.cb_dur_back_sync(lambda d: d, 8) == "slept"
    assert asyncio.run(s.cb_dur_back(lambda d: d, 8)) == "slept"
    assert s.cb_dur_back_sync(lambda d: s.make_duration_sync(1), 8) == "slept"
    assert s.cb_dur_list_sync(lambda ds: len(ds) if all(isinstance(d, Duration) for d in ds) else -1, 3) == 2


def test_a_handle_in_a_function_value():
    from baml_sdk.baml.time import Duration

    d = s.mk_dur_fn_sync().call_sync(3)
    assert isinstance(d, Duration) and s.nap_for_sync(d) == "slept"
    pair = asyncio.run(s.mk_dur_pair_fn_sync()(3))
    assert isinstance(pair[0], Duration) and pair[1] == 7
    nap = s.mk_nap_fn_sync()
    assert nap.call_sync(s.make_duration_sync(2), 9) == 9
    assert asyncio.run(nap(d, 10)) == 10


def test_a_handle_through_unknown_and_thrown():
    from baml_sdk.baml.time import Duration

    d = s.dur_in_unknown_sync(4)
    assert isinstance(d, Duration) and s.nap_for_sync(d) == "slept"
    assert s.nap_unknown_sync(d) == "got"
    # A plain class: one built in Python crosses too.
    assert s.nap_unknown_sync(Duration(field_nanoseconds=5)) == "got"
    with pytest.raises(BamlError) as e:
        s.throw_dur_sync(5)
    assert isinstance(e.value.value, Duration) and s.nap_for_sync(e.value.value) == "slept"


def test_a_panic_passes_through_a_callback():
    # A BAML panic inside a callback (a nested call that panicked) stays that
    # panic, whatever the callback's throws type, and BAML code cannot catch it.
    for f in (s.apply_sync, s.apply_never_sync, s.call_catch_host_sync):
        with pytest.raises(BamlPanic) as p:
            f(lambda x: s.do_panic_sync("inner"), 1)
        assert p.value.class_name == "baml.panics.UserPanic", f


def test_a_runtime_panic_passes_through_a_callback():
    # A runtime panic arrives in the tag 13 form; sent back unchanged, the
    # outer call ends with the same panic.
    for f in (s.apply_sync, s.apply_never_sync, s.call_catch_host_sync):
        with pytest.raises(BamlPanic) as p:
            f(lambda x: s.divide_sync(1, 0), 1)
        assert p.value.class_name == "baml.panics.DivisionByZero", f


def test_a_panic_built_in_python_is_thrown_as_its_value():
    # As today: a BamlPanic a callback builds itself (not one a nested BAML
    # call raised) is thrown as its value, against the declared throws type.
    def boom(x):
        raise BamlPanic("p")

    with pytest.raises(BamlError) as e:
        s.apply_sync(boom, 1)
    assert e.value.value == "p"
    with pytest.raises(BamlPanic) as p:
        s.apply_never_sync(boom, 1)
    assert p.value.class_name == "baml.panics.HostContractViolation"


def test_callback_failures_as_today():
    # A result that cannot be written at all is a contract violation.
    bad = Person.model_construct(name=1, age="x", tags=[], address=None, nick=None)
    with pytest.raises(BamlPanic) as p:
        s.apply_person_sync(lambda q: bad, ADA)
    assert p.value.class_name == "baml.panics.HostContractViolation"
    with pytest.raises(BamlPanic) as p:
        s.cb_map_sync(lambda m: {1: 2}, {"a": 1})
    assert p.value.class_name == "baml.panics.HostContractViolation"
    # BamlError(None) is a host error, as today.
    def none_error(x):
        raise BamlError(None)

    assert s.call_catch_host_sync(none_error, 1).startswith("caught BamlError: ")

    # An async callback that raises CancelledError itself: a host error BAML
    # code catches (only a cancelled task cancels the call).
    async def raises_cancelled(x):
        raise asyncio.CancelledError("mine")

    assert asyncio.run(s.call_catch_host(raises_cancelled, 1)) == "caught CancelledError: CancelledError: mine"
    # Classes are not callbacks, as today.
    for cls in (int, str, bool):
        with pytest.raises(TypeError):
            s.apply_sync(cls, 3)


def test_function_value_argument_errors_as_today():
    greet = s.make_greeter_sync("hi")
    with pytest.raises(BamlError) as e:
        greet.call_sync("ada")
    assert e.value.class_name == "baml.errors.InvalidArgument"


def test_handle_objects_copy_and_print():
    import copy
    import pickle

    t = s.new_token_sync()
    assert not s.token_fired_sync(copy.deepcopy(t))
    assert not s.token_fired_sync(copy.copy(t))
    with pytest.raises(TypeError, match="cannot be pickled"):
        pickle.dumps(t)
    assert repr(t) == "<CancelToken>"
    # A time value is a plain class now: it pickles.
    d = s.make_duration_sync(5)
    assert pickle.loads(pickle.dumps(d)) == d


# -- union positions: tag 16 ---------------------------------------------------


def test_empty_list_and_map_under_two_members():
    # Today the library sends these plain; with tag 16 it names the member.
    # Either way: a callback argument and a function value's result.
    seen = []

    def cb(xs, m):
        seen.append((xs, m))
        return len(xs) + len(m)

    assert s.cb_union_empty_sync(cb, False) == 0
    assert s.cb_union_empty_sync(cb, True) == 3

    async def acb(xs, m):
        seen.append((xs, m))
        return 0

    asyncio.run(s.cb_union_empty(acb, False))
    assert seen == [([], {}), ([1, 2], {"a": 1}), ([], {})]
    assert s.mk_union_list_fn_sync().call_sync(False) == []
    assert s.mk_union_list_fn_sync().call_sync(True) == [1, 2]
    assert s.mk_union_map_fn_sync().call_sync(False) == {}
    assert asyncio.run(s.mk_union_map_fn_sync()(True)) == {"a": 1}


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
    f = s.mk_throw_union_fn_sync()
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

    assert s.order_ab_sync(cb) == 2
    assert s.order_ba_sync(cb) == 2
    assert asyncio.run(s.order_ab(cb)) == 2
    assert seen == [{"k": 1}, {"s": "v"}, {"k": 2}, {"s": "w"}, {"k": 1}, {"s": "v"}]
    assert dict(s.order_fab_sync().call_sync(True)) == {"k": 1}
    assert dict(s.order_fab_sync().call_sync(False)) == {"s": "v"}
    assert dict(s.order_fba_sync().call_sync(True)) == {"k": 2}
    assert dict(asyncio.run(s.order_fba_sync()(False))) == {"s": "w"}


def test_a_nested_deadline_in_a_sync_callback_stays_a_cancellation():
    # As today: a nested call's deadline the callback lets through ends the
    # outer call as the Cancelled panic, whatever its throws type (it became
    # a HostContractViolation, or a plain BamlPanic).
    def cb(x):
        return s.nap_sync(300, _baml={"timeout_ms": 1})

    for f in (s.apply_sync, s.apply_never_sync, s.call_catch_host_sync):
        with pytest.raises(BamlCancelledError) as e:
            f(cb, 1)
        assert e.value.class_name == "baml.panics.Cancelled", f


def test_a_changed_panic_is_sent_as_changed():
    # A nested panic the callback changed before re-raising it is no longer
    # that panic: as today, it is thrown as a value.
    def cb(x):
        try:
            s.do_panic_sync("inner")
        except BamlPanic as p:
            p.args = ("changed",)
            p._value = "changed"
            raise

    with pytest.raises(BamlError) as e:
        s.apply_sync(cb, 1)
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

    assert s.call_catch_host_sync(cb, 1) == "caught <unknown exception type>: <unknown exception type>: z"
    with pytest.raises(NoName) as e:
        s.pass_host_error_sync(cb, 1)
    assert e.value is err


def test_a_nested_error_outside_the_callback_throws_type_is_a_contract_violation():
    # As today: a callback lets through a BamlError whose value its declared
    # throws type (HostCallable) does not hold: an uncatchable panic, not a
    # host error BAML code could catch.
    with pytest.raises(BamlPanic) as e:
        s.call_catch_host_sync(lambda x: s.throw_my_error_sync(1), 1)
    assert e.value.class_name == "baml.panics.HostContractViolation"


def test_a_baml_call_made_while_arguments_are_encoded_keeps_to_its_own():
    # User code an encoder runs (an int subclass's __int__) makes BAML calls
    # on the same thread while the outer call's arguments are encoded: a
    # nested call that is refused used to drop the callback the outer call
    # had registered ("host function N is not known").
    class RefusedInside(int):
        def __int__(self):
            with pytest.raises(TypeError):
                s.echo_int_sync("not an int")
            return int.__int__(self)

    class CallsInside(int):
        def __int__(self):
            assert s.echo_int_sync(5) == 5
            return int.__int__(self)

    for x in (RefusedInside(4), CallsInside(4)):
        assert s.apply_sync(lambda v: v * 10, x) == 40
        assert asyncio.run(s.apply(lambda v: v * 10, x)) == 40


def _ord_callbacks(inner_sync, inner_async):
    # The callback calls the nested function sync, or awaits it.
    async def awaiting(x):
        return await inner_async(x)

    return (lambda x: inner_sync(x), awaiting)


def test_an_error_forwarded_through_a_callback_names_the_member_at_the_callbacks_site():
    # throw_order.baml: the nested function throws OrdB | OrdA (int | float),
    # the callback declares OrdA | OrdB (float | int). The SDK re-encodes the
    # decoded value against the callback's throws type, so BAML gets the
    # member at the callback's site. Expected values from today's back end.
    for cb in _ord_callbacks(s.ord_inner_sync, s.ord_inner):
        assert s.ord_outer_sync(cb, 0) == "OrdA x"
        assert s.ord_outer_sync(cb, 1) == "OrdB 7"
        assert asyncio.run(s.ord_outer(cb, 0)) == "OrdA x"
        assert asyncio.run(s.ord_outer(cb, 1)) == "OrdB 7"
    for cb in _ord_callbacks(s.ord_num_inner_sync, s.ord_num_inner):
        for k, want in ((0, "int 3"), (1, "float 2.5"), (2, "float 2.0")):
            assert s.ord_num_outer_sync(cb, k) == want, (k, want)
            assert asyncio.run(s.ord_num_outer(cb, k)) == want, (k, want)


def test_a_forwarded_member_the_callbacks_throws_union_lacks_is_a_contract_violation():
    for cb in _ord_callbacks(s.ord_inner_sync, s.ord_inner):
        assert s.ord_lacks_outer_sync(cb, 0) == "OrdA x"
        with pytest.raises(BamlPanic) as e:
            s.ord_lacks_outer_sync(cb, 1)
        assert e.value.class_name == "baml.panics.HostContractViolation"
        with pytest.raises(BamlPanic) as e:
            asyncio.run(s.ord_lacks_outer(cb, 1))
        assert e.value.class_name == "baml.panics.HostContractViolation"


# -- cancel tokens (`_baml={"cancel": token}`) ----------------------------------


def test_cancel_tokens_are_the_librarys_own():
    # `baml.spawn.CancelToken` is bound from the library's describe: made,
    # fired and read from Python, and the same object as BAML code's.
    from baml_sdk.baml.spawn import CancelToken

    t = CancelToken.new_sync()
    assert t.is_cancelled_sync() is False
    assert s.token_fired_sync(t) is False
    assert t.cancel_sync() == 1
    assert t.cancel_sync() == 0
    assert s.token_fired_sync(t) is True
    u = s.new_token_sync()
    assert isinstance(u, CancelToken) and u.is_cancelled_sync() is False
    assert asyncio.run(CancelToken.new()).is_cancelled_sync() is False
    with pytest.raises(TypeError, match="cancel must be a generated baml.spawn.CancelToken"):
        s.nap_sync(1, _baml={"cancel": object()})


def test_a_token_fired_before_the_call_cancels_it_before_it_runs():
    from baml_sdk.baml.spawn import CancelToken

    t = CancelToken.new_sync()
    t.cancel_sync()
    with pytest.raises(BamlCancelledError):
        s.churn_sync(10, _baml={"cancel": t})
    # Fired by BAML code: the same.
    u = CancelToken.new_sync()
    s.fire_token_sync(u)
    with pytest.raises(asyncio.CancelledError) as e:
        asyncio.run(s.nap(10, _baml={"cancel": u}))
    assert isinstance(cancellation_reason(e.value), BamlCancelledError)
    assert s.nap_sync(1) == 1


def test_a_token_fired_during_a_wait_from_another_thread():
    # Through the token's own method, from a timer thread; sync and async.
    from baml_sdk.baml.spawn import CancelToken

    t = CancelToken.new_sync()
    timer = threading.Timer(0.05, t.cancel_sync)
    start = time.monotonic()
    timer.start()
    try:
        with pytest.raises(BamlCancelledError):
            s.nap_sync(5000, _baml={"cancel": t})
    finally:
        timer.cancel()
    assert time.monotonic() - start < 2.5

    async def main():
        u = CancelToken.new_sync()
        threading.Timer(0.05, u.cancel_sync).start()
        with pytest.raises(asyncio.CancelledError) as e:
            await s.nap(5000, _baml={"cancel": u})
        assert isinstance(cancellation_reason(e.value), BamlCancelledError)

    asyncio.run(main())


def test_a_token_fired_during_a_callback():
    from baml_sdk.baml.spawn import CancelToken

    async def main():
        t = CancelToken.new_sync()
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
        t = CancelToken.new_sync()
        tasks = [asyncio.create_task(s.nap(5000, _baml={"cancel": t})) for _ in range(5)]
        other = asyncio.create_task(s.nap(50))
        await asyncio.sleep(0.05)
        t.cancel_sync()
        for task in tasks:
            with pytest.raises(asyncio.CancelledError):
                await task
        assert await other == 50

    asyncio.run(main())


def test_a_call_with_two_tokens():
    # Today's option takes one token; `CancelToken.any` combines two, and
    # the call ends when either fires.
    from baml_sdk.baml.spawn import CancelToken

    a, b = CancelToken.new_sync(), CancelToken.new_sync()
    both = CancelToken.any_sync([a, b])
    threading.Timer(0.05, b.cancel_sync).start()
    with pytest.raises(BamlCancelledError):
        s.nap_sync(5000, _baml={"cancel": both})
    assert a.is_cancelled_sync() is False and b.is_cancelled_sync() is True


def test_cancelling_the_call_leaves_its_token_untouched():
    # The call cancelled on its own (the task, a deadline): its token does
    # not fire, and stays usable for other calls.
    from baml_sdk.baml.spawn import CancelToken

    async def main():
        t = CancelToken.new_sync()
        task = asyncio.create_task(s.nap(5000, _baml={"cancel": t}))
        await asyncio.sleep(0.05)
        task.cancel()
        with pytest.raises(asyncio.CancelledError):
            await task
        assert t.is_cancelled_sync() is False
        with pytest.raises(asyncio.CancelledError) as e:
            await s.nap(5000, _baml={"cancel": t, "timeout_ms": 30})
        assert isinstance(cancellation_reason(e.value), BamlTimeoutError)
        assert t.is_cancelled_sync() is False
        assert await s.nap(1, _baml={"cancel": t}) == 1

    asyncio.run(main())


# -- recursive aliases ---------------------------------------------------------------


def test_recursive_aliases_cross_at_every_depth():
    from baml_sdk import RecHolder, Win

    deep = [1, [2, [3, [4]]], []]
    assert s.echo_rec_sync(deep) == deep
    assert s.echo_rec_sync(5) == 5
    # BAML reads the value at every depth, and builds one.
    assert s.sum_rec_sync(deep) == 10
    assert s.nest_rec_sync(3) == [[[3]]]
    assert s.sum_rec_sync(s.nest_rec_sync(4)) == 4
    # A class among the members, at any depth.
    r = [1, Win(code=2), [Win(code=3), [4]]]
    assert s.echo_result_sync(r) == r
    assert s.echo_result_sync(Win(code=7)) == Win(code=7)
    # Mutual recursion: a MutualA list holds MutualB values, and back.
    m = ["a", [1, ["b", [2]]]]
    assert s.echo_mutual_sync(m) == m
    # As class fields, in a list and in a map.
    h = RecHolder(rec=[1, [2]], many=[3, [4, [5]]], named={"x": [Win(code=1), 2], "y": 3}, mutual=["a", [1]])
    assert s.echo_holder_sync(h) == h
    assert asyncio.run(s.echo_holder(h)) == h


def test_a_recursive_alias_refuses_what_it_does_not_take():
    # At the top: the SDK's own check.
    with pytest.raises(TypeError, match=r"invalid argument: xs: str is not a member of int \| list\(unknown\)"):
        s.echo_rec_sync("x")
    # At an inner reference: the value crosses self-described and the library
    # checks it against the alias.
    with pytest.raises((TypeError, BamlError)):
        s.echo_rec_sync([1, ["x"]])
    with pytest.raises((TypeError, BamlError)):
        s.echo_mutual_sync([1, [2]])


# -- projections ---------------------------------------------------------------------


def test_a_generic_result_typed_by_an_unpinned_projection():
    # `take_any<T extends Source>(source: T) -> T.Item`: the result's type is
    # known once T is, from the instance the library derives.
    from baml_sdk import CountSource, TextSource

    assert s.take_any_sync(TextSource(text="hi")) == "hi"
    assert s.take_any_sync(CountSource(n=3)) == 3
    assert asyncio.run(s.take_any(TextSource(text="yo"))) == "yo"
    assert asyncio.run(s.take_any(CountSource(n=4))) == 4


# -- identity ------------------------------------------------------------------------


def test_one_baml_object_is_one_reference():
    # The same object crosses with the same handle id while the host holds
    # it: references to it are equal (same load, same id) and hash alike.
    t = s.new_token_sync()
    assert s.same_token_sync(t) == t
    assert hash(s.same_token_sync(t)) == hash(t)
    assert s.new_token_sync() != t
    a, b = s.tokens_twice_sync(t)
    assert a == b == t
    assert {t: 1}[s.same_token_sync(t)] == 1


def test_receiving_one_object_many_times_balances_the_library_count():
    # Each received reference is one count; each gives one back when it is
    # collected or released: the library's handles go back to where they were.
    gc.collect()
    base = stats()["handles"]
    t = s.new_token_sync()
    got = [s.same_token_sync(t) for _ in range(2000)]
    got += [x for _ in range(500) for x in s.tokens_twice_sync(t)]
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

    s1 = Sealed(_key="k", label="l")
    back = s.echo_sealed_sync(s1)
    assert back == s1 and back.label == "l"
    assert s.sealed_key_sync(s1) == "k"
    made = s.make_sealed_sync("key", "label")
    assert isinstance(made, Sealed) and s.sealed_key_sync(made) == "key"


def test_time_values_cross_by_their_fields():
    from baml_sdk.baml.time import Duration

    # Built in the host, and returned by a BAML constructor.
    t = time.perf_counter()
    assert s.nap_for_sync(Duration(_nanoseconds=20_000_000)) == "slept"
    assert s.nap_for_sync(s.make_duration_sync(20)) == "slept"
    assert time.perf_counter() - t >= 0.04
    d = s.make_duration_sync(1500)
    assert isinstance(d, Duration)
    assert s.echo_duration_sync(d) == d
    assert s.duration_ms_sync(d) == 1500
    assert s.duration_ms_sync(Duration(_nanoseconds=2_000_000)) == 2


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
        r = s.fetch_url_sync(url)
        assert r.status_code == 200
        assert r.url.startswith("http://127.0.0.1")
        assert {k.lower(): v for k, v in r.headers.items()}["content-type"] == "text/plain"
        assert s.response_text_sync(r) == "hello from the host"
    finally:
        server.shutdown()
