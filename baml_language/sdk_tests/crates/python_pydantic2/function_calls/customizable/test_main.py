
import pytest

import baml_sdk  # noqa: F401  — initializes the BAML runtime
from baml_sdk import (
    hello_world_sync,
    int_plus_one_sync,
    single_required_arg_sync,
)


def test_main_hello_world_returns_literal():
    assert hello_world_sync() == "hello world"


def test_main_single_required_arg_round_trips():
    assert single_required_arg_sync("hi") == "hi"


def test_main_rejects_mistyped_int_argument():
    assert int_plus_one_sync(41) == 42
    with pytest.raises(TypeError, match="int_plus_one"):
        int_plus_one_sync("bad")  # type: ignore[arg-type]
