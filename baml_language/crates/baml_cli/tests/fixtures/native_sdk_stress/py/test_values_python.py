"""Values: the native back end accepts a value exactly when today's back end
accepts it, and gives the same value back (values.baml)."""

import asyncio
import decimal
import enum
import fractions

import pytest

import baml_sdk as s
from baml_sdk import C0, Color, Lonely
from baml_sdk.baml import UNSET, BamlError


class IE(enum.IntEnum):
    ONE = 1


class MyFloat(float):
    pass


class C0Sub(C0):
    pass


class Duck:
    a = 5


def refused(fn, v):
    with pytest.raises(TypeError):
        fn(v)


def test_a_null_inside_a_union_member_refuses_other_values():
    refused(s.mn_int_sync, {"k": 5})
    refused(s.ln_int_sync, [5])
    refused(s.ln_int_sync, ["s", 7])
    refused(s.tn_int_sync, (5, 1))
    assert s.mn_int_sync({"k": None}) == {"k": None}
    assert s.ln_int_sync([None]) == [None]
    assert s.tn_int_sync((None, 1)) == (None, 1)
    assert s.mn_int_sync(3) == 3
    # A dict that is not a map of nulls is the class, as today.
    assert s.mn_cls_sync({"a": 1}) == C0(a=1)
    assert s.mn_cls_sync(C0(a=1)) == C0(a=1)


def test_elements_inside_a_union_member_are_checked():
    refused(s.u_truemap_sync, {"k": 1})
    assert s.u_truemap_sync({"k": True}) == {"k": True}
    refused(s.u_booltuple_sync, (1, 2))
    assert s.u_booltuple_sync((True, 2)) == (True, 2)
    refused(s.u_bigintlit_sync, [5])
    assert s.u_bigintlit_sync([1, 2]) == [1, 2]
    refused(s.u_intlist_sync, [True])
    assert s.u_intlist_sync([1]) == [1]


def test_a_container_with_a_tuple_or_class_takes_the_member_the_value_fits():
    t = s.mk_lc_sync()
    assert s.lc_sync(t) == t
    assert s.lc_sync([1, 2]) == [1, 2]
    assert s.st_sync((7, 2)) == (7, 2)
    assert s.st_sync(["a"]) == ["a"]
    assert s.msc_sync({"a": 1}) == C0(a=1)
    assert s.msc_sync({"a": "x"}) == {"a": "x"}
    assert s.mbc_sync({"a": 1}) == C0(a=1)


def test_values_today_refuses_are_refused():
    for fn, v in [
        (s.p_int_sync, IE.ONE),
        (s.p_float_sync, 2**60 + 1),
        (s.p_float_sync, decimal.Decimal("1.5")),
        (s.p_float_sync, fractions.Fraction(1, 2)),
        (s.p_float_sync, IE.ONE),
        (s.p_bigint_sync, True),
        (s.p_bigint_sync, IE.ONE),
        (s.p_string_sync, Color.Red),
        (s.p_bytes_sync, 3),
        (s.p_bytes_sync, [1, 2]),
        (s.p_bytes_sync, memoryview(b"mv")),
        (s.p_strlist_sync, "abc"),
        (s.p_strlist_sync, {"a"}),
        (s.p_strlist_sync, {"k": 1}),
        (s.p_tup2_sync, "ab"),
        (s.p_strmap_sync, {Color.Red: 1}),
        (s.p_cls_sync, Duck()),
        (s.p_unknown_sync, {1: 2}),
        (s.p_unknown_sync, IE.ONE),
    ]:
        refused(fn, v)
    with pytest.raises(UnicodeEncodeError):
        s.p_string_sync("\ud800")


def test_values_today_accepts_are_accepted():
    assert s.p_float_sync(2**70) == float(2**70)
    assert s.p_int_or_float_sync(2**70) == float(2**70)
    assert s.p_cls_sync({"a": 1}) == C0(a=1)
    assert s.p_cls_or_int_sync({"a": 1}) == C0(a=1)
    assert s.p_tup2_sync(["a", "b"]) == ("a", "b")
    assert s.p_strlist_sync(("a",)) == ["a"]
    assert s.p_unknown_sync(MyFloat(1.5)) == 1.5
    assert s.p_unknown_sync(C0Sub(a=3)) == C0(a=3)
    assert s.p_unknown_sync(2**70) == 2**70
    keys = {"__class__": 1, "model_fields": 2, "__dict__": 3}
    assert s.p_unknown_sync(keys) == keys


def test_the_type_baml_code_sees_through_unknown():
    assert s.kind_sync(5) == "int"
    assert s.kind_sync(2**70) == "bigint"
    assert s.kind_sync(1.5) == "float"


