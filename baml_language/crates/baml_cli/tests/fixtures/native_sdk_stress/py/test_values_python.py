"""Values: the native back end accepts a value exactly when today's back end
accepts it, and gives the same value back (values.baml)."""

import asyncio
import decimal
import enum
import fractions

from typing import Any, Literal

import pytest

import baml_sdk as s
from baml_sdk import Aliased, C0, Color, ListRef, Lonely, MapRef, TupleRef
from baml_sdk.baml import UNSET, BamlError


class IE(enum.IntEnum):
    ONE = 1


class MyFloat(float):
    pass


class C0Sub(C0):
    pass


class Duck:
    a = 5


async def refused(fn, v):
    with pytest.raises(TypeError):
        await fn(v)


def test_a_null_inside_a_union_member_refuses_other_values():
    async def main():
        await refused(s.mn_int, {"k": 5})
        await refused(s.mn_int, MapRef[str, int]({"k": 5}))
        await refused(s.ln_int, [5])
        await refused(s.ln_int, ListRef[int]([5]))
        await refused(s.ln_int, ["s", 7])
        await refused(s.tn_int, (5, 1))
        await refused(s.tn_int, TupleRef[int, int]((5, 1)))
        assert dict(await s.mn_int(MapRef[str, None]({"k": None}))) == {"k": None}
        assert list(await s.ln_int(ListRef[None]([None]))) == [None]
        assert tuple(await s.tn_int(TupleRef[None, int]((None, 1)))) == (None, 1)
        assert await s.mn_int(3) == 3
        await refused(s.mn_cls, {"a": 1})
        c = C0(a=1)
        assert await s.mn_cls(c) == c

    asyncio.run(main())


def test_elements_inside_a_union_member_are_checked():
    async def main():
        await refused(s.u_truemap, {"k": 1})
        await refused(s.u_truemap, MapRef[str, int]({"k": 1}))
        assert dict(await s.u_truemap(MapRef[str, Literal[True]]({"k": True}))) == {"k": True}
        await refused(s.u_booltuple, (1, 2))
        await refused(s.u_booltuple, TupleRef[int, int]((1, 2)))
        assert tuple(await s.u_booltuple(TupleRef[bool, int]((True, 2)))) == (True, 2)
        await refused(s.u_bigintlit, [5])
        assert await s.u_bigintlit("ok") == "ok"
        await refused(s.u_intlist, [True])
        await refused(s.u_intlist, ListRef[bool]([True]))
        assert list(await s.u_intlist(ListRef[int]([1]))) == [1]

    asyncio.run(main())


def test_a_container_with_a_tuple_or_class_takes_the_member_the_value_fits():
    async def main():
        t = await s.mk_lc()
        assert await s.lc(t) == t
        assert list(await s.lc(ListRef[int]([1, 2]))) == [1, 2]
        assert tuple(await s.st(TupleRef[int, int]((7, 2)))) == (7, 2)
        assert list(await s.st(ListRef[str](["a"]))) == ["a"]
        c = C0(a=1)
        assert await s.msc(c) == c
        assert dict(await s.msc(MapRef[str, str]({"a": "x"}))) == {"a": "x"}
        assert await s.mbc(c) == c

    asyncio.run(main())


def test_values_today_refuses_are_refused():
    async def main():
        for fn, v in [
            (s.p_int, IE.ONE),
            (s.p_float, 2**60 + 1),
            (s.p_float, decimal.Decimal("1.5")),
            (s.p_float, fractions.Fraction(1, 2)),
            (s.p_float, IE.ONE),
            (s.p_bigint, True),
            (s.p_bigint, IE.ONE),
            (s.p_string, Color.Red),
            (s.p_bytes, 3),
            (s.p_bytes, [1, 2]),
            (s.p_bytes, memoryview(b"mv")),
            (s.p_strlist, "abc"),
            (s.p_strlist, {"a"}),
            (s.p_strlist, {"k": 1}),
            (s.p_tup2, "ab"),
            (s.p_strmap, {Color.Red: 1}),
            (s.p_cls, Duck()),
            (s.p_unknown, {1: 2}),
            (s.p_unknown, IE.ONE),
        ]:
            await refused(fn, v)
        with pytest.raises(UnicodeEncodeError):
            await s.p_string("\ud800")

    asyncio.run(main())


def test_values_today_accepts_are_accepted():
    async def main():
        assert await s.p_float(2**70) == float(2**70)
        assert await s.p_int_or_float(2**70) == float(2**70)
        c = C0(a=1)
        assert await s.p_cls(c) == c
        assert await s.p_cls_or_int(c) == c
        assert tuple(await s.p_tup2(TupleRef[str, str](("a", "b")))) == ("a", "b")
        assert list(await s.p_strlist(ListRef[str](["a"]))) == ["a"]
        assert await s.p_unknown(MyFloat(1.5)) == 1.5
        sub = C0Sub(a=3)
        assert await s.p_unknown(sub) == sub
        assert await s.p_unknown(2**70) == 2**70
        keys = MapRef[str, int]({"__class__": 1, "model_fields": 2, "__dict__": 3})
        assert dict(await s.p_unknown(keys)) == {"__class__": 1, "model_fields": 2, "__dict__": 3}

    asyncio.run(main())


