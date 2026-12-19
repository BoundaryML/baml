
import typing

from typing_extensions import assert_type

from baml_sdk.host_callable_tests import (
    Person,
    call_callback_with_nullable_optional_states_sync,
    call_void_callback_sync,
    call_with_callback_sync,
    call_with_callback,
    call_with_class_callback_sync,
    make_adder_sync,
)


def int_to_str(value: int) -> str:
    return str(value)


async def int_to_str_async(value: int) -> str:
    return str(value)


def person_name(person: Person) -> str:
    return person.name


async def person_name_async(person: Person) -> str:
    return person.name


def record(value: int) -> None:
    return None


async def record_async(value: int) -> None:
    return None


def add_optional(x: int, value: typing.Optional[int] = None) -> int:
    return x + (value or 0)


async def add_optional_async(x: int, value: typing.Optional[int] = None) -> int:
    return x + (value or 0)


def int_to_int(value: int) -> int:
    return value


async def int_to_int_async(value: int) -> int:
    return value


async def async_entry_points() -> None:
    assert_type(await call_with_callback(callback=int_to_str, x=1), str)
    assert_type(await call_with_callback(callback=int_to_str_async, x=1), str)


assert_type(call_with_callback_sync(callback=int_to_str, x=1), str)
assert_type(call_with_callback_sync(callback=int_to_str_async, x=1), str)

call_with_class_callback_sync(callback=person_name, p=Person(name="Ada", age=36))
call_with_class_callback_sync(callback=person_name_async, p=Person(name="Ada", age=36))
call_void_callback_sync(callback=record, value=1)
call_void_callback_sync(callback=record_async, value=1)

call_callback_with_nullable_optional_states_sync(callback=add_optional, x=1)
call_callback_with_nullable_optional_states_sync(callback=add_optional_async, x=1)

call_with_callback_sync(callback=int_to_int, x=1)  # pyright: ignore[reportArgumentType]
call_with_callback_sync(callback=int_to_int_async, x=1)  # pyright: ignore[reportArgumentType]

assert_type(make_adder_sync(offset=1).call_sync(2), int)


async def _returned_callable_is_async() -> None:
    assert_type(await make_adder_sync(offset=1)(2), int)
