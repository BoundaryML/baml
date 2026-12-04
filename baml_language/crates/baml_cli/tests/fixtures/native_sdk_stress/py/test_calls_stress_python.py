"""Calls under load through the Python native SDK (calls.baml): callbacks
from many threads and many concurrent async calls, deep re-entry, random
cancellation in the middle of callbacks, function value and handle churn,
and the accounting that releases what BAML no longer holds."""

import asyncio
import gc
import json
import random
import threading
import time
from concurrent.futures import ThreadPoolExecutor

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
    """Runs the collector until `cond()` holds (or time runs out)."""
    st = rt.ensure()
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        st.drain(None)
        if cond():
            return True
        s.cs_churn_sync(50_000)
        s.cs_collect_sync()
        time.sleep(0.01)
    return cond()


def test_sync_callbacks_from_many_threads():
    def work(k):
        hits = []
        total = s.cs_call_many_sync(lambda i: hits.append(i) or i * k, 500)
        assert hits == list(range(500))
        return total

    with ThreadPoolExecutor(max_workers=16) as pool:
        totals = list(pool.map(work, range(32)))
    assert totals == [sum(range(500)) * k for k in range(32)]


def test_thousands_of_coroutine_callbacks_from_concurrent_async_calls():
    async def main():
        count = 0

        async def cb(i):
            nonlocal count
            count += 1
            if i % 7 == 0:
                await asyncio.sleep(0)
            return 1

        results = await asyncio.gather(*(s.cs_call_many(cb, 50) for _ in range(200)))
        return results, count

    results, count = asyncio.run(main())
    assert results == [50] * 200 and count == 10_000


def test_deep_reentry_sync_and_async():
    def down(n):
        return s.cs_descend_sync(down, n - 1)

    assert s.cs_descend_sync(down, 40) == 40

    async def adown(n):
        return await s.cs_descend(adown, n - 1)

    assert asyncio.run(s.cs_descend(adown, 40)) == 40


def test_callbacks_from_spawned_tasks():
    assert s.cs_in_tasks_sync(lambda x: x * 10, 3) == 60
    assert asyncio.run(s.cs_in_tasks(lambda x: x, 4)) == 7


def test_random_cancellation_during_callbacks_leaves_nothing_behind():
    st = rt.ensure()

    async def main():
        rng = random.Random(7)

        async def cb(i):
            await asyncio.sleep(rng.random() / 100)
            return 1

        tasks = [asyncio.create_task(s.cs_call_many(cb, 20)) for _ in range(300)]
        await asyncio.sleep(0.02)
        for t in tasks[::3]:
            t.cancel()
        done = await asyncio.gather(*tasks, return_exceptions=True)
        return done

    done = asyncio.run(main())
    ok = [d for d in done if d == 20]
    cancelled = [d for d in done if isinstance(d, asyncio.CancelledError)]
    assert len(ok) + len(cancelled) == 300, [d for d in done if d != 20 and not isinstance(d, asyncio.CancelledError)][:3]
    assert len(cancelled) >= 1
    assert settle(lambda: not st.pending and not st.call_tasks and not st.running)
    assert settle(lambda: not st.abandoned and not st.abandoned_pins)


def test_function_values_and_handles_churn_back_to_where_they_started():
    gc.collect()
    base = stats()["handles"]
    for i in range(2000):
        add = s.cs_adder_sync(i)
        assert add.call_sync(1) == i + 1
        box = s.cs_box_sync(lambda x, i=i: x + i)
        assert s.cs_unbox_sync(box, 1) == i + 1
        del add, box
    gc.collect()
    assert stats()["handles"] <= base + 5


def test_host_functions_baml_no_longer_holds_are_let_go():
    st = rt.ensure()
    before = len(st.host_fns)
    for i in range(3000):
        s.cs_call_many_sync(lambda x, i=i: i, 1)
    assert settle(lambda: len(st.host_fns) < before + 100), len(st.host_fns)
