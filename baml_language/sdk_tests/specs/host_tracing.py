
from __future__ import annotations

import asyncio
import contextvars
import functools
import multiprocessing
import threading
from concurrent.futures import ThreadPoolExecutor
from typing import AsyncGenerator, Generator

from baml_sdk import trace
from baml_sdk import tracing_examples as baml


def scenario_shared_host_and_baml_options():
    options = trace.span(inputs=True, output=True).context(
        metadata={"component": "api"}
    )

    @trace.instrument(options, name="request")
    def request(value: int) -> int:
        return baml.echo(value, _baml={"trace": options})

    assert request(7) == 7

def scenario_decorator_forms():
    @trace.instrument
    def bare():
        return 1

    @trace.instrument()
    def factory():
        return 2

    @trace.instrument(None)
    def null_options():
        return 3

    @trace.instrument(trace.options(), name="display")
    def explicit_options():
        return 4

    assert (bare(), factory(), null_options(), explicit_options()) == (1, 2, 3, 4)

def scenario_arguments_and_sync_execution():
    caller_thread = threading.get_ident()
    result = object()

    @trace.instrument
    def work(first, /, second=2, *rest, flag=True, **kwargs):
        assert threading.get_ident() == caller_thread
        assert (first, second, rest, flag, kwargs) == (
            1,
            3,
            (4, 5),
            False,
            {"extra": 6},
        )
        return result

    assert work(1, 3, 4, 5, flag=False, extra=6) is result

def scenario_application_trace_parameter():
    value = object()

    @trace.instrument
    def work(*, _baml):
        return _baml

    assert work(_baml=value) is value

def scenario_methods():
    class Service:
        def __init__(self, prefix):
            self.prefix = prefix

        @trace.instrument(name="process")
        def process(self, value):
            return self.normalize(value)

        @trace.instrument(name="normalize")
        def normalize(self, value):
            return self.prefix + value.strip()

        @staticmethod
        @trace.instrument(name="static")
        def static(value):
            return value + 1

        @classmethod
        @trace.instrument(name="class")
        def make(cls):
            return cls("hello ")

    assert Service.make().process(" world ") == "hello world"
    assert Service.static(6) == 7

def scenario_returning_iterator():
    iterator = iter([1, 2])

    @trace.instrument
    def make_iterator():
        return iterator

    assert make_iterator() is iterator
    assert next(iterator) == 1
    assert next(iterator) == 2

def scenario_inert_construction():
    assert trace.current_context().distinct_id is None
    assert trace.current_context().metadata == {}
    options = trace.context(distinct_id="unused", metadata={"request": "unused"})

    @trace.instrument(options)
    def never_called():
        raise AssertionError("Body must not run")

    assert callable(never_called)
    assert trace.current_context().distinct_id is None
    assert trace.current_context().metadata == {}

def scenario_builder_composition():
    base = trace.context(metadata={"stage": "prepare"})
    span = base.timing().span(output=True)
    timing = span.mode(trace.Mode.Timing)
    default = timing.mode(None)

    assert base.inspect().mode is None
    assert span.inspect().mode == trace.Mode.Span
    assert span.inspect().capture.output is True
    assert timing.inspect().mode == trace.Mode.Timing
    assert timing.inspect().capture.output is True
    assert default.inspect().mode is None
    assert default.inspect().context.metadata == {"stage": "prepare"}

def scenario_detached_snapshots():
    supplied = {"tenant": "acme"}
    options = trace.context(metadata=supplied)
    supplied["tenant"] = "changed outside"
    options.inspect().context.metadata["tenant"] = "changed snapshot"
    assert options.inspect().context.metadata == {"tenant": "acme"}

    @trace.instrument(options)
    def work():
        snapshot = trace.current_context()
        snapshot.metadata["tenant"] = "edited"
        assert trace.current_context().metadata == {"tenant": "acme"}

    work()
    assert trace.current_context().metadata == {}


def scenario_context_inheritance():
    @trace.instrument(
        trace.context(distinct_id="alice", metadata={"keep": 1, "drop": 2})
    )
    def parent():
        first = baml.read_context(
            _baml={
                "trace": trace.context(
                    distinct_id=None, metadata={"drop": None, "new": True}
                )
            }
        )
        assert first.distinct_id == "alice"
        assert first.metadata == {"keep": 1, "new": True}

        second = baml.read_context(_baml={"trace": trace.context(distinct_id="bob")})
        assert second.distinct_id == "bob"
        assert second.metadata == {"keep": 1, "drop": 2}

        third = baml.read_context(_baml={"trace": trace.context()})
        assert third.distinct_id == "alice"
        assert third.metadata == {"keep": 1, "drop": 2}
        assert trace.current_context().metadata == {"keep": 1, "drop": 2}

    parent()

def scenario_options_from_helper():
    def settings():
        return trace.context(metadata={"stage": "selected"})

    @trace.instrument(trace.context(metadata={"stage": "parent"}))
    def parent():
        options = settings()
        assert trace.current_context().metadata == {"stage": "parent"}
        assert baml.read_context(_baml={"trace": options}).metadata == {
            "stage": "selected"
        }
        assert baml.read_context().metadata == {"stage": "parent"}

    parent()

def scenario_identity_learned_later():
    @trace.instrument
    def request():
        user_id = "user-7"

        @trace.instrument(trace.context(distinct_id=user_id))
        def authenticated_work():
            return baml.read_context()

        assert authenticated_work().distinct_id == user_id
        assert trace.current_context().distinct_id is None
        assert baml.read_context().distinct_id is None

    request()

