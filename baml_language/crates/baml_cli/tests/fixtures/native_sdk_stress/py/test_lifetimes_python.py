"""Lifetimes under concurrency through the Python native SDK (calls.baml):
each test reproduces one finding of the concurrency review and fails on the
code before its fix. Every table the runtime keeps, and the library's own
counters, must come back to where they started."""

import asyncio
import contextvars
import gc
import json
import os
import random
import subprocess
import sys
import textwrap
import threading
import time

import pytest

import baml_sdk as s
from baml_sdk import _baml_native as rt


def stats():
    import ctypes

    lib = rt.ensure().lib
    lib.baml_lib_stats.restype = ctypes.c_size_t
    lib.baml_lib_stats.argtypes = [ctypes.c_char_p, ctypes.c_size_t]
    n = lib.baml_lib_stats(None, 0)
    buf = ctypes.create_string_buffer(n + 256)
    n = lib.baml_lib_stats(buf, n + 256)
    return json.loads(buf.raw[:n])


def settle(cond, seconds=30.0):
    """Runs both collectors until `cond()` holds (or time runs out)."""
    st = rt.ensure()
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        gc.collect()
        st.drain(None)
        if cond():
            return True
        s.cs_churn_sync(30_000)
        s.cs_collect_sync()
        time.sleep(0.01)
    return cond()


def quiet():
    st = rt.ensure()
    return not (st.pending or st.early or st.abandoned or st.running or st.call_tasks or st.open_seqs)


class Boom(Exception):
    pass


