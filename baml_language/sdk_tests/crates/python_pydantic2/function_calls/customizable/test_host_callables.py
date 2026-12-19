
from __future__ import annotations

import gc
import typing
import weakref

import pytest

import baml_sdk  # noqa: F401  — initializes the BAML runtime
from baml_sdk.baml import BamlError
from baml_sdk.host_callable_tests import (
    Person,
    ValidationError,
    call_callback_with_optional_args_all_set_sync,
    call_callback_with_optional_args_all_unset_sync,
    call_callback_with_optional_args_partially_set_sync,
    call_int_callback_sync,
    call_repeatedly_sync,
    call_throwing_void_callback_sync,
    call_void_callback_sync,
    call_void_callback_three_args_sync,
    call_void_callback_two_args_sync,
    call_with_callback_sync,
    call_with_class_callback_sync,
    call_with_throwing_sync,
    call_with_two_args_sync,
    call_with_typed_throws_sync,
    call_with_typed_throws_propagating_sync,
    hof_sync,
    make_adder_sync,
    make_counter_sync,
    make_pair_builder_sync,
    make_void_callback_sync,
    make_void_forwarder_sync,
    two_cbs_sync,
)


def test_host_callables_simple_sync_callable_returns_string():
    def cb(x: int) -> str:
        return f"got {x}"

    result = call_with_callback_sync(callback=cb, x=5)
    assert result == "got 5"


def test_host_callables_two_arg_callable_unpacks_positional_args():
    def cb(x: int, prefix: str) -> str:
        return f"{prefix}:{x}"

    result = call_with_two_args_sync(callback=cb, x=7, prefix="answer")
    assert result == "answer:7"


def test_host_callables_int_return_callable_round_trip():
    def cb(x: int) -> int:
        return x * 2

    result = call_int_callback_sync(callback=cb, x=21)
    assert result == 42


def test_host_callable_two_cbs_callbacks_named_f_and_f_returns_both_run():
    assert two_cbs_sync(f=lambda x: x * 10, f_returns=lambda x: x * 100) == 210


def test_host_callable_hof_receives_a_baml_closure():
    received: list[object] = []

    def cb(f: typing.Any) -> int:
        received.append(f)
        assert callable(f)
        return f.call_sync(41) * 100 + f.call_sync(x=1) * 2

    assert hof_sync(cb=cb) == 4204
    assert len(received) == 1


def test_baml_closure_is_a_native_callable_with_host_language_arguments():
    add_ten = make_adder_sync(offset=10)
    assert callable(add_ten)
    assert add_ten.call_sync(5) == 15
    assert add_ten.call_sync(value=7) == 17


def test_baml_closure_decodes_multiple_args_and_structured_return_values():
    build = make_pair_builder_sync(base=30)
    assert build.call_sync(12, "Ada") == Person(name="Ada", age=42)
    assert build.call_sync(delta=5, label="Grace") == Person(name="Grace", age=35)


def test_baml_closure_is_reusable_and_retains_mutable_captures():
    next_value = make_counter_sync(start=40)
    assert next_value.call_sync() == 41
    assert next_value.call_sync() == 42


def test_host_callable_void_signatures():
    seen: list[tuple[object, ...]] = []

    def one(value: int) -> None:
        seen.append((value,))

    def two(value: int, label: str) -> None:
        seen.append((value, label))

    def three(value: int, label: str, flag: bool) -> None:
        seen.append((value, label, flag))

    assert call_void_callback_sync(callback=one, value=1) == 1
    assert call_void_callback_two_args_sync(callback=two, value=2, label="two") == 2
    assert (
        call_void_callback_three_args_sync(
            callback=three, value=3, label="three", flag=True
        )
        == 3
    )

    assert call_throwing_void_callback_sync(callback=one, value=4) is None
    raised = ValueError("void failed")

    def failing(_value: int) -> None:
        raise raised

    with pytest.raises(ValueError) as exc_info:
        call_throwing_void_callback_sync(callback=failing, value=4)
    assert exc_info.value is raised

    assert make_void_callback_sync().call_sync() is None

    forward = make_void_forwarder_sync(callback=two)
    assert forward.call_sync(5, "five") is None
    assert forward.call_sync(value=6, label="six") is None

    assert seen == [
        (1,),
        (2, "two"),
        (3, "three", True),
        (4,),
        (5, "five"),
        (6, "six"),
    ]


def test_host_callables_throwing_callable_round_trips_original_python_exception():
    raised = ValueError("nope")

    def cb(_x: int) -> str:
        raise raised

    with pytest.raises(ValueError) as exc_info:
        call_with_callback_sync(callback=cb, x=1)
    assert exc_info.value is raised
    assert str(exc_info.value) == "nope"


def test_host_callables_throwing_callable_keyerror_round_trips_with_identity():
    raised = KeyError("missing")

    def cb(_x: int) -> str:
        raise raised

    with pytest.raises(KeyError) as exc_info:
        call_with_callback_sync(callback=cb, x=1)
    assert exc_info.value is raised


def test_host_callables_throwing_callable_custom_python_exception_round_trips_with_identity():

    class MyDomainError(Exception):
        def __init__(self, message: str, code: int) -> None:
            super().__init__(message)
            self.code = code

    raised = MyDomainError("custom domain failure", code=42)

    def cb(_x: int) -> str:
        raise raised

    with pytest.raises(MyDomainError) as exc_info:
        call_with_callback_sync(callback=cb, x=1)
    assert exc_info.value is raised
    assert exc_info.value.code == 42


