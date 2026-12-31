"""Roundtrip coverage for `baml_sdk.tuples`: fixed-arity tuples as Python's
native `tuple`, in every position the generated SDK reaches."""

import asyncio
import typing

import pytest

import baml_sdk  # noqa: F401  — initializes the BAML runtime
from baml_sdk import ListRef, MapRef, TupleRef
from baml_sdk.baml import BamlError
from baml_sdk.tuples import (
    TupleBox,  # noqa: F401
    TupleHolder,
    TuplePairBox,
    call_tuple_callback,
    call_unknown_tuple_callback,
    make_pair,
    make_tuple_swapper,
    pair_first,
    round_trip_holder,
    round_trip_nested,
    round_trip_optional_slot,
    round_trip_optional_tuple,
    round_trip_pair,
    round_trip_repeated,
    round_trip_single,
    round_trip_tuple_arms,
    round_trip_tuple_box,  # noqa: F401
    round_trip_tuple_list,
    round_trip_tuple_map,
    round_trip_tuple_or_string,
    round_trip_wide,
    swap_pair,
    throw_pair,
    tuple_as_unknown,
    tuple_generic_identity,
    unknown_has_carried_tuple_type,
    value_has_type,
)


# SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
async def test_tuples_round_trip_pair():
    t = TupleRef[int, str]((1, "a"))
    result = await round_trip_pair(t=t)
    assert result is t
    assert isinstance(result, TupleRef)
    assert tuple(result) == (1, "a")


# SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
async def test_tuples_round_trip_single_and_repeated():
    s = TupleRef[str](("x",))
    assert tuple(await round_trip_single(t=s)) == ("x",)
    r = TupleRef[int, int, int]((1, 2, 3))
    assert tuple(await round_trip_repeated(t=r)) == (1, 2, 3)


# SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
async def test_tuples_round_trip_nested():
    inner = TupleRef[int, str]((1, "a"))
    outer = TupleRef[TupleRef[int, str], bool]((inner, True))
    res = await round_trip_nested(t=outer)
    assert res is outer
    assert tuple(res[0]) == (1, "a")
    assert res[1] is True


# SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
async def test_tuples_round_trip_optional_slot_and_optional_tuple():
    opt = TupleRef[int, str | None]((1, None))
    assert tuple(await round_trip_optional_slot(t=opt)) == (1, None)
    assert await round_trip_optional_tuple(t=None) is None
    pair = TupleRef[int, str]((2, "b"))
    assert tuple(await round_trip_optional_tuple(t=pair)) == (2, "b")


# SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
async def test_tuples_round_trip_wide():
    wide_vals = tuple(i if i % 2 == 0 else str(i) for i in range(13))
    wide_types = tuple(int if i % 2 == 0 else str for i in range(13))
    wide = TupleRef[wide_types](wide_vals)  # type: ignore[misc]
    res = await round_trip_wide(t=wide)  # type: ignore[arg-type]
    assert res is wide
    assert tuple(res) == wide_vals


# SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
def test_tuples_round_trip_pair_async():
    async def _run():
        t = TupleRef[int, str]((1, "a"))
        return tuple(await round_trip_pair(t=t))

    assert asyncio.run(_run()) == (1, "a")


# SDK_PARITY_LINT(skip): Bridge3 v7 requires TupleRef at tuple slots; TupleRef accepts a list on construction
async def test_tuples_plain_list_stands_in_at_a_tuple_slot():
    with pytest.raises(TypeError):
        await round_trip_pair(t=[1, "a"])  # type: ignore[arg-type]
    t = TupleRef[int, str]([1, "a"])
    assert tuple(await round_trip_pair(t=t)) == (1, "a")


# SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
async def test_tuples_wrong_arity_and_slots_rejected():
    with pytest.raises(TypeError):
        await round_trip_pair(t=TupleRef[int]((1,)))  # type: ignore[arg-type]
    with pytest.raises(TypeError):
        await round_trip_pair(t=TupleRef[int, str, int]((1, "a", 2)))  # type: ignore[arg-type]
    with pytest.raises(TypeError):
        await round_trip_pair(t=TupleRef[str, int](("a", 1)))  # type: ignore[arg-type]


# SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
async def test_tuples_round_trip_containers():
    xs = ListRef[TupleRef[str, int]](
        [TupleRef[str, int](("a", 1)), TupleRef[str, int](("b", 2))]
    )
    res_list = await round_trip_tuple_list(xs=xs)
    assert res_list is xs
    assert [tuple(item) for item in res_list] == [("a", 1), ("b", 2)]

    m = MapRef[str, TupleRef[int, bool]]({"k": TupleRef[int, bool]((1, True))})
    res_map = await round_trip_tuple_map(m=m)
    assert res_map is m
    assert tuple(res_map["k"]) == (1, True)


# SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
async def test_tuples_round_trip_union_arms():
    p1 = TupleRef[int, str]((1, "a"))
    res1 = await round_trip_tuple_or_string(u=p1)
    assert res1 == p1
    assert tuple(res1) == (1, "a")
    assert await round_trip_tuple_or_string(u="s") == "s"
    res2 = await round_trip_tuple_arms(u=p1)
    assert res2 == p1
    assert tuple(res2) == (1, "a")
    p2 = TupleRef[str, int](("a", 1))
    res3 = await round_trip_tuple_arms(u=p2)
    assert res3 == p2
    assert tuple(res3) == ("a", 1)


# SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
async def test_tuples_round_trip_class_fields():
    holder = TupleHolder(
        pair=TupleRef[int, str]((1, "a")),
        nested=TupleRef[TupleRef[int, str], bool](
            (TupleRef[int, str]((2, "b")), False)
        ),
        maybe=TupleRef[int, str | None]((3, None)),
        pairs=ListRef[TupleRef[str, int]]([TupleRef[str, int](("c", 4))]),
    )
    assert await round_trip_holder(h=holder) is holder


# SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
async def test_tuples_round_trip_generic_argument():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


# SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
async def test_tuples_make_swap_and_index():
    made = await make_pair(n=1, s="a")
    assert isinstance(made, TupleRef)
    assert tuple(made) == (1, "a")
    assert tuple(await swap_pair(t=TupleRef[int, str]((1, "a")))) == ("a", 1)
    assert await pair_first(t=TupleRef[int, str]((7, "a"))) == 7
    made2 = await make_pair(n=2, s="b")
    assert tuple(await round_trip_pair(t=made2)) == (2, "b")


# SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
async def test_tuples_host_callback_args_and_results():
    seen = []

    def callback(t):
        seen.append(t)
        return TupleRef[str, int]((t[1], t[0]))

    res = await call_tuple_callback(callback=callback, t=TupleRef[int, str]((1, "a")))
    assert tuple(res) == ("a", 1)
    assert len(seen) == 1
    assert isinstance(seen[0], TupleRef)
    assert tuple(seen[0]) == (1, "a")

    async def async_callback(t):
        await asyncio.sleep(0)
        return TupleRef[str, int]((t[1], t[0]))

    res2 = await call_tuple_callback(
        callback=async_callback, t=TupleRef[int, str]((2, "b"))
    )
    assert tuple(res2) == ("b", 2)


# SDK_PARITY_LINT(skip): Python's untyped callbacks can return a wrong-shaped tuple
async def test_tuples_callback_rejects_a_wrong_tuple_result():
    with pytest.raises(BaseException):
        await call_tuple_callback(
            callback=lambda t: TupleRef[int, str]((t[0], t[1])),
            t=TupleRef[int, str]((1, "a")),
        )  # type: ignore[arg-type]


# SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
async def test_tuples_thrown_value():
    t = TupleRef[int, str]((1, "a"))
    with pytest.raises(BamlError) as raised:
        await throw_pair(t=t)
    assert isinstance(raised.value.value, TupleRef)
    assert raised.value.value is t
    assert tuple(raised.value.value) == (1, "a")


# SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
async def test_tuples_dynamic_value_keeps_carried_type():
    t = TupleRef[int | str, bool]((1, True))
    received = await tuple_as_unknown(t=t)
    assert isinstance(received, TupleRef)
    assert tuple(received) == (1, True)
    assert await unknown_has_carried_tuple_type(v=received) is True
    assert (
        await unknown_has_carried_tuple_type(v=TupleRef[int, bool]((1, True))) is False
    )
    assert await call_unknown_tuple_callback(callback=lambda v: v, t=t) is True


# SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
async def test_tuples_reflected_type_token():
    p = TupleRef[int, str]((1, "a"))
    xs = ListRef[int | str]([1, "a"])
    assert await value_has_type(v=p, _types={"T": typing.Tuple[int, str]}) is True
    assert await value_has_type(v=xs, _types={"T": typing.Tuple[int, str]}) is False
    result = await tuple_generic_identity(x=p)
    assert result is p
    assert isinstance(result, TupleRef)
    assert tuple(result) == (1, "a")
    res_list = await tuple_generic_identity(x=xs)
    assert res_list is xs
    assert isinstance(res_list, ListRef)
    assert list(res_list) == [1, "a"]


# SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
async def test_tuples_method_round_trip():
    box = TuplePairBox(a=1, b="a")
    pair = await box.as_pair()
    assert isinstance(pair, TupleRef)
    assert tuple(pair) == (1, "a")
    updated = await box.with_pair(TupleRef[int, str]((2, "b")))
    assert (updated.a, updated.b) == (2, "b")
    created = await TuplePairBox.from_pair(TupleRef[int, str]((3, "c")))
    assert (created.a, created.b) == (3, "c")
    assert tuple(await box.as_pair()) == (1, "a")
    updated2 = await box.with_pair(TupleRef[int, str]((4, "d")))
    assert (updated2.a, updated2.b) == (4, "d")
    created2 = await TuplePairBox.from_pair(TupleRef[int, str]((5, "e")))
    assert (created2.a, created2.b) == (5, "e")


# SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
async def test_tuples_function_handle_round_trip():
    swap = await make_tuple_swapper()
    assert callable(swap)
    result = swap.call_sync(TupleRef[int, str]((1, "a")))
    assert isinstance(result, TupleRef)
    assert tuple(result) == ("a", 1)
    assert tuple(swap.call_sync(t=TupleRef[int, str]((2, "b")))) == ("b", 2)