def scenario_wrapper_creation_context():
    @trace.instrument(trace.context(metadata={"request": "A"}), name="creator")
    def creator():
        @trace.instrument(name="child")
        def child():
            return trace.current_context()

        return child

    @trace.instrument(trace.context(metadata={"request": "B"}), name="caller")
    def caller(child):
        return child()

    assert caller(creator()).metadata == {"request": "B"}

def scenario_reused_options():
    options = trace.span(output=True).context(metadata={"component": "extract"})

    @trace.instrument(options, name="prepare")
    def prepare(value):
        return baml.echo(value, _baml={"trace": options})

    assert prepare(1) == 1
    assert prepare(2) == 2

def scenario_recording_disabled():
    @trace.instrument(trace.context(metadata={"stage": "host"}))
    def parent():
        assert baml.read_context(
            _baml={"trace": trace.context(metadata={"stage": "baml"})}
        ).metadata == {"stage": "baml"}
        assert trace.current_context().metadata == {"stage": "host"}

    parent()
    assert trace.current_context().metadata == {}

async def scenario_fixed_context_after_child_error():
    failure = ValueError("child failed")

    @trace.instrument(trace.context(metadata={"stage": "child"}))
    async def child():
        raise failure

    @trace.instrument(trace.context(metadata={"stage": "parent"}))
    async def parent():
        before = trace.current_context()
        try:
            await child()
        except ValueError as caught:
            assert caught is failure
        else:
            raise AssertionError("Expected child failure")
        await asyncio.sleep(0)
        assert (
            trace.current_context().metadata == before.metadata == {"stage": "parent"}
        )

    await parent()

def scenario_hidden_host_and_baml():
    @trace.instrument(trace.hidden().context(metadata={"host_stage": "hidden"}))
    def hidden_host():
        return baml.middle(
            _baml={"trace": trace.hidden().context(metadata={"baml_stage": "hidden"})}
        )

    @trace.instrument(trace.context(metadata={"request": "r1"}), name="parent")
    def parent():
        assert hidden_host().metadata == {
            "request": "r1",
            "host_stage": "hidden",
            "baml_stage": "hidden",
        }
        assert baml.read_context().metadata == {"request": "r1"}

    parent()

def scenario_timing_retention():
    @trace.instrument(
        trace.timing().context(metadata={"stage": "prepare"}), name="prepare"
    )
    def prepare():
        return baml.read_context()

    @trace.instrument(name="request")
    def request():
        assert prepare().metadata == {"stage": "prepare"}
        assert baml.echo(7) == 7

    request()

def scenario_unretained_root():
    @trace.instrument(
        trace.timing().context(metadata={"request": "r1"}), name="request"
    )
    def request():
        assert baml.echo(1) == 1
        assert baml.echo(2) == 2

    request()

def scenario_stacked_instrumentation():
    @trace.instrument(trace.context(metadata={"stage": "outer"}), name="outer")
    @trace.instrument(trace.context(metadata={"stage": "inner"}), name="inner")
    def work():
        assert trace.current_context().metadata == {"stage": "inner"}
        return baml.read_context()

    assert work().metadata == {"stage": "inner"}

def scenario_retry_order():
    def retry_once(fn):
        @functools.wraps(fn)
        def wrapped(*args, **kwargs):
            try:
                return fn(*args, **kwargs)
            except ValueError:
                return fn(*args, **kwargs)

        return wrapped

    attempts = {"whole": 0, "each": 0}

    def body(key):
        attempts[key] += 1
        if attempts[key] == 1:
            raise ValueError("retry")
        return 7

    whole = trace.instrument(retry_once(body), name="whole")
    each = retry_once(trace.instrument(body, name="attempt"))
    assert whole("whole") == each("each") == 7

def scenario_cache_order():
    @trace.instrument(name="outside")
    @functools.lru_cache()
    def outside(value):
        return value

    @functools.lru_cache()
    @trace.instrument(name="inside")
    def inside(value):
        return value

    assert outside(1) == outside(1) == inside(1) == inside(1) == 1

async def scenario_async_execution_environment():
    caller_task = asyncio.current_task()
    caller_loop = asyncio.get_running_loop()
    application_context = contextvars.ContextVar("application", default="before")
    result = object()

    @trace.instrument
    async def work():
        assert asyncio.current_task() is caller_task
        assert asyncio.get_running_loop() is caller_loop
        application_context.set("changed by body")
        await asyncio.sleep(0)
        assert asyncio.current_task() is caller_task
        return result

    assert await work() is result
    assert application_context.get() == "changed by body"
    assert trace.current_context().metadata == {}

async def scenario_coroutine_creation():
    values = [1]

    @trace.instrument(trace.span(inputs=True, output=True), name="work")
    async def work(items):
        return sum(items)

    coroutine = work(values)
    values.append(2)
    assert await coroutine == 3
    never_started = work(values)
    never_started.close()

async def scenario_coroutine_first_execution():
    @trace.instrument(name="work")
    async def work():
        return trace.current_context()

    @trace.instrument(trace.context(metadata={"request": "A"}), name="create")
    def create():
        return work()

    @trace.instrument(trace.context(metadata={"request": "B"}), name="consume")
    async def consume(coroutine):
        return await coroutine

    assert (await consume(create())).metadata == {"request": "B"}

async def scenario_child_outlives_parent():
    release = asyncio.Event()

    @trace.instrument(name="child")
    async def child():
        await release.wait()
        assert trace.current_context().metadata == {"request": "A"}
        return await baml.echo_async(7)

    @trace.instrument(trace.context(metadata={"request": "A"}), name="launch")
    async def launch():
        return asyncio.create_task(child())

    task = await launch()
    release.set()
    assert await task == 7

