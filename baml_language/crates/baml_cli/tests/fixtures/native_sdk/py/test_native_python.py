"""End to end: the Python SDK generated with backend = "native" against the
library `baml pack --native --shared` built from the same project."""

import asyncio
import threading
import time
from concurrent.futures import ThreadPoolExecutor

import pytest

import baml_sdk
from baml_sdk.baml import cancellation_reason
from baml_sdk import (
    Address, ListRef, MapRef, Mood, MyError, Person, birthday, counts, divide,
    do_panic, echo_int, echo_unknown, maybe_mood, nap,
    pick, round_trip_complex_profile, throw_my_error,
    with_default, echo_alias_union, echo_lit, spin,
)
from baml_sdk._baml_native import (
    UNSET, BamlCancelledError, BamlError, BamlPanic, BamlRefusedError, BamlTimeoutError,
)
from profile_value import make_profile


def make_ada():
    return Person(
        name="Ada",
        age=36,
        tags=ListRef[str](["math", "engines"]),
        address=Address(street="12 Main St", zip=12345),
        nick=None,
    )


def test_no_sync_functions_are_generated():
    assert not hasattr(baml_sdk, "echo_int_sync")
    assert not hasattr(baml_sdk, "birthday_sync")


def test_scalars():
    assert asyncio.run(echo_int(41)) == 41
    assert asyncio.run(echo_int(-(2**63))) == -(2**63)
    assert asyncio.run(echo_int(7)) == 7


def test_class_round_trip_builds_the_generated_model():
    ada = make_ada()
    older = asyncio.run(birthday(ada))
    assert isinstance(older, Person) and isinstance(older.address, Address)
    assert older.name == "Ada" and older.age == 37
    assert list(older.tags) == ["math", "engines"]
    assert older.address.street == "12 Main St" and older.address.zip == 12345
    assert older.nick is None


def test_nested_profile_round_trips():
    profile = make_profile()
    assert asyncio.run(round_trip_complex_profile(profile)) is profile


def test_many_async_calls_at_once():
    async def main():
        t = time.perf_counter()
        results = await asyncio.gather(*(nap(50) for _ in range(500)))
        return results, time.perf_counter() - t

    results, elapsed = asyncio.run(main())
    assert results == [50] * 500
    assert elapsed < 2.0, elapsed


def test_calls_from_many_threads():
    ada = make_ada()

    def one(i):
        async def work():
            return await echo_int(i) + (await birthday(ada)).age

        return asyncio.run(work())

    with ThreadPoolExecutor(8) as pool:
        out = list(pool.map(one, range(400)))
    assert out == [i + 37 for i in range(400)]