def test_exception_identity_while_both_heaps_churn():
    # A callback's exception comes back as the same object, always: the
    # runtime used to forget the exception's host value when its drop notice
    # arrived, before decoding the result that named it (0.3 to 5% of raises).
    async def churn(stop):
        while not stop.is_set():
            await s.cs_churn(20_000)

    async def main():
        stop = asyncio.Event()
        churners = [asyncio.create_task(churn(stop)) for _ in range(4)]
        misses = 0
        for i in range(1500):
            err = Boom(i)

            def cb(x, err=err):
                raise err

            try:
                await s.cs_pass_host_error(cb, i)
            except Boom as e:
                misses += e is not err
            except BaseException:  # noqa: BLE001
                misses += 1
            else:
                misses += 1
        stop.set()
        await asyncio.gather(*churners)
        return misses

    assert asyncio.run(main()) == 0

    missed = []

    def sync_raises(k):
        for i in range(200):
            err = Boom(k, i)

            def cb(x, err=err):
                raise err

            try:
                s.cs_pass_host_error_sync(cb, i)
            except Boom as e:
                if e is not err:
                    missed.append(i)
            except BaseException:  # noqa: BLE001
                missed.append(i)
            else:
                missed.append(i)
            if i % 20 == 0:
                s.cs_churn_sync(20_000)

    threads = [threading.Thread(target=sync_raises, args=(k,)) for k in range(8)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    assert missed == []

    # A callback handed the HostCallable sees the original exception.
    none_seen = []
    for i in range(500):
        err = Boom(i)

        def f(x, err=err):
            raise err

        def g(hc, err=err):
            if hc.field_handle.value is not err:
                none_seen.append(i)
            return 1

        assert s.cs_catch_pass_sync(f, g, i) == 1
    assert none_seen == []
    st = rt.ensure()
    assert settle(lambda: not st.host_values and quiet())


def test_a_callback_exception_that_cannot_be_printed():
    # Every host call gets a reply, whatever fails while building it.
    class Weird(Exception):
        def __str__(self):
            raise ValueError("no text")

    weird = Weird()

    def cb(x):
        raise weird

    with pytest.raises(Weird) as e:
        s.cs_call_many_sync(cb, 1)
    assert e.value is weird

    async def main():
        with pytest.raises(Weird):
            await asyncio.wait_for(s.cs_call_many(cb, 1), 10)

    asyncio.run(main())
    st = stats()
    assert st["calls_in_flight"] == 0 and st["host_calls_waiting"] == 0

    # A lone surrogate in the message: still the same object.
    odd = ValueError("bad \ud800 text")

    def cb2(x):
        raise odd

    with pytest.raises(ValueError) as e:
        s.cs_call_many_sync(cb2, 1)
    assert e.value is odd


def test_results_of_cancelled_calls_release_their_handles():
    gc.collect()
    base = stats()["handles"]

    async def main():
        for i in range(600):
            t = asyncio.ensure_future(s.cs_adder(i))
            for _ in range(i % 4):
                await asyncio.sleep(0)
            t.cancel()
            try:
                await t
            except asyncio.CancelledError:
                pass

    asyncio.run(main())
    assert settle(lambda: stats()["handles"] <= base + 2), stats()["handles"] - base


def test_handles_in_unknown_positions():
    gc.collect()
    base = stats()["handles"]
    for i in range(200):
        # A function value or future through `unknown` (tag 12): owned and
        # released; the library does not call a function value of no exact
        # type.
        f = s.cs_fn_unknown_sync(3)
        with pytest.raises(rt.NativeUnavailableError):
            f.call_sync(4)
        fut = s.cs_future_unknown_sync(1)
        assert repr(fut) == "<future>"
        assert s.cs_give_fn_sync(lambda g: 7 if isinstance(g, rt.NativeClosure) else 0, 2) == 7
        del f, fut
    assert settle(lambda: stats()["handles"] <= base + 2)


def test_refused_arguments_let_go_of_what_they_registered():
    st = rt.ensure()
    before = len(st.host_fns)
    for i in range(2000):
        with pytest.raises(TypeError):
            s.cs_call_many_sync(lambda x: x, "not an int")
        with pytest.raises(Exception):  # noqa: B017 - InvalidArgument
            s.cs_call_many_sync(lambda x: x)
    assert len(st.host_fns) <= before
    gc.collect()
    base = stats()["handles"]
    box = s.cs_box_sync(lambda x: x + 1)
    worker_err = []

    def bad_unbox():
        try:
            with pytest.raises(TypeError):
                s.cs_unbox_sync(box, "nope")
        except BaseException as e:  # noqa: BLE001
            worker_err.append(e)

    t = threading.Thread(target=bad_unbox)
    t.start()
    t.join()
    if worker_err:
        raise worker_err[0]
    del box
    assert settle(lambda: stats()["handles"] <= base)


def test_handles_a_callback_returns_are_released():
    gc.collect()
    base = stats()["handles"]
    token = s.cs_token_sync()

    worker_err = []

    def one():
        try:
            assert s.cs_ret_token_sync(lambda x: token, 1) == 2
        except BaseException as e:  # noqa: BLE001
            worker_err.append(e)

    for _ in range(100):
        t = threading.Thread(target=one)
        t.start()
        t.join()
        if worker_err:
            raise worker_err[0]
    del token
    assert settle(lambda: stats()["handles"] <= base), stats()["handles"] - base


def test_late_replies_keep_nothing_and_deadlines_cancel_callbacks():
    st = rt.ensure()
    started = 0
    cancelled = []

    async def cb(x):
        nonlocal started
        started += 1
        try:
            await asyncio.sleep(0.3)
        except asyncio.CancelledError:
            cancelled.append(x)
            raise
        raise Boom("x" * 100_000)

    async def main():
        for i in range(40):
            with pytest.raises(asyncio.CancelledError):
                await s.cs_call_many(cb, 1, _baml={"timeout_ms": 20})

    asyncio.run(main())
    assert started > 0
    assert len(cancelled) == started
    assert settle(lambda: not st.host_values and quiet())


def test_host_values_of_refused_calls_are_not_counted():
    st = rt.ensure()
    kept = []

    def f(x):
        raise Boom("kept")

    def g(hc):
        kept.append(hc)
        return 1

    assert s.cs_catch_pass_sync(f, g, 1) == 1
    hc = kept.pop()
    for _ in range(100):
        with pytest.raises(TypeError):
            s.cs_hc_msg_sync(hc, "not an int")
    assert s.cs_hc_msg_sync(hc, 1) == "Boom: kept"
    del hc
    assert settle(lambda: not st.host_values)


def run_script(code, timeout=60):
    env = dict(os.environ)
    return subprocess.run(
        [sys.executable, "-c", textwrap.dedent(code)], capture_output=True, text=True, timeout=timeout, env=env,
        cwd=os.path.dirname(os.path.abspath(__file__)),
    )


def test_the_event_reader_takes_any_descriptor_number():
    r = run_script(
        """
        import resource, threading, os
        soft, hard = resource.getrlimit(resource.RLIMIT_NOFILE)
        resource.setrlimit(resource.RLIMIT_NOFILE, (min(4096, hard), hard))
        files = [open(os.devnull) for _ in range(1100)]
        import baml_sdk as s
        from baml_sdk import _baml_native as rt
        assert rt.ensure().fd >= 1024, rt.ensure().fd
        got = threading.Event()
        s.cs_late_many_sync(lambda k: got.set() or 0, 1, 20)
        assert got.wait(20), "the late callback never ran"
        print("ok")
        """
    )
    assert r.returncode == 0 and "ok" in r.stdout, r.stderr[-2000:]


def test_late_host_calls_run_on_a_bounded_pool():
    done = threading.Semaphore(0)
    peak = [threading.active_count()]
    base = threading.active_count()

    def cb(k):
        peak[0] = max(peak[0], threading.active_count())
        time.sleep(0.05)
        done.release()
        return 0

    assert s.cs_late_many_sync(cb, 300, 5) == 0
    for _ in range(300):
        assert done.acquire(timeout=60)
    assert peak[0] <= base + 40, peak[0] - base


def test_a_sync_program_reports_failures_nobody_awaited():
    r = run_script(
        """
        import time
        import baml_sdk as s
        from baml_sdk._baml_native import set_unhandled_spawn_error_handler
        seen = []
        set_unhandled_spawn_error_handler(lambda e, c: seen.append(e))
        assert s.cs_fail_unawaited_sync(5) == 0
        deadline = time.monotonic() + 30
        while not seen and time.monotonic() < deadline:
            s.cs_churn_sync(50_000)
            s.cs_collect_sync()
            time.sleep(0.02)
        print("handled", seen[0].value.code if seen else None)
        """
    )
    assert "handled 5" in r.stdout, (r.stdout, r.stderr[-2000:])


def test_coroutine_callbacks_on_the_sync_path_use_the_running_call_context():
    # A coroutine function kept in a BAML object, made under context "A" and
    # invoked by a sync call on another thread under "B", sees "B".
    cv = contextvars.ContextVar("cv", default="unset")

    async def cb(x):
        return 1 if cv.get() == "B" else 0

    def make():
        cv.set("A")
        return s.cs_box_sync(cb)

    holder = []
    t = threading.Thread(target=lambda: holder.append(make()))
    t.start()
    t.join()
    out = []

    def in_b():
        cv.set("B")
        out.append(s.cs_unbox_sync(holder[0], 1))

    t = threading.Thread(target=in_b)
    t.start()
    t.join()
    assert out == [1]


def test_soak_concurrent_calls_cancels_and_deadlines_leave_nothing():
    gc.collect()
    st = rt.ensure()
    base_handles = stats()["handles"]
    base_fns = len(st.host_fns)
    cv = contextvars.ContextVar("cv", default=None)
    counts = dict(calls=0, wrong=0, ctx=0, errors=0)
    lock = threading.Lock()

    def bump(k):
        with lock:
            counts[k] += 1

    async def worker(tid, wid, deadline):
        rnd = random.Random(tid * 1000 + wid)
        while time.monotonic() < deadline:
            tag = (tid, wid, rnd.random())
            cv.set(tag)
            n = rnd.randint(1, 10)

            async def acb(i, tag=tag):
                if cv.get() != tag:
                    bump("ctx")
                if rnd.random() < 0.3:
                    await asyncio.sleep(0)
                return i * 7 + tid

            def scb(i, tag=tag):
                if cv.get() != tag:
                    bump("ctx")
                return i * 7 + tid

            cb = acb if rnd.random() < 0.5 else scb
            want = sum(i * 7 + tid for i in range(n))
            r = rnd.random()
            try:
                if r < 0.1:
                    t = asyncio.ensure_future(s.cs_call_many(cb, n))
                    await asyncio.sleep(rnd.random() * 0.003)
                    t.cancel()
                    try:
                        got = await t
                    except asyncio.CancelledError:
                        continue
                elif r < 0.2:
                    try:
                        got = await asyncio.wait_for(s.cs_nap_loop(cb, n, 1), rnd.random() * 0.01)
                    except (asyncio.TimeoutError, TimeoutError):
                        continue
                elif r < 0.25:
                    try:
                        got = await s.cs_nap_loop(cb, n, 1, _baml={"timeout_ms": rnd.randint(1, 10)})
                    except asyncio.CancelledError:
                        continue
                elif r < 0.3:
                    err = Boom(tag)

                    def raiser(x, err=err):
                        raise err

                    try:
                        await s.cs_pass_host_error(raiser, 1)
                    except Boom as e:
                        if e is not err:
                            bump("wrong")
                    else:
                        bump("wrong")
                    bump("calls")
                    continue
                elif r < 0.35:
                    add = await s.cs_adder(n)
                    got = add.call_sync(0)
                    want = n
                else:
                    got = await s.cs_call_many(cb, n)
                bump("calls")
                if got != want:
                    bump("wrong")
            except BaseException:  # noqa: BLE001
                bump("errors")

    def thread_main(tid, deadline):
        async def m():
            await asyncio.gather(*(worker(tid, w, deadline) for w in range(40)))

        asyncio.run(m())

    def sync_main(tid, deadline):
        rnd = random.Random(tid)
        while time.monotonic() < deadline:
            n = rnd.randint(1, 10)
            try:
                if s.cs_call_many_sync(lambda i: i, n) != sum(range(n)):
                    bump("wrong")
                bump("calls")
            except BaseException:  # noqa: BLE001
                bump("errors")

    deadline = time.monotonic() + float(os.environ.get("BAML_SOAK_SECONDS", "15"))
    threads = [threading.Thread(target=thread_main, args=(t, deadline)) for t in range(4)]
    threads += [threading.Thread(target=sync_main, args=(t, deadline)) for t in range(2)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    assert counts["calls"] > 1000 and counts["wrong"] == 0 and counts["ctx"] == 0 and counts["errors"] == 0, counts

    def clean():
        lib = stats()
        return (
            quiet()
            and not st.host_values
            and len(st.host_fns) <= base_fns
            and not st.deferred_drops
            and lib["handles"] <= base_handles
            and lib["calls_in_flight"] == 0
            and lib["host_calls_waiting"] == 0
        )

    assert settle(clean, 60), (stats(), len(st.host_fns) - base_fns, len(st.host_values))


# -- the verification of the fix pass ------------------------------------------


def host_error_raises(n):
    for i in range(n):
        err = Boom(i)

        def cb(x, err=err):
            raise err

        try:
            s.cs_pass_host_error_sync(cb, i)
        except Boom:
            pass


def test_exit_does_not_wait_for_late_callbacks():
    # Late host calls run on daemon threads: one that never returns does not
    # keep the process alive (exit used to wait for every queued one).
    r = run_script(
        """
        import threading
        import baml_sdk as s
        started = threading.Event()
        def cb(k):
            started.set()
            threading.Event().wait()
            return 0
        s.cs_late_many_sync(cb, 3, 5)
        assert started.wait(20), "the late callback never ran"
        print("ok", flush=True)
        """,
        timeout=40,
    )
    assert r.returncode == 0 and "ok" in r.stdout, r.stderr[-2000:]


def test_a_result_posted_to_a_closed_loop_is_released():
    # A result handed to a loop that closed before running it used to stay
    # "open" for ever, and no host value was released again.
    st = rt.ensure()
    assert s.cs_call_many_sync(lambda x: x, 1) == 0  # the event thread runs
    loop = asyncio.new_event_loop()
    task = loop.create_task(s.cs_wait(200))
    loop.run_until_complete(asyncio.sleep(0.05))
    time.sleep(0.6)  # the result arrives and is posted to the stopped loop
    loop.close()
    del task, loop
    gc.collect()
    assert settle(lambda: not st.open_seqs, 10), st.open_seqs
    host_error_raises(300)
    assert settle(lambda: not st.host_values and not st.deferred_drops), len(st.host_values)


def test_asyncio_run_cancelling_calls_leaves_nothing_open():
    # The natural way to the above: asyncio.run ends with calls in flight.
    st = rt.ensure()

    async def main():
        def cb(x):
            raise Boom(x)

        for i in range(20):
            asyncio.ensure_future(s.cs_pass_host_error(cb, i))
            asyncio.ensure_future(s.cs_nap_loop(lambda k: 0, 3, 2))
        await asyncio.sleep(0.003)

    for _ in range(150):
        asyncio.run(main())
    assert settle(lambda: not st.open_seqs and not st.host_values and quiet()), (
        len(st.open_seqs), len(st.host_values), len(st.call_tasks)
    )


def test_a_long_callback_does_not_hold_back_host_value_releases():
    # A sync call used to hold back every host value release in the process
    # until it returned; while its callback runs, it no longer does.
    st = rt.ensure()
    release = threading.Event()

    def slow(x):
        release.wait(30)
        return 0

    th = threading.Thread(target=lambda: s.cs_call_many_sync(slow, 1))
    th.start()
    try:
        time.sleep(0.2)
        host_error_raises(300)
        assert settle(lambda: not st.host_values, 10), len(st.host_values)
    finally:
        release.set()
        th.join()


def test_a_kept_callback_does_not_pile_up_what_its_replies_send():
    # Handles a callback returns were kept until the callback itself was
    # dropped; now until the call that called it ends.
    token = s.cs_token_sync()
    ref = rt.handle_ref(token)
    holder = s.cs_holder_sync(lambda k: token)
    for _ in range(5):
        assert s.cs_holder_run_sync(holder, 200) == 200
        assert ref.pins == 0, ref.pins
    del holder


def test_a_finalizer_that_calls_baml_does_not_deadlock():
    # The collector can run a finalizer while the runtime holds a lock (on
    # the event thread, or on this one); a BAML call there used to deadlock.
    r = run_script(
        """
        import gc
        import baml_sdk as s
        gc.set_threshold(5)

        class Cyc:
            def __init__(self):
                self.me = self

            def __del__(self):
                s.cs_churn_sync(1)

        def cb(x):
            Cyc()
            raise ValueError(x)

        for i in range(3000):
            Cyc()
            try:
                s.cs_pass_host_error_sync(cb, i)
            except ValueError:
                pass
        print("ok", flush=True)
        """,
        timeout=90,
    )
    assert r.returncode == 0 and "ok" in r.stdout, r.stderr[-2000:]



def test_a_finalizer_that_calls_baml_while_the_library_loads_is_refused_and_it_loads_once():
    # A collection while this thread loads the library runs a finalizer that
    # calls BAML: that call is refused with a clear error, and the library is
    # loaded once (a second load would fail with ALREADY, and the error would
    # stay for the life of the process). The collection is forced inside the
    # load, at the library path lookup (where the guard used to come too
    # late) and at the state's creation, so it happens on every version.
    r = run_script(
        """
        import gc, os
        import baml_sdk as s
        from baml_sdk import _baml_native as rt

        refused = []

        class Cyc:
            def __init__(self):
                self.me = self

            def __del__(self):
                try:
                    s.cs_churn_sync(1)
                    refused.append("ran")
                except RuntimeError as e:
                    refused.append(str(e))

        def collect():
            Cyc()
            gc.collect()

        lib = os.environ.pop("BAML_NATIVE_LIBRARY")

        def path_with_a_collection():
            collect()
            return lib

        real_state = rt._State

        def state_with_a_collection(*a, **k):
            collect()
            return real_state(*a, **k)

        rt._default_library_path = path_with_a_collection
        rt._State = state_with_a_collection
        assert s.cs_churn_sync(1) is not None
        assert rt._load_error is None, rt._load_error
        assert len(refused) == 2, refused
        assert all("while this thread loads the BAML library" in m for m in refused), refused
        # Once loaded, a finalizer's call runs.
        refused.clear()
        collect()
        assert refused == ["ran"], refused
        print("ok", flush=True)
        """,
        timeout=60,
    )
    assert r.returncode == 0 and "ok" in r.stdout, r.stdout[-2000:] + r.stderr[-2000:]


def test_handles_a_kept_callback_returns_are_released_at_each_reply():
    # The library keeps the handles of a reply it accepted until it has read
    # it, so the runtime lets go of them as soon as the reply is handed over:
    # 100,000 handles returned by a callback that stays registered do not
    # pile up, during the call or after it.
    gc.collect()
    base = stats()["handles"]
    peak = [0]

    def make(k):
        if k % 10_000 == 0:
            gc.collect()
            peak[0] = max(peak[0], stats()["handles"] - base)
        return s.cs_token_sync()

    holder = s.cs_holder_sync(make)
    assert s.cs_holder_run_sync(holder, 100_000) == 100_000
    assert peak[0] < 2_000, peak[0]
    # The holder (one handle) still holds the callback.
    assert settle(lambda: stats()["handles"] <= base + 1), stats()["handles"] - base
    del holder


def test_user_code_that_raises_fails_only_its_own_host_call():
    # Whatever a callback's result or a coroutine raises (a result whose
    # __class__ or attribute lookup raises, BaseException subclasses) fails
    # that one host call; the event reader and other calls go on.
    class BadClass:
        @property
        def __class__(self):
            raise RuntimeError("no class")

    class BadAttr:
        def __getattribute__(self, k):
            raise KeyboardInterrupt("attr")

    st = rt.ensure()
    for v in (BadClass(), BadAttr()):
        with pytest.raises(BaseException):
            s.cs_call_many_sync(lambda x, v=v: v, 1)
        with pytest.raises(BaseException):
            asyncio.run(s.cs_call_many(lambda x, v=v: v, 1))
    for exc in (KeyboardInterrupt("k"), SystemExit(3), GeneratorExit(), asyncio.CancelledError("c")):
        async def coro(x, exc=exc):
            raise exc

        def plain(x, exc=exc):
            raise exc

        for run in (lambda: asyncio.run(s.cs_call_many(coro, 1)), lambda: s.cs_call_many_sync(coro, 1),
                    lambda: s.cs_call_many_sync(plain, 1)):
            with pytest.raises(BaseException) as e:
                run()
            assert e.type is type(exc) or isinstance(e.value, asyncio.CancelledError), (exc, e.value)
    assert st.broken is None
    assert s.cs_call_many_sync(lambda x: x, 3) == 3
    assert asyncio.run(s.cs_call_many(lambda x: x, 3)) == 3
    assert settle(lambda: quiet() and not st.host_values)


def test_a_handle_released_while_its_call_is_encoded_is_never_named():
    # A release on another thread lands between the encoder's "is it still
    # open" check and its pin: the check and the pin are one step, so the
    # call refuses the closed value itself, and never names a handle the
    # runtime already released (which the library refuses, since 2d7a79548e).
    box = s.cs_box_sync(lambda x: x + 1)
    ref = box._ref
    real = rt._pin_lock
    main = threading.current_thread()
    fired = []

    class CloseOnFirstPin:
        """The pin lock, which runs `close` on another thread when this
        thread first takes it."""

        def __enter__(self):
            if not fired and threading.current_thread() is main:
                fired.append(True)
                t = threading.Thread(target=ref.close)
                t.start()
                t.join()
            return real.__enter__()

        def __exit__(self, *exc):
            return real.__exit__(*exc)

    rt._pin_lock = CloseOnFirstPin()
    try:
        with pytest.raises(TypeError, match="was closed"):
            s.cs_unbox_sync(box, 1)
    finally:
        rt._pin_lock = real
    assert fired and ref.closed and ref.pins == 0