async def scenario_awaiting_running_task():
    entered, release = asyncio.Event(), asyncio.Event()

    @trace.instrument(name="child")
    async def child():
        entered.set()
        await release.wait()
        return trace.current_context()

    @trace.instrument(trace.context(metadata={"request": "A"}), name="launch")
    async def launch():
        return asyncio.create_task(child())

    @trace.instrument(trace.context(metadata={"request": "B"}), name="consume")
    async def consume(task):
        release.set()
        result = await task
        assert trace.current_context().metadata == {"request": "B"}
        return result

    task = await launch()
    await entered.wait()
    assert (await consume(task)).metadata == {"request": "A"}

async def scenario_concurrent_requests():
    arrivals = 0
    all_entered = asyncio.Event()

    async def request(request_id):
        @trace.instrument(
            trace.context(metadata={"request": request_id}), name="request"
        )
        async def body():
            async def run_child(label):
                @trace.instrument(
                    trace.context(metadata={"child": label}), name="child"
                )
                async def child():
                    nonlocal arrivals
                    arrivals += 1
                    if arrivals == 4:
                        all_entered.set()
                    await all_entered.wait()
                    expected = {"request": request_id, "child": label}
                    assert trace.current_context().metadata == expected
                    assert (await baml.read_context_async()).metadata == expected
                    assert trace.current_context().metadata == expected

                await child()

            await asyncio.gather(run_child("left"), run_child("right"))
            assert trace.current_context().metadata == {"request": request_id}

        await body()

    await asyncio.gather(request("A"), request("B"))
    assert trace.current_context().metadata == {}

async def scenario_explicit_task_context():
    @trace.instrument(name="child")
    async def child():
        return trace.current_context()

    @trace.instrument(trace.context(metadata={"request": "A"}))
    async def parent():
        task = contextvars.Context().run(asyncio.create_task, child())
        assert (await task).metadata == {}
        assert trace.current_context().metadata == {"request": "A"}

    await parent()

async def scenario_live_lifetime():
    entered, release = asyncio.Event(), asyncio.Event()

    @trace.instrument(name="work")
    async def work():
        entered.set()
        await release.wait()
        return 7

    task = asyncio.create_task(work())
    await entered.wait()
    assert not task.done()
    release.set()
    assert await task == 7

async def scenario_concurrent_independent_roots():
    arrivals = 0
    all_entered = asyncio.Event()
    assert trace.current_context().metadata == {}

    async def run(job):
        @trace.instrument(trace.context(metadata={"job": job}), name="job")
        async def root():
            nonlocal arrivals
            arrivals += 1
            if arrivals == 10:
                all_entered.set()
            await all_entered.wait()
            expected = {"job": job}
            assert trace.current_context().metadata == expected
            assert (await baml.read_context_async()).metadata == expected
            assert trace.current_context().metadata == expected
            return job

        result = await root()
        assert trace.current_context().metadata == {}
        return result

    assert await asyncio.gather(*(run(job) for job in range(10))) == list(range(10))
    assert trace.current_context().metadata == {}

async def scenario_mixed_children_under_async_parent():
    caller_thread = threading.get_ident()
    caller_task = asyncio.current_task()

    @trace.instrument(trace.context(metadata={"kind": "async"}), name="async_child")
    async def async_child():
        assert asyncio.current_task() is caller_task
        await asyncio.sleep(0)
        assert trace.current_context().metadata == {"request": "A", "kind": "async"}
        return 1

    @trace.instrument(trace.context(metadata={"kind": "sync"}), name="sync_child")
    def sync_child():
        assert threading.get_ident() == caller_thread
        assert trace.current_context().metadata == {"request": "A", "kind": "sync"}
        return 2

    @trace.instrument(trace.context(metadata={"request": "A"}), name="parent")
    async def parent():
        assert await async_child() == 1
        assert trace.current_context().metadata == {"request": "A"}
        assert sync_child() == 2
        assert trace.current_context().metadata == {"request": "A"}
        assert (await baml.read_context_async()).metadata == {"request": "A"}
        assert trace.current_context().metadata == {"request": "A"}

    await parent()
    assert trace.current_context().metadata == {}

async def scenario_concurrent_baml_streams_and_regular_call():
    arrivals = 0
    all_entered = asyncio.Event()

    async def consume(label):
        @trace.instrument(
            trace.context(metadata={"branch": label}), name="consume_stream"
        )
        async def body():
            nonlocal arrivals
            arrivals += 1
            if arrivals == 4:
                all_entered.set()
            await all_entered.wait()
            expected = {"request": "A", "branch": label}
            stream = await baml.stream_text_stream_async(
                label, _baml={"trace": trace.context(metadata={"operation": "stream"})}
            )
            assert trace.current_context().metadata == expected
            chunks = []
            async for chunk in stream:
                assert chunk and label.startswith(chunk)
                assert trace.current_context().metadata == expected
                chunks.append(chunk)
                await asyncio.sleep(0)
            assert chunks
            assert await stream.final() == label
            assert trace.current_context().metadata == expected
            assert (await baml.read_context_async()).metadata == expected
            return label

        return await body()

    @trace.instrument(trace.context(metadata={"branch": "regular"}), name="regular")
    async def regular():
        nonlocal arrivals
        arrivals += 1
        if arrivals == 4:
            all_entered.set()
        await all_entered.wait()
        assert (
            await baml.echo_async(
                7, _baml={"trace": trace.context(metadata={"operation": "regular"})}
            )
            == 7
        )
        expected = {"request": "A", "branch": "regular"}
        assert trace.current_context().metadata == expected
        assert (await baml.read_context_async()).metadata == expected
        return 7

    @trace.instrument(trace.context(metadata={"request": "A"}), name="request")
    async def request():
        results = await asyncio.gather(
            consume("hello"), consume("goodbye"), consume("count"), regular()
        )
        assert trace.current_context().metadata == {"request": "A"}
        return results

    assert await request() == ["hello", "goodbye", "count", 7]
    assert trace.current_context().metadata == {}