def test_the_type_baml_code_sees_through_unknown():
    async def main():
        assert await s.kind(5) == "int"
        assert await s.kind(2**70) == "bigint"
        assert await s.kind(1.5) == "float"

    asyncio.run(main())


def test_a_class_reached_only_through_unknown_crosses_both_ways():
    async def main():
        lonely = await s.make_lonely()
        assert isinstance(lonely, Lonely) and lonely.q == 3
        l4 = Lonely(q=4)
        assert await s.p_unknown(l4) == l4
        l5 = Lonely(q=5)
        assert await s.p_unknown(l5) == l5

    asyncio.run(main())


def test_a_missing_argument_is_an_invalid_argument_error():
    with pytest.raises(BamlError) as e:
        asyncio.run(s.u_opt_alias(UNSET))
    assert e.value.class_name == "baml.errors.InvalidArgument"


def test_a_thrown_enum_names_its_enum():
    with pytest.raises(BamlError) as e:
        asyncio.run(s.throw_color(1))
    assert e.value.value == Color.Red
    assert e.value.class_name == "user.Color"


def test_unions_cross_flat():
    from baml_sdk import FlatHolder

    async def main():
        for fn, values in [
            (s.fu1, [1, True, None]),
            (s.fu2, [1, True]),
            (s.fu3, [True, 1, None]),
            (s.fu4, [1, None]),
            (s.fu5, [Color.Red, Color.Green]),
            (s.fu6, [Color.Red, Color.Green, None]),
        ]:
            for v in values:
                assert await fn(v) == v, (fn, v)
        h = FlatHolder(
            a=None,
            b=True,
            c=Color.Green,
            d=ListRef[Color | None]([Color.Red, None]),
            e=MapRef[str, int | None]({"k": None, "l": 2}),
        )
        assert await s.fu_holder(h) == h
        with pytest.raises(BamlError) as e:
            await s.fu_throw(1)
        assert e.value.value is True
        with pytest.raises(BamlError) as e:
            await s.fu_throw_enum(1)
        assert e.value.value == Color.Green

    asyncio.run(main())


def test_enum_variant_types_extra_keys_and_tuples_as_today():
    async def main():
        assert await s.p_variant(Color.Red) == Color.Red
        await refused(s.p_variant, Color.Green)
        assert await s.p_variants(Color.Red) == Color.Red
        await refused(s.p_variants, Color.Green)
        # Strict handle inputs refuse dicts for classes.
        await refused(s.p_cls, {"a": 1, "b": 2})
        await refused(s.p_cls_or_int, {"a": 1})
        await refused(s.p_cls_or_int, {"a": 1, "b": 2})
        t = await s.lt(TupleRef[int, int]((7, 2)))
        assert tuple(t) == (7, 2) and isinstance(t, TupleRef)
        l = await s.lt(ListRef[int]([7, 2]))
        assert list(l) == [7, 2] and isinstance(l, ListRef)

    asyncio.run(main())


def test_strict_handle_inputs_and_aliased_field_names():
    import collections
    class MyDict(dict):
        pass

    async def main():
        for bad in [{"a": "1"}, {"a": True}, {"a": 1.0}, {}, collections.OrderedDict(a=1), MyDict(a=2)]:
            await refused(s.p_cls, bad)
        a = Aliased(model_config_="x")
        got = await s.p_aliased(a)
        assert got == a and got.model_config_ == "x"
        await refused(s.p_aliased, {"model_config": "x"})
        await refused(s.p_aliased, {"model_config_": "x"})

    asyncio.run(main())


def test_a_member_of_another_enum_is_not_this_enum():
    class Shade(str, enum.Enum):
        Red = "Red"

    async def main():
        assert await s.p_color(Color.Red) == Color.Red
        assert await s.p_color("Red") == Color.Red
        await refused(s.p_color, Shade.Red)
        await refused(s.p_color_or_str, Shade.Red)
        with pytest.raises(TypeError):
            MapRef[Color, int]({Shade.Red: 1})
        assert dict(await s.p_color_map(MapRef[Color, int]({Color.Red: 1}))) == {Color.Red: 1}

    asyncio.run(main())


def test_user_exceptions_pass_through_unchanged():
    class RaisingIter:
        def __iter__(self):
            raise LookupError("mine")

    async def main():
        with pytest.raises(LookupError, match="mine"):
            ListRef[int](RaisingIter())

    asyncio.run(main())


def test_a_list_through_unknown_is_matched_element_by_element():
    assert asyncio.run(s.len_unknown(ListRef[Any]([1, 2]))) == 2