def test_host_callables_throwing_callable_bamlerror_wrapping_codegenned_class_is_caught_in_baml():

    def cb(_x: int) -> str:
        raise BamlError(
            ValidationError(
                code=4,
                message="bad shape",
                fields=["name", "age", "email", "phone"],
            ),
        )

    result = call_with_typed_throws_sync(callback=cb, x=1)
    assert result == "caught: bad shape"


def test_host_callables_throwing_callable_bamlerror_propagates_back_with_typed_fields():
    raised = BamlError(
        ValidationError(
            code=7,
            message="propagated through",
            fields=["x", "y"],
        ),
    )

    def cb(_x: int) -> str:
        raise raised

    with pytest.raises(BamlError) as exc_info:
        call_with_typed_throws_propagating_sync(callback=cb, x=1)
    decoded = exc_info.value.value
    assert isinstance(decoded, ValidationError)
    assert decoded.code == 7
    assert decoded.message == "propagated through"
    assert decoded.fields == ["x", "y"]


def test_host_callables_throwing_async_callable_round_trips_original_python_exception():
    raised = ValueError("async nope")

    async def cb(_x: int) -> str:
        raise raised

    with pytest.raises(ValueError) as exc_info:
        call_with_callback_sync(callback=cb, x=1)
    assert exc_info.value is raised


def test_host_callables_multiple_throws_in_flight_do_not_collide_in_registry():
    raised_first = ValueError("first")
    raised_second = ValueError("second")

    def cb_first(_x: int) -> str:
        raise raised_first

    def cb_second(_x: int) -> str:
        raise raised_second

    with pytest.raises(ValueError) as ei1:
        call_with_callback_sync(callback=cb_first, x=1)
    with pytest.raises(ValueError) as ei2:
        call_with_callback_sync(callback=cb_second, x=2)
    assert ei1.value is raised_first
    assert ei2.value is raised_second
    assert ei1.value is not ei2.value


@pytest.mark.xfail(
    reason="Python gc.collect() does not collect the BAML engine's heap. "
    "The engine-owned Object::HostClosure retains the registered Python "
    "callback until engine GC releases it; this test does not trigger "
    "engine GC, so immediate callback release is not guaranteed.",
    strict=False,
)
def test_host_callables_release_fires_on_drop_of_callable():

    class CallableObj:
        def __call__(self, x: int) -> str:
            return str(x)

    cb = CallableObj()
    wr = weakref.ref(cb)
    result = call_with_callback_sync(callback=cb, x=3)
    assert result == "3"
    del cb
    gc.collect()
    assert wr() is None, "host callable should be released after BAML drops it"


def test_host_callables_lambda_round_trip():
    result = call_with_callback_sync(callback=lambda x: f"lambda-{x}", x=99)
    assert result == "lambda-99"


def test_host_callables_async_callable_runs_to_completion():

    async def cb(x: int) -> str:
        import asyncio
        await asyncio.sleep(0)
        return f"async-{x}"

    result = call_with_callback_sync(callback=cb, x=4)
    assert result == "async-4"


def test_host_callables_multiple_callable_keys_are_distinct():

    counter = {"a": 0, "b": 0}

    def cb_a(x: int) -> str:
        counter["a"] += 1
        return f"a:{x}"

    def cb_b(x: int) -> str:
        counter["b"] += 1
        return f"b:{x}"

    assert call_with_callback_sync(callback=cb_a, x=1) == "a:1"
    assert call_with_callback_sync(callback=cb_b, x=2) == "b:2"
    assert counter == {"a": 1, "b": 1}


def test_host_callables_class_callback_round_trips_pydantic_model():

    def cb(p: Person) -> str:
        return f"{p.name} is {p.age}"

    person = Person(name="Ada", age=37)
    result = call_with_class_callback_sync(callback=cb, p=person)
    assert result == "Ada is 37"


def test_host_callables_call_repeatedly_invokes_callback_n_times():

    invocations: list[int] = []

    def cb(x: int) -> str:
        invocations.append(x)
        return f"item-{x}"

    results = call_repeatedly_sync(callback=cb, n=5)
    assert results == [f"item-{i}" for i in range(5)]
    assert invocations == list(range(5))


def test_host_callables_call_repeatedly_with_zero_n_returns_empty_list():

    invocations: list[int] = []

    def cb(x: int) -> str:
        invocations.append(x)
        return ""

    results = call_repeatedly_sync(callback=cb, n=0)
    assert results == []
    assert invocations == []


def test_host_callables_call_with_throwing_in_baml_catches_host_callable_error():

    def cb(_x: int) -> str:
        raise RuntimeError("boom from host")

    result = call_with_throwing_sync(callback=cb, x=1)
    assert result == "caught:RuntimeError"


def optional_args_cb(x: int, y: int = 8, z: int = 9) -> int:
    return x * 100 + y * 10 + z


def test_host_callables_optional_args_all_unset_apply_host_defaults():
    assert call_callback_with_optional_args_all_unset_sync(
        callback=optional_args_cb, x=5
    ) == [589]


def test_host_callables_optional_args_partially_set_deliver_by_name():
    assert call_callback_with_optional_args_partially_set_sync(
        callback=optional_args_cb, x=5
    ) == [529, 583]


def test_host_callables_optional_args_all_set_deliver_both():
    assert call_callback_with_optional_args_all_set_sync(
        callback=optional_args_cb, x=5
    ) == [523]