async def scenario_cancel_before_entry():
    @trace.instrument
    async def work():
        raise AssertionError("Must not enter")

    task = asyncio.create_task(work())
    task.cancel()
    try:
        await task
    except asyncio.CancelledError:
        pass
    else:
        raise AssertionError("Expected cancellation")

async def scenario_cancel_during_cleanup():
    entered, cleaning, release = asyncio.Event(), asyncio.Event(), asyncio.Event()

    @trace.instrument(trace.context(metadata={"stage": "work"}), name="work")
    async def work():
        entered.set()
        try:
            await asyncio.Event().wait()
        finally:
            cleaning.set()
            await release.wait()
            assert (await baml.read_context_async()).metadata == {"stage": "work"}

    task = asyncio.create_task(work())
    await entered.wait()
    task.cancel()
    await cleaning.wait()
    assert not task.done()
    release.set()
    try:
        await task
    except asyncio.CancelledError:
        pass
    else:
        raise AssertionError("Expected cancellation")
    assert trace.current_context().metadata == {}


async def scenario_handled_cancellation():
    entered = asyncio.Event()

    @trace.instrument(name="handled")
    async def handled():
        entered.set()
        try:
            await asyncio.Event().wait()
        except asyncio.CancelledError:
            return 7

    task = asyncio.create_task(handled())
    await entered.wait()
    task.cancel()
    assert await task == 7

    class CancelledError(Exception):
        pass

    failure = CancelledError("ordinary application failure")

    @trace.instrument(name="misleading_name")
    async def misleading_name():
        raise failure

    try:
        await misleading_name()
    except CancelledError as caught:
        assert caught is failure
    else:
        raise AssertionError("Expected application failure")

async def scenario_shielded_child():
    entered, release = asyncio.Event(), asyncio.Event()
    children = []

    @trace.instrument(name="child")
    async def child():
        entered.set()
        await release.wait()
        return trace.current_context().metadata

    @trace.instrument(trace.context(metadata={"request": "A"}), name="parent")
    async def parent():
        task = asyncio.create_task(child())
        children.append(task)
        return await asyncio.shield(task)

    task = asyncio.create_task(parent())
    await entered.wait()
    task.cancel()
    try:
        await task
    except asyncio.CancelledError:
        pass
    else:
        raise AssertionError("Expected parent cancellation")
    assert not children[0].done()
    release.set()
    assert await children[0] == {"request": "A"}

async def scenario_taskgroup_failure():
    entered = asyncio.Event()
    failure = ValueError("sibling failed")

    @trace.instrument(name="waiting")
    async def waiting():
        entered.set()
        await asyncio.Event().wait()

    @trace.instrument(name="failing")
    async def failing():
        await entered.wait()
        raise failure

    @trace.instrument(name="parent")
    async def parent():
        try:
            async with asyncio.TaskGroup() as group:
                group.create_task(waiting())
                group.create_task(failing())
        except ExceptionGroup as errors:
            assert errors.exceptions == (failure,)
        else:
            raise AssertionError("Expected TaskGroup failure")

    await parent()

async def scenario_timeout_and_completion_race():
    @trace.instrument(name="timeout")
    async def blocked():
        await asyncio.Event().wait()

    try:
        await asyncio.wait_for(blocked(), timeout=0.01)
    except TimeoutError:
        pass
    else:
        raise AssertionError("Expected timeout")

    entered, release = asyncio.Event(), asyncio.Event()

    @trace.instrument(name="race")
    async def race():
        entered.set()
        await release.wait()
        return 7

    task = asyncio.create_task(race())
    await entered.wait()
    release.set()
    task.cancel()
    try:
        assert await task == 7
    except asyncio.CancelledError:
        pass

async def scenario_to_thread():
    caller_thread = threading.get_ident()

    @trace.instrument(name="worker")
    def worker():
        assert threading.get_ident() != caller_thread
        assert trace.current_context().metadata == {"request": "A"}
        return baml.read_context()

    @trace.instrument(trace.context(metadata={"request": "A"}), name="parent")
    async def parent():
        return await asyncio.to_thread(worker)

    assert (await parent()).metadata == {"request": "A"}

def scenario_explicit_thread_context():
    @trace.instrument(name="worker")
    def worker():
        return baml.read_context()

    @trace.instrument(trace.context(metadata={"request": "A"}), name="parent")
    def parent():
        copied = contextvars.copy_context()
        with ThreadPoolExecutor(max_workers=1) as pool:
            inherited = pool.submit(copied.run, worker).result()
            independent = pool.submit(contextvars.Context().run, worker).result()
        assert inherited.metadata == {"request": "A"}
        assert independent.metadata == {}

    parent()

def scenario_reused_thread_pool_workers():
    assert trace.current_context().metadata == {}

    @trace.instrument(name="nested")
    def nested():
        return baml.read_context()

    def run(job):
        assert trace.current_context().metadata == {}

        @trace.instrument(trace.context(metadata={"job": job}), name="job")
        def root():
            expected = {"job": job}
            assert nested().metadata == expected
            assert trace.current_context().metadata == expected
            return threading.get_ident(), job

        result = root()
        assert trace.current_context().metadata == {}
        return result

    with ThreadPoolExecutor(max_workers=1) as pool:
        results = [pool.submit(run, job).result() for job in range(10)]
    assert len({thread_id for thread_id, _ in results}) == 1
    assert [job for _, job in results] == list(range(10))
    assert trace.current_context().metadata == {}