def test_a_class_reached_only_through_unknown_crosses_both_ways():
    lonely = s.make_lonely_sync()
    assert isinstance(lonely, Lonely) and lonely.q == 3
    assert s.p_unknown_sync(Lonely(q=4)) == Lonely(q=4)
    assert asyncio.run(s.p_unknown(Lonely(q=5))) == Lonely(q=5)


def test_a_missing_argument_is_an_invalid_argument_error():
    with pytest.raises(BamlError) as e:
        s.u_opt_alias_sync(UNSET)
    assert e.value.class_name == "baml.errors.InvalidArgument"


def test_a_thrown_enum_names_its_enum():
    with pytest.raises(BamlError) as e:
        s.throw_color_sync(1)
    assert e.value.value == Color.Red
    assert e.value.class_name == "user.Color"


def test_unions_cross_flat():
    from baml_sdk import FlatHolder

    for fn, values in [
        (s.fu1_sync, [1, True, None]),
        (s.fu2_sync, [1, True]),
        (s.fu3_sync, [True, 1, None]),
        (s.fu4_sync, [1, None]),
        (s.fu5_sync, [Color.Red, Color.Green]),
        (s.fu6_sync, [Color.Red, Color.Green, None]),
    ]:
        for v in values:
            assert fn(v) == v, (fn, v)
            assert asyncio.run(getattr(s, fn.__name__.removesuffix("_sync"))(v)) == v
    h = FlatHolder(a=None, b=True, c=Color.Green, d=[Color.Red, None], e={"k": None, "l": 2})
    assert s.fu_holder_sync(h) == h
    with pytest.raises(BamlError) as e:
        s.fu_throw_sync(1)
    assert e.value.value is True
    with pytest.raises(BamlError) as e:
        s.fu_throw_enum_sync(1)
    assert e.value.value == Color.Green


def test_enum_variant_types_extra_keys_and_tuples_as_today():
    assert s.p_variant_sync(Color.Red) == Color.Red
    refused(s.p_variant_sync, Color.Green)
    assert s.p_variants_sync(Color.Red) == Color.Red
    refused(s.p_variants_sync, Color.Green)
    # A dict with a key the class does not have is refused.
    refused(s.p_cls_sync, {"a": 1, "b": 2})
    assert s.p_cls_or_int_sync({"a": 1}) == C0(a=1)
    refused(s.p_cls_or_int_sync, {"a": 1, "b": 2})
    t = s.lt_sync((7, 2))
    assert t == (7, 2) and isinstance(t, tuple)
    l = s.lt_sync([7, 2])
    assert l == [7, 2] and isinstance(l, list)


def test_a_mapping_for_a_class_is_checked_like_an_instance():
    import collections
    class MyDict(dict):
        pass

    # No pydantic coercion: each value is checked as for an instance.
    for bad in [{"a": "1"}, {"a": True}, {"a": 1.0}, {}]:
        refused(s.p_cls_sync, bad)
    assert s.p_cls_sync(collections.OrderedDict(a=1)) == C0(a=1)
    assert s.p_cls_sync(MyDict(a=2)) == C0(a=2)
    # BAML field names, not Python attribute names.
    assert s.p_aliased_sync({"model_config": "x"}).model_dump(by_alias=True) == {"model_config": "x"}
    refused(s.p_aliased_sync, {"model_config_": "x"})


def test_a_member_of_another_enum_is_not_this_enum():
    class Shade(str, enum.Enum):
        Red = "Red"

    assert s.p_color_sync(Color.Red) == Color.Red
    assert s.p_color_sync("Red") == Color.Red
    refused(s.p_color_sync, Shade.Red)
    refused(s.p_color_or_str_sync, Shade.Red)
    refused(s.p_color_map_sync, {Shade.Red: 1})
    assert s.p_color_map_sync({Color.Red: 1}) == {Color.Red: 1}


def test_user_exceptions_pass_through_unchanged():
    from collections.abc import Mapping

    class Raising(Mapping):
        def __getitem__(self, k):
            raise LookupError("mine")

        def __iter__(self):
            raise LookupError("mine")

        def __len__(self):
            return 1

    with pytest.raises(LookupError, match="mine"):
        s.p_cls_sync(Raising())
    # Not taken for "the member does not fit": the union does not swallow it.
    with pytest.raises(LookupError, match="mine"):
        s.p_cls_or_int_sync(Raising())

    class Nested(Mapping):
        def __getitem__(self, k):
            return s.p_int_sync("notint")

        def __iter__(self):
            return iter(["a"])

        def __len__(self):
            return 1

    # The nested call's own error, not wrapped by the outer call.
    with pytest.raises(TypeError) as e:
        s.p_cls_sync(Nested())
    assert str(e.value).startswith("user.p_int:"), e.value


def test_a_list_through_unknown_is_matched_element_by_element():
    # A deliberate difference: today's back end gives -1 here.
    assert s.len_unknown_sync([1, 2]) == 2
