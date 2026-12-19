
import baml_sdk  # noqa: F401  — initializes the BAML runtime
from baml_sdk.primitives import (
    Primitives,
    return_int_sync,
    return_float_sync,
    return_string_sync,
    return_bool_sync,
    return_bigint_sync,
    return_null_sync,
    round_trip_uint8_array_sync,
    round_trip_int_sync,
    round_trip_float_sync,
    round_trip_string_sync,
    round_trip_bool_sync,
    round_trip_bigint_sync,
    round_trip_null_sync,
    round_trip_primitives_sync,
)


def test_primitives_return_int():
    assert return_int_sync() == 42


def test_primitives_return_float():
    assert return_float_sync() == 3.14


def test_primitives_return_string():
    assert return_string_sync() == "hello"


def test_primitives_return_bool():
    assert return_bool_sync() is True


def test_primitives_return_bigint():
    assert return_bigint_sync() == 12345678901234567890


def test_primitives_return_null():
    assert return_null_sync() is None


def test_primitives_round_trip_int():
    assert round_trip_int_sync(x=7) == 7


def test_primitives_round_trip_float():
    assert round_trip_float_sync(x=2.5) == 2.5


def test_primitives_round_trip_float_accepts_int():
    result = round_trip_float_sync(x=7)
    assert isinstance(result, float)
    assert result == 7.0


def test_primitives_round_trip_string():
    assert round_trip_string_sync(x="hi") == "hi"


def test_primitives_round_trip_bool():
    assert round_trip_bool_sync(x=False) is False


def test_primitives_round_trip_bigint():
    big = 2**80
    assert round_trip_bigint_sync(x=big) == big
    assert round_trip_bigint_sync(x=-big) == -big
    hex_boundary = 2**64
    assert round_trip_bigint_sync(x=hex_boundary) == hex_boundary


def test_primitives_round_trip_null():
    assert round_trip_null_sync(x=None) is None


def test_primitives_round_trip_uint8_array():
    assert round_trip_uint8_array_sync(b=b"\x00\x01\x02") == b"\x00\x01\x02"


def test_primitives_round_trip_primitives():
    p = Primitives(
        int_field=1,
        float_field=1.5,
        string_field="s",
        bool_field=True,
        null_field=None,
        uint8array_field=b"ab",
    )
    assert round_trip_primitives_sync(p=p) == p


def test_primitives_round_trip_primitives_float_field_accepts_int():
    p = Primitives(
        int_field=1,
        float_field=2,
        string_field="s",
        bool_field=True,
        null_field=None,
        uint8array_field=b"ab",
    )
    assert isinstance(p.float_field, float)
    result = round_trip_primitives_sync(p=p)
    assert result.float_field == 2.0