def scenario_bound_thread_handoff():
    @trace.instrument(name="child")
    def child():
        return baml.read_context()

    @trace.instrument(trace.context(metadata={"request": "A"}), name="parent")
    def parent():
        return trace.bind(child)

    @trace.instrument(trace.context(metadata={"request": "worker"}), name="worker")
    def worker(bound):
        result = bound()
        assert trace.current_context().metadata == {"request": "worker"}
        return result

    bound = parent()
    with ThreadPoolExecutor(max_workers=1) as pool:
        assert pool.submit(worker, bound).result().metadata == {"request": "A"}
        assert pool.submit(trace.current_context).result().metadata == {}

def scenario_bound_callable_reuse():
    barrier = threading.Barrier(2)
    failure = ValueError("worker failure")

    @trace.instrument(name="child")
    def child(value):
        barrier.wait()
        assert trace.current_context().metadata == {"request": "A"}
        if value == 2:
            raise failure
        return baml.echo(value)

    @trace.instrument(trace.context(metadata={"request": "A"}), name="parent")
    def parent():
        return trace.bind(child)

    bound = parent()
    with ThreadPoolExecutor(max_workers=2) as pool:
        first = pool.submit(bound, 1)
        second = pool.submit(bound, 2)
        assert first.result() == 1
        try:
            second.result()
        except ValueError as caught:
            assert caught is failure
        else:
            raise AssertionError("Expected worker failure")
        assert pool.submit(trace.current_context).result().metadata == {}
        assert pool.submit(trace.current_context).result().metadata == {}

async def scenario_async_bind():
    @trace.instrument(name="child")
    async def child():
        await asyncio.sleep(0)
        return trace.current_context()

    @trace.instrument(trace.context(metadata={"request": "A"}), name="parent")
    def parent():
        return trace.bind(child)

    @trace.instrument(trace.context(metadata={"request": "B"}), name="consume")
    async def consume(bound):
        coroutine = bound()
        assert trace.current_context().metadata == {"request": "B"}
        assert (await coroutine).metadata == {"request": "A"}
        assert trace.current_context().metadata == {"request": "B"}

    await consume(parent())

async def scenario_cancelled_thread_awaiter():
    loop = asyncio.get_running_loop()
    entered, finished = asyncio.Event(), asyncio.Event()
    release = threading.Event()

    @trace.instrument(name="worker")
    def worker():
        loop.call_soon_threadsafe(entered.set)
        release.wait()
        return 7

    def run_worker():
        try:
            assert worker() == 7
        finally:
            loop.call_soon_threadsafe(finished.set)

    task = asyncio.create_task(asyncio.to_thread(run_worker))
    await entered.wait()
    task.cancel()
    try:
        await task
    except asyncio.CancelledError:
        pass
    else:
        raise AssertionError("Expected awaiter cancellation")
    release.set()
    await finished.wait()

def scenario_multiple_application_loops():
    barrier = threading.Barrier(2)

    def application_thread(request_id):
        async def main():
            @trace.instrument(name="callback")
            async def callback(value):
                assert asyncio.get_running_loop() is loop
                assert trace.current_context().metadata == {"request": request_id}
                return await baml.echo_async(value)

            @trace.instrument(
                trace.context(metadata={"request": request_id}), name="request"
            )
            async def request():
                return await baml.call_async(callback, 7)

            loop = asyncio.get_running_loop()
            barrier.wait()
            assert await request() == 7

        asyncio.run(main())

    with ThreadPoolExecutor(max_workers=2) as pool:
        first = pool.submit(application_thread, "A")
        second = pool.submit(application_thread, "B")
        first.result()
        second.result()

def scenario_plain_callback():
    def callback(value):
        assert trace.current_context().metadata == {"request": "A"}
        return baml.echo(value + 1)

    @trace.instrument(trace.context(metadata={"request": "A"}), name="request")
    def request():
        return baml.call(callback, 6)

    assert request() == 7

async def scenario_marked_callback():
    @trace.instrument(name="lookup")
    async def callback(value):
        return await baml.echo_async(value + 1)

    @trace.instrument(name="request")
    async def request():
        return await baml.call_async(callback, 6)

    assert await request() == 7

async def scenario_callback_context_precedence():
    @trace.instrument(
        trace.context(
            distinct_id="marker-user",
            metadata={"stage": "marker", "marker": True, "remove": "marker"},
        ),
        name="callback",
    )
    async def callback(value):
        before = trace.current_context()
        assert before.distinct_id == "call-user"
        assert before.metadata == {"root": True, "marker": True, "stage": "dispatch"}
        child = await baml.read_context_async(
            _baml={"trace": trace.context(metadata={"stage": "reentry"})}
        )
        assert child.distinct_id == "call-user"
        assert child.metadata == {"root": True, "marker": True, "stage": "reentry"}
        assert trace.current_context().metadata == before.metadata
        return value

    @trace.instrument(
        trace.context(distinct_id="root-user", metadata={"root": True}), name="request"
    )
    async def request():
        result = await baml.call_then_context_async(
            callback,
            7,
            trace.context(
                distinct_id="call-user", metadata={"stage": "dispatch", "remove": None}
            ),
            _baml={"trace": trace.context(metadata={"stage": "baml"})},
        )
        assert result.distinct_id == "root-user"
        assert result.metadata == {"root": True, "stage": "baml"}
        assert trace.current_context().metadata == {"root": True}

    await request()

async def scenario_callback_recursion():
    @trace.instrument(trace.context(metadata={"stage": "marker"}), name="lookup")
    async def lookup(value):
        if value == 1:
            assert trace.current_context().metadata == {"stage": "dispatch"}
            return await lookup(0)
        assert trace.current_context().metadata == {"stage": "marker"}
        return await baml.echo_async(7)

    assert (
        await baml.call_configured_async(
            lookup, 1, trace.context(metadata={"stage": "dispatch"})
        )
        == 7
    )