def test_async_calls_from_two_event_loops():
    results = []

    def run():
        results.append(asyncio.run(nap(20)))

    threads = [threading.Thread(target=run) for _ in range(4)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    assert results == [20] * 4


def test_task_cancellation_cancels_the_library_call():
    async def main():
        task = asyncio.create_task(nap(5000))
        await asyncio.sleep(0.05)
        t = time.perf_counter()
        task.cancel()
        with pytest.raises(asyncio.CancelledError):
            await task
        return time.perf_counter() - t

    assert asyncio.run(main()) < 0.5
    # The library is still usable.
    assert asyncio.run(echo_int(1)) == 1


def test_asyncio_timeout_cancels_the_call():
    async def main():
        t = time.perf_counter()
        # asyncio.wait_for, which Python 3.10 has (asyncio.timeout is 3.11+).
        with pytest.raises(asyncio.TimeoutError):
            await asyncio.wait_for(nap(5000), 0.05)
        return time.perf_counter() - t

    assert asyncio.run(main()) < 0.5


def test_timeout_ms():
    t = time.perf_counter()
    with pytest.raises(asyncio.CancelledError) as ce:
        asyncio.run(nap(5000, _baml={"timeout_ms": 50}))
    reason = cancellation_reason(ce.value)
    assert isinstance(reason, BamlTimeoutError)
    assert isinstance(reason, BamlCancelledError)
    assert reason.class_name == "baml.panics.Cancelled"
    assert time.perf_counter() - t < 1.0
    assert asyncio.run(nap(1, _baml={"timeout_ms": 5000})) == 1


def test_a_computing_call_keeps_its_value_past_its_deadline():
    # The deadline is the library's: as today's back end, it ends a call
    # where it waits, and a call that only computes runs to its end.
    # Use a 50ms deadline (matching library_e2e) so a busy CI runner has ample
    # headroom to start the worker task before the timer fires, while 100M
    # iterations still compute well past the deadline.
    assert asyncio.run(spin(100_000_000, _baml={"timeout_ms": 50})) == 100_000_000


def test_a_deadline_that_has_passed_fails_before_the_call():
    from baml_sdk import _baml_native as rt

    st = rt.ensure()
    with pytest.raises(asyncio.CancelledError):
        asyncio.run(spin(10, _baml={"timeout_ms": 0}))
    assert not st.early and not st.abandoned


def test_async_calls_of_a_computing_function_run_off_the_loop():
    async def main():
        ticks = 0

        async def ticker():
            nonlocal ticks
            while True:
                await asyncio.sleep(0.005)
                ticks += 1

        tick = asyncio.create_task(ticker())
        # Enough work that each call outlasts several 5 ms ticks: a native
        # spin(3_000_000) takes about 1.4 ms, so 100,000,000 takes ~45 ms.
        # Measure ticks specifically while `spin` is pending so a blocking
        # `spin` cannot hide behind the subsequent `echo_int` ticks.
        spin_results = await asyncio.gather(*(spin(SPIN) for _ in range(4)))
        spin_ticks = ticks
        echo_results = await asyncio.gather(*(echo_int(i) for i in range(100)))
        tick.cancel()
        return list(spin_results) + list(echo_results), spin_ticks

    SPIN = 100_000_000
    results, ticks = asyncio.run(main())
    assert results == [SPIN] * 4 + list(range(100))
    assert ticks > 0, "the event loop was blocked"


def test_a_file_that_cannot_be_opened_can_be_replaced_by_another_path():
    import os
    code = (
        "import asyncio, os, baml_sdk as s\n"
        "try:\n"
        "    s.init_native('/nonexistent/lib.dylib')\n"
        "    raise SystemExit('no error')\n"
        "except OSError as e:\n"
        "    assert 'cannot open' in str(e), e\n"
        "s.init_native(os.environ['BAML_NATIVE_LIBRARY'])\n"
        "assert asyncio.run(s.echo_int(3)) == 3\n"
        "print('ok')\n"
    )
    r = _run(code, os.environ["BAML_NATIVE_LIBRARY"])
    assert r.returncode == 0 and "ok" in r.stdout, r.stderr


def test_a_forked_child_gets_a_clear_error():
    import os

    if not hasattr(os, "fork"):
        pytest.skip("no fork")
    assert asyncio.run(echo_int(1)) == 1
    pid = os.fork()
    if pid == 0:
        code = 3
        try:
            asyncio.run(echo_int(1))
        except RuntimeError as e:
            code = 0 if "forked" in str(e) else 4
        os._exit(code)
    _, status = os.waitpid(pid, 0)
    assert os.waitstatus_to_exitcode(status) == 0


def test_thrown_class_is_the_generated_class():
    with pytest.raises(BamlError) as e:
        asyncio.run(throw_my_error(7))
    assert isinstance(e.value.value, MyError)
    assert e.value.value.code == 7 and e.value.value.message == "boom"
    assert e.value.class_name == "user.MyError"
    with pytest.raises(BamlError):
        asyncio.run(throw_my_error(8))


def test_thrown_union_names_its_member():
    # Under a union throws type the library writes the thrown value in the
    # member form (tag 16); the runtime reads it against the declared type.
    import baml_sdk as s

    def thrown(f, *args):
        with pytest.raises(BamlError) as e:
            asyncio.run(f(*args))
        return e.value.value

    v = thrown(s.throw_union, 0)
    assert isinstance(v, MyError) and v.code == 3
    assert getattr(thrown(s.throw_union, 1), "why") == "b"
    for k, want in ((0, 7), (1, "s"), (2, None), (3, True)):
        v = thrown(s.throw_opt_union, k)
        assert v == want and type(v) is type(want), (k, v)
    assert list(thrown(s.throw_empty_list, 0)) == []
    assert list(thrown(s.throw_empty_list, 1)) == []
    assert list(thrown(s.throw_nested, 0)) == [1, "a"]
    with pytest.raises(BamlError) as e:
        asyncio.run(s.throw_union(1))
    assert getattr(e.value.value, "why") == "b"


def test_panics():
    with pytest.raises(BamlPanic) as e:
        asyncio.run(do_panic("kaboom"))
    assert "kaboom" in str(e.value)
    with pytest.raises(BamlPanic) as e:
        asyncio.run(divide(1, 0))
    # Runtime panics arrive as `baml.panics` classes, as today.
    assert e.value.class_name == "baml.panics.DivisionByZero"


def test_arguments_the_encoder_or_library_refuses():
    # Wrong host type: caught before the call.
    with pytest.raises(TypeError, match="echo_int"):
        asyncio.run(echo_int("seven"))
    with pytest.raises(TypeError, match="pick"):
        asyncio.run(pick(1.5))
    # A required argument omitted: an InvalidArgument, as today. The library
    # refuses a value nested too deep.
    with pytest.raises(BamlError) as e:
        asyncio.run(with_default(UNSET))
    assert e.value.class_name == "baml.errors.InvalidArgument"
    # Plain Python lists cannot cross the boundary directly in Bridge3.
    with pytest.raises(TypeError):
        asyncio.run(echo_unknown([1, 2]))


def test_unknown_values_cross_self_described():
    for v in [None, True, 3, 2.5, "s", 2**70]:
        assert asyncio.run(echo_unknown(v)) == v
    lst = ListRef[int | str | None]([1, "a", None])
    got_lst = asyncio.run(echo_unknown(lst))
    assert got_lst == lst and list(got_lst) == [1, "a", None]
    mp = MapRef[str, ListRef[int]]({"k": ListRef[int]([1, 2])})
    got_mp = asyncio.run(echo_unknown(mp))
    assert got_mp == mp and list(got_mp["k"]) == [1, 2]
    ada = make_ada()
    assert asyncio.run(echo_unknown(ada)) is ada
    assert asyncio.run(echo_unknown(Mood.Sad)) is Mood.Sad


def test_unions_optionals_defaults_maps():
    ada = make_ada()
    assert asyncio.run(pick(1)) == 1
    assert asyncio.run(pick("a")) == "a"
    assert asyncio.run(pick(ada)) is ada
    assert asyncio.run(pick("b")) == "b"
    assert asyncio.run(maybe_mood(Mood.Happy)) is Mood.Happy
    assert asyncio.run(maybe_mood(None)) is None
    assert asyncio.run(with_default(1)) == 110
    assert asyncio.run(with_default(1, b=2)) == 102
    assert dict(asyncio.run(counts(ListRef[str](["a", "bb"])))) == {"a": 1, "bb": 2}


def test_a_script_that_makes_calls_exits_by_itself():
    import os, subprocess, sys
    here = os.path.dirname(os.path.abspath(__file__))
    r = subprocess.run([sys.executable, os.path.join(here, "exits.py")], capture_output=True, text=True, timeout=30)
    assert r.returncode == 0, r.stderr
    assert r.stdout.strip().endswith("returned")


def test_union_through_an_alias_is_flattened_like_the_library():
    for v in [1, "s", True]:
        assert asyncio.run(echo_alias_union(v)) == v


def test_literal_union_decodes_by_value():
    assert asyncio.run(echo_lit("red")) == "red"
    assert asyncio.run(echo_lit("green")) == "green"


def _run(code, lib):
    import os, subprocess, sys
    here = os.path.dirname(os.path.abspath(__file__))
    env = dict(os.environ, BAML_NATIVE_LIBRARY=lib, PYTHONPATH=here)
    return subprocess.run([sys.executable, "-c", code], capture_output=True, text=True, timeout=60, env=env)


def test_a_library_from_another_version_of_the_program_disables_what_changed():
    import os
    v2 = os.environ.get("BAML_NATIVE_LIBRARY_V2")
    if not v2:
        pytest.skip("BAML_NATIVE_LIBRARY_V2 (the library packed from the changed program) not set")
    # In v2, Address.zip is a float, with_default's parameters are swapped,
    # echo_lit's members, MyError's fields and Mood's variants are reordered.
    # Functions that reach Address or Mood in a typed position, or whose
    # parameters differ, raise with what differs; the others work. A union
    # written in another order is the same union (its member numbers are
    # the canonical order, whatever the order written), so echo_lit works.
    # A thrown MyError and a Mood inside `unknown` are read by name, so
    # their values stay right.
    code = (
        "import asyncio, baml_sdk as s\n"
        "from baml_sdk.baml import BamlError, NativeUnavailableError as N\n"
        "async def main():\n"
        "    assert await s.echo_int(1) == 1\n"
        "    assert await s.echo_lit('green') == 'green' and await s.echo_lit('red') == 'red'\n"
        "    try:\n"
        "        await s.throw_my_error(7)\n"
        "        raise SystemExit('no error')\n"
        "    except BamlError as e:\n"
        "        assert e.value.code == 7 and e.value.message == 'boom', e.value\n"
        "    assert await s.echo_unknown(s.Mood.Sad) is s.Mood.Sad\n"
        "    assert await s.echo_unknown(s.Mood.Happy) is s.Mood.Happy\n"
        # A changed class inside unchanged ones, and a renamed thrown field:
        # read by name, never with the SDK's layout or class.
        "    try:\n"
        "        await s.throw_outer(1)\n"
        "        raise SystemExit('no error')\n"
        "    except BamlError as e:\n"
        "        v = e.value\n"
        "        assert v.inner.n == 1 and v.inner.s == 'x' and v.mood is s.Mood.Sad, v\n"
        "    o = await s.make_outer()\n"
        "    assert o.inner.n == 7 and o.inner.s == 'seven' and o.mood is s.Mood.Sad and o.tag == 't', o\n"
        "    try:\n"
        "        await s.throw_err3(1)\n"
        "        raise SystemExit('no error')\n"
        "    except BamlError as e:\n"
        "        assert e.value.k == 1 and 'new_name' in repr(e.value), e.value\n"
        # An SDK instance of a class the library changed cannot be allocated against v2.
        "    try:\n"
        "        await s.echo_unknown(s.OptRen(a=5, b='o'))\n"
        "        raise SystemExit('no error')\n"
        "    except (TypeError, N):\n"
        "        pass\n"
        "    o = await s.make_optren()\n"
        "    assert o.b == 'x' and 'c: 1' in repr(o), o\n"
        "    for f, a in [(s.birthday, None), (s.with_default, 1), (s.maybe_mood, None)]:\n"
        "        try:\n"
        "            await f(a)\n"
        "            raise SystemExit('no error')\n"
        "        except N as e:\n"
        "            assert 'another version of the program' in str(e), e\n"
        "    print('ok')\n"
        "asyncio.run(main())\n"
    )
    r = _run(code, v2)
    assert r.returncode == 0 and "ok" in r.stdout, r.stderr


def test_two_sdks_on_one_library_file_refuse_instead_of_losing_results():
    import os
    r = _run(
        "import asyncio, baml_sdk, twin_sdk\n"
        "assert asyncio.run(baml_sdk.echo_int(1)) == 1\n"
        "asyncio.run(twin_sdk.echo_int(2))",
        os.environ["BAML_NATIVE_LIBRARY"],
    )
    assert r.returncode != 0
    assert "already initialized in this process" in r.stderr, r.stderr


def test_a_stopped_event_pump_fails_waiting_and_later_calls():
    from baml_sdk import _baml_native as rt

    st = rt.ensure()
    real = st._next_event
    async def main():
        st._next_event = lambda *a: -4  # BAML_LIB_ERR_INTERNAL
        try:
            with pytest.raises(RuntimeError, match="event pump stopped"):
                await asyncio.wait_for(nap(20), 5)
        finally:
            st._next_event = real
        with pytest.raises(RuntimeError, match="event pump stopped"):
            await nap(1)
    try:
        asyncio.run(main())
    finally:
        st.broken = None  # let the other tests of this process go on


def test_a_function_type_is_read_from_any_site_the_library_exports():
    # v2 leaves out site_a_cb and site_a_fn, the first sites of two function
    # types; site_b_cb and site_b_fn share them and must still read the
    # member the library names (tag 16) at their union positions.
    import os
    v2 = os.environ.get("BAML_NATIVE_LIBRARY_V2")
    if not v2:
        pytest.skip("BAML_NATIVE_LIBRARY_V2 (the library packed from the changed program) not set")
    code = (
        "import asyncio, baml_sdk as s\n"
        "async def main():\n"
        "    seen = []\n"
        "    assert await s.site_b_cb(lambda m: seen.append(dict(m)) or 1) == 2\n"
        "    assert seen == [{'k': 2}, {'s': 'v'}], seen\n"
        "    f = await s.site_b_fn()\n"
        "    assert dict(f.call_sync(True)) == {'k': 2} and dict(f.call_sync(False)) == {'s': 'w'}\n"
        "    print('ok')\n"
        "asyncio.run(main())\n"
    )
    r = _run(code, v2)
    assert r.returncode == 0 and "ok" in r.stdout, r.stderr