def scenario_stacked_callback():
    @trace.instrument(trace.context(metadata={"stage": "outer"}), name="outer")
    @trace.instrument(trace.context(metadata={"stage": "inner"}), name="inner")
    def callback(value):
        assert trace.current_context().metadata == {"stage": "inner"}
        assert baml.read_context().metadata == {"stage": "inner"}
        return value

    assert (
        baml.call_configured(callback, 7, trace.context(metadata={"stage": "dispatch"}))
        == 7
    )

async def scenario_callback_reuse():
    arrivals = 0
    both_entered = asyncio.Event()

    @trace.instrument(name="callback")
    async def callback(value):
        nonlocal arrivals
        if value in (1, 2):
            arrivals += 1
            if arrivals == 2:
                both_entered.set()
            await both_entered.wait()
            assert trace.current_context().metadata == {"request": value}
        else:
            assert trace.current_context().metadata == {}
        return await baml.echo_async(value)

    results = await asyncio.gather(
        baml.call_async(
            callback, 1, _baml={"trace": trace.context(metadata={"request": 1})}
        ),
        baml.call_async(
            callback, 2, _baml={"trace": trace.context(metadata={"request": 2})}
        ),
    )
    assert results == [1, 2]
    assert await baml.call_async(callback, 3) == 3
    assert await callback(4) == 4

def scenario_callback_mode_precedence():
    @trace.instrument(
        trace.timing().span(inputs=True).mode(trace.Mode.Timing), name="callback"
    )
    def callback(value):
        return baml.echo(value)

    assert (
        baml.call_configured(callback, 1, trace.context(metadata={"dispatch": True}))
        == 1
    )
    assert baml.call_configured(callback, 2, trace.hidden()) == 2
    assert baml.call_configured(callback, 3, trace.span(inputs=False)) == 3

async def scenario_callback_application_environment():
    loop = asyncio.get_running_loop()
    application_context = contextvars.ContextVar("application", default="missing")
    application_context.set("request A")
    reply = loop.create_future()

    @trace.instrument
    async def callback(value):
        assert asyncio.get_running_loop() is loop
        assert application_context.get() == "request A"
        loop.call_soon(reply.set_result, value)
        return await reply

    assert await baml.call_async(callback, 7) == 7
    assert application_context.get() == "request A"

async def scenario_async_entry_sync_callback():
    @trace.instrument
    def callback(value):
        return baml.echo(value + 1)

    assert await baml.call_async(callback, 6) == 7

def scenario_sync_entry_async_callback():
    @trace.instrument
    async def callback(value):
        return await baml.echo_async(value + 1)

    assert baml.call(callback, 6) == 7

async def scenario_callback_error():
    failure = ValueError("application failure")

    @trace.instrument(trace.context(metadata={"stage": "callback"}), name="callback")
    async def callback(value):
        raise failure

    @trace.instrument(trace.context(metadata={"stage": "parent"}), name="parent")
    async def parent():
        try:
            await baml.call_async(callback, 1)
        except ValueError as caught:
            assert caught is failure
        else:
            raise AssertionError("Expected callback failure")
        return await baml.read_context_async()

    assert (await parent()).metadata == {"stage": "parent"}

async def scenario_callback_cancellation():
    entered, cleaning, release, exited = (asyncio.Event() for _ in range(4))

    @trace.instrument(trace.context(metadata={"stage": "callback"}), name="callback")
    async def callback(value):
        entered.set()
        try:
            await asyncio.Event().wait()
        finally:
            cleaning.set()
            await release.wait()
            assert trace.current_context().metadata == {"stage": "callback"}
            exited.set()

    task = asyncio.create_task(baml.call_async(callback, 1))
    await entered.wait()
    task.cancel()
    await cleaning.wait()
    release.set()
    try:
        await task
    except asyncio.CancelledError:
        pass
    else:
        raise AssertionError("Expected BAML call cancellation")
    await exited.wait()

def scenario_third_party_callback_wrapper():
    def application_wrapper(fn):
        @functools.wraps(fn)
        def wrapped(value):
            return fn(value)

        return wrapped

    @application_wrapper
    @trace.instrument(name="callback")
    def callback(value):
        return value

    assert baml.call(callback, 7) == 7

def scenario_reserved_baml_call():
    reserved = trace.span(output=True).context(metadata={"stage": "extract"}).reserve()
    identity = reserved.id()

    @trace.instrument(trace.context(metadata={"request": "later"}), name="parent")
    def parent():
        result = baml.read_context(_baml={"trace": reserved})
        assert result.metadata == {"request": "later", "stage": "extract"}

    parent()
    assert reserved.id() == identity
    assert reserved.inspect().mode == trace.Mode.Span
    assert reserved.inspect().context.metadata == {"stage": "extract"}

def scenario_reservation_alias():
    reserved = trace.span().reserve()
    alias = reserved
    assert baml.echo(1, _baml={"trace": reserved}) == 1
    try:
        baml.echo(2, _baml={"trace": alias})
    except Exception:
        pass
    else:
        raise AssertionError("Reservation must not attach twice")
    assert alias.id() == reserved.id()

def scenario_concurrent_reservation_attachment():
    reserved = trace.span().reserve()
    barrier = threading.Barrier(4)

    def attempt(value):
        barrier.wait()
        try:
            return True, baml.echo(value, _baml={"trace": reserved})
        except Exception:
            return False, value

    with ThreadPoolExecutor(max_workers=4) as pool:
        futures = [pool.submit(attempt, value) for value in range(4)]
        results = [future.result() for future in futures]
    assert sum(succeeded for succeeded, _ in results) == 1

def scenario_span_id_equality():
    first = trace.span().reserve().id()
    second = trace.span().reserve().id()
    assert baml.identity_span_id(first) == first
    assert first != second

def scenario_host_and_callback_reservations():
    reserved = trace.span().reserve()
    try:
        trace.instrument(reserved)
    except trace.TraceUsageError:
        pass
    else:
        raise AssertionError("Host marker accepts reusable Options only")
    assert (
        baml.echo(7, _baml={"trace": reserved}) == 7
    )

    @trace.instrument(trace.timing(), name="callback")
    def callback(value):
        return value

    identity = baml.reserve_callback(callback)
    assert isinstance(identity, trace.SpanId)

def scenario_named_input_capture():
    default = [2]

    @trace.instrument(trace.span(inputs=True, output=True), name="work")
    def work(first, /, second=default, *rest, flag=True, **kwargs):
        return first + second[0]

    assert work(1, flag=False, extra="x") == 3

    class Service:
        @trace.instrument(trace.span(inputs=True), name="method")
        def method(self, value=7):
            return value

    assert Service().method() == 7

def scenario_capture_snapshots():
    value = {"items": [1]}

    @trace.instrument(trace.span(inputs=True, output=True), name="work")
    def work(value):
        value["items"].append(2)
        return value

    result = work(value)
    assert result is value
    result["items"].append(3)
    assert value == {"items": [1, 2, 3]}

def scenario_hostile_capture_values():
    hooks_called = []

    class Opaque:
        def __repr__(self):
            hooks_called.append("repr")
            raise AssertionError("Do not invoke repr")

        @property
        def value(self):
            hooks_called.append("getter")
            raise AssertionError("Do not invoke getter")

        def __iter__(self):
            hooks_called.append("iterator")
            raise AssertionError("Do not invoke iterator")

        def toJSON(self):
            hooks_called.append("serializer")
            raise AssertionError("Do not invoke serializer")

    @trace.instrument(trace.span(inputs=True, output=True), name="opaque")
    def opaque(value):
        return value

    value = Opaque()
    assert opaque(value) is value
    assert hooks_called == []

    @trace.instrument(trace.span(inputs=True), name="iterator")
    def consume(iterator):
        return next(iterator)

    iterator = iter([1, 2])
    assert consume(iterator) == 1
    assert next(iterator) == 2

def scenario_bounded_capture():
    cyclic = {"safe": 7}
    cyclic["cycle"] = cyclic
    shared = [1]
    repeated = {"left": shared, "right": shared}

    @trace.instrument(trace.span(inputs=True, output=True), name="work")
    def work(value):
        return value

    for value in (
        cyclic,
        repeated,
        [[[[[[[1]]]]]]],
        list(range(100_000)),
        "🙂" * 100_000,
    ):
        assert work(value) is value

def scenario_capture_flags():
    @trace.instrument(trace.span(inputs=False, output=False, error=False), name="work")
    def work(value):
        return value

    assert work(7) == 7

def scenario_error_capture_failure():
    class Failure(Exception):
        def __str__(self):
            raise AssertionError(
                "Formatting failure must not replace application error"
            )

    failure = Failure()

    @trace.instrument(trace.span(inputs=True, error=True), name="child")
    def child(value):
        raise failure

    @trace.instrument(name="parent")
    def parent():
        try:
            child(object())
        except Failure as caught:
            assert caught is failure
        else:
            raise AssertionError("Expected application failure")
        return baml.echo(7)

    assert parent() == 7

def scenario_baseexception_exit():
    class ApplicationAbort(BaseException):
        pass

    failure = ApplicationAbort()

    @trace.instrument(trace.context(metadata={"stage": "work"}))
    def work():
        raise failure

    try:
        work()
    except ApplicationAbort as caught:
        assert caught is failure
    else:
        raise AssertionError("Expected application abort")
    assert trace.current_context().metadata == {}

def scenario_recording_failure_containment():
    result = object()
    failure = ValueError("application failure")

    @trace.instrument(
        trace.span(inputs=True, output=True, error=True).context(
            metadata={"stage": "body"}
        )
    )
    def work(should_fail):
        assert trace.current_context().metadata == {"stage": "body"}
        if should_fail:
            raise failure
        return result

    assert work(False) is result
    try:
        work(True)
    except ValueError as caught:
        assert caught is failure
    else:
        raise AssertionError("Expected application failure")
    assert trace.current_context().metadata == {}

def scenario_invalid_marker_configuration():
    for invalid in (trace.current_context(), {"mode": "Span"}, 42, "span"):
        try:
            trace.instrument(invalid)
        except trace.TraceUsageError:
            pass
        else:
            raise AssertionError("Invalid marker configuration must be rejected")

def scenario_metadata_validation():
    primitives = {"string": "x", "int": 7, "float": 1.5, "bool": True}
    assert trace.context(metadata=primitives).inspect().context.metadata == primitives

    for invalid in (
        {"nested": {}},
        {"nested": []},
        {"object": object()},
        {7: "bad key"},
    ):
        try:
            trace.context(metadata=invalid)
        except (TypeError, ValueError):
            pass
        else:
            raise AssertionError("Expected invalid metadata rejection")

def scenario_unsupported_generator_shapes():
    def generator():
        yield 1

    async def async_generator():
        yield 1

    for fn in (generator, async_generator):
        try:
            trace.instrument(fn)
        except trace.TraceUsageError:
            pass
        else:
            raise AssertionError(
                "Deferred generator form must not silently trace creation"
            )

def scenario_timing_call_paths():
    @trace.instrument(trace.timing(), name="load")
    def load(value):
        return value

    @trace.instrument(trace.timing(), name="refresh")
    def refresh():
        for value in range(3):
            load(value)

    @trace.instrument(trace.timing(), name="search")
    def search():
        for value in range(2):
            load(value)

    @trace.instrument(name="request")
    def request():
        refresh()
        search()

    request()

def scenario_recreated_local_functions():
    @trace.instrument(trace.timing(), name="request")
    def request():
        for attempt in range(4):

            @trace.instrument(
                trace.timing().context(metadata={"attempt": attempt}), name="local"
            )
            def work():
                return attempt

            assert work() == attempt

    request()

def scenario_same_display_name_different_definitions():
    @trace.instrument(trace.timing(), name="same")
    def first():
        return 1

    @trace.instrument(trace.timing(), name="same")
    def second():
        return 2

    assert first() == 1
    assert second() == 2

async def scenario_timing_outcomes():
    entered = asyncio.Event()

    @trace.instrument(trace.timing(), name="work")
    async def work(mode):
        if mode == "error":
            raise ValueError("failure")
        if mode == "cancel":
            entered.set()
            await asyncio.Event().wait()
        return 7

    for mode in ("ok", "error", "ok", "cancel"):
        task = asyncio.create_task(work(mode))
        if mode == "cancel":
            await entered.wait()
            task.cancel()
        try:
            assert await task == 7
        except ValueError:
            assert mode == "error"
        except asyncio.CancelledError:
            assert mode == "cancel"

def process_job(value):
    assert trace.current_context().metadata == {}

    @trace.instrument(trace.context(metadata={"job": value}), name="child_process")
    def work():
        assert baml.read_context().metadata == {"job": value}
        return baml.echo(value)

    result = work()
    assert trace.current_context().metadata == {}
    return result


def scenario_spawned_process_pool():
    @trace.instrument(trace.context(metadata={"request": "parent"}), name="parent")
    def parent():
        with multiprocessing.get_context("spawn").Pool(processes=1) as pool:
            assert pool.map(process_job, [1, 2]) == [1, 2]
        assert trace.current_context().metadata == {"request": "parent"}

    parent()

def process_using_inherited_runtime():
    try:
        baml.echo(7)
    except RuntimeError:
        return
    raise AssertionError(
        "Inherited runtime must be rejected before touching its workers"
    )


def scenario_fork_after_runtime_started():
    assert baml.echo(1) == 1
    process = multiprocessing.get_context("fork").Process(
        target=process_using_inherited_runtime
    )
    process.start()
    process.join()
    assert process.exitcode == 0
    assert baml.echo(2) == 2

def failing_process_job():
    @trace.instrument(name="child_process")
    def work():
        raise ValueError("child failure")

    work()


def scenario_child_process_failure():
    @trace.instrument(name="parent_process")
    def parent():
        process = multiprocessing.get_context("spawn").Process(
            target=failing_process_job
        )
        process.start()
        process.join()
        assert process.exitcode != 0
        return baml.echo(7)

    assert parent() == 7

def scenario_generator_first_execution():
    @trace.instrument(
        trace.span(inputs=True).context(metadata={"stage": "producer"}), name="items"
    )
    def items(values):
        for value in values:
            assert trace.current_context().metadata["stage"] == "producer"
            yield baml.echo(value)

    values = [1]
    iterator = items(values)
    values.append(2)

    @trace.instrument(trace.context(metadata={"stage": "consumer"}), name="consume")
    def consume():
        assert next(iterator) == 1
        assert trace.current_context().metadata == {"stage": "consumer"}
        assert baml.read_context().metadata == {"stage": "consumer"}
        assert next(iterator) == 2
        iterator.close()

    consume()
    unused = items(values)
    unused.close()

def scenario_generator_different_consumers():
    @trace.instrument(name="items")
    def items():
        yield baml.read_context()
        yield baml.read_context()

    iterator = items()

    @trace.instrument(trace.context(metadata={"request": "A"}), name="first")
    def first():
        return next(iterator)

    @trace.instrument(trace.context(metadata={"request": "B"}), name="second")
    def second():
        result = next(iterator)
        assert trace.current_context().metadata == {"request": "B"}
        return result

    assert first().metadata == {"request": "A"}
    assert second().metadata == {"request": "A"}
    iterator.close()

def scenario_generator_protocol():
    @trace.instrument(trace.span(output=True, error=True), name="dialogue")
    def dialogue() -> Generator[str, str, str]:
        received = yield "ready"
        try:
            yield received
        except ValueError:
            yield "handled"
        return "terminal"

    iterator = dialogue()
    assert next(iterator) == "ready"
    assert iterator.send("hello") == "hello"
    assert iterator.throw(ValueError("handled inside")) == "handled"
    try:
        next(iterator)
    except StopIteration as finished:
        assert finished.value == "terminal"
    else:
        raise AssertionError("Expected exhaustion")
    iterator.close()
    iterator.close()

async def scenario_async_generator():
    @trace.instrument(trace.context(metadata={"stage": "producer"}), name="stream")
    async def stream() -> AsyncGenerator[int, None]:
        yield await baml.echo_async(1)
        yield await baml.echo_async(2)

    @trace.instrument(trace.context(metadata={"stage": "consumer"}), name="consume")
    async def consume():
        values = []
        async for value in stream():
            assert trace.current_context().metadata == {"stage": "consumer"}
            values.append(await baml.echo_async(value))
        return values

    assert await consume() == [1, 2]

def scenario_generator_abandonment():
    @trace.instrument(name="items")
    def items():
        yield 1
        yield 2

    @trace.instrument(name="consumer")
    def consumer():
        iterator = items()
        assert next(iterator) == 1
        return iterator

    iterator = consumer()
    iterator.close()

