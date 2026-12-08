"""The stress project through the Python native SDK: every nesting of alias,
optional and union round-trips; names that collide with the generated code
or Python built-ins work; functions the library cannot run say why."""

import asyncio

import pytest

import baml_sdk as s
from baml_sdk import Color, Holder, Named
from baml_sdk.baml import NativeUnavailableError


@pytest.mark.parametrize(
    "fn, values",
    [
        (s.u_alias_sync, [1, "a", True]),
        (s.u_alias_null_sync, [1, "a", True, None]),
        (s.u_opt_union_sync, [1, "a", True, None]),
        (s.u_opt_alias_sync, [1, "a", None]),
        (s.u_alias_of_opt_sync, [1, "a", 1.5, None]),
        (s.u_opt_outer_sync, [1, "a", False, None]),
        (s.u_two_aliases_sync, [1, "a", None]),
        (s.u_two_opts_sync, [1, "a", None]),
        (s.u_list_sync, [[], [1, "a", True]]),
        (s.u_map_sync, [{}, {"k": 1, "l": "a", "m": None}]),
        (s.u_list_or_scalar_sync, [1, "a", [1, "b"]]),
        (s.u_list_opt_union_sync, [[], [1, "a", True, None]]),
        (s.u_alias_opt_union_sync, [1, "a", True, None, 1.5]),
        (s.u_lit_sync, ["red", "green"]),
        (s.u_one_lit_sync, ["only"]),
        (s.u_enum_or_null_sync, [Color.Red, None]),
        (s.p_int_sync, [0, -(2**63), 2**63 - 1]),
        (s.p_float_sync, [0.0, -1.5]),
        (s.p_bool_sync, [True, False]),
        (s.p_string_sync, ["", "héllo", "\0"]),
        (s.p_bytes_sync, [b"", b"\x00\xff"]),
        (s.p_bigint_sync, [0, -(2**100), 2**100]),
        (s.p_null_sync, [None]),
        (s.p_unknown_sync, [None, 1, "a", [1, {"k": 2.5}], 2**70]),
    ],
)
def test_values_round_trip(fn, values):
    for v in values:
        assert fn(v) == v


def test_tuples_and_classes():
    assert s.u_tuples_sync((1, "a")) == (1, "a")
    assert s.u_tuples_sync((1, "a", True)) == (1, "a", True)
    h = Holder(a=1, b=None, c="x", d=[1, None, "s"], e={"k": None, "l": 2})
    assert s.u_holder_sync(h) == h
    h2 = Holder(a="a", b=True, c=None, d=[], e={})
    assert s.u_holder_sync(h2) == h2
    assert asyncio.run(s.u_holder(h2)) == h2
    n = Named(toString=None, hasOwnProperty=3, valueOf="v")
    assert s.named_sync(n) == n
    assert s.proto_keys_sync({"__proto__": "x", "constructor": "y"}) == {"__proto__": "x", "constructor": "y"}


def test_async_union_calls_at_once():
    async def main():
        return await asyncio.gather(*(s.u_alias_null(v) for v in [1, "a", True, None] * 50))

    assert asyncio.run(main()) == [1, "a", True, None] * 50


def test_refused_values():
    with pytest.raises(TypeError):
        s.u_one_lit_sync("other")
    with pytest.raises(TypeError):
        s.p_null_sync(1)
    with pytest.raises(TypeError):
        s.u_alias_sync(1.5)


def test_names_that_collide():
    assert s.under_sync(1, 2, 3, 4, 5, 6) == 21
    assert s.letters_sync(1, 1, 1, 1, 1, 1, 1, 1, 1) == 9
    assert s.defaults_sync(1) == 1123
    assert s.defaults_sync(1, toString=4) == 1423
    assert s.builtins_sync(1, "s", True, 1.0) == "s"
    # The user's `init_native` is renamed; the loader keeps its name.
    assert s.init_native__sync(7) == 7 if hasattr(s, "init_native__sync") else s.init_native_sync(7) == 7
    assert callable(s.init_native)
    assert s.ensure_sync(3) == 3 and s.prepare_sync(4) == 4
    with pytest.raises(s.baml.BamlError) as e:
        s.p_int_sync(1, nope=2)
    assert e.value.class_name == "baml.errors.InvalidArgument"


@pytest.mark.parametrize(
    "fn, why",
    [
        (s.gbox_or_int_sync, "instance of a generic class"),
    ],
)
def test_unavailable_functions_say_why(fn, why):
    with pytest.raises(NativeUnavailableError, match=why):
        fn(None)


def test_unavailable_async_binding_raises_when_awaited():
    coro = s.gbox_or_int(1)
    with pytest.raises(NativeUnavailableError):
        asyncio.run(coro)


def test_a_recursive_alias_round_trips():
    deep = [1, [2, [3, []]]]
    assert s.recursive_sync(deep) == deep
    assert asyncio.run(s.recursive(deep)) == deep


def test_generic_functions_through_instantiation():
    # A generic function: the type argument from the subscript or inferred
    # from the value, the library's derived function called like any other.
    assert s.generic_ident_sync(5) == 5
    assert s.generic_ident_sync[str]("x") == "x"
    assert s.generic_ident_sync[list[int]]([1, 2]) == [1, 2]
    assert s.generic_ident_sync({"k": [1.5]}) == {"k": [1.5]}
    assert s.generic_ident_sync(None) is None
    assert asyncio.run(s.generic_ident[int](7)) == 7
    with pytest.raises(TypeError, match="expected 1 type argument"):
        s.generic_ident_sync[int, str](1)
    with pytest.raises(TypeError, match="invalid argument"):
        s.generic_ident_sync[int]("not an int")


def test_generic_classes_and_methods_through_instantiation():
    # A generic class: the library's instances are parametrized; methods take
    # the class's type arguments from the receiver, their own from the
    # subscript or the values.
    b = s.gbox_of_sync(3)
    assert isinstance(b, s.GBox) and b.value == 3
    assert b.get_sync() == 3
    assert asyncio.run(b.get()) == 3
    assert s.gbox_value_sync(b) == 3
    assert b.with_other_sync("s").value == "s"
    assert b.with_other_sync[float](2.5).value == 2.5
    assert s.GBox.make_sync[list[int]]([1]).value == [1]
    assert s.GBox(value="h").get_sync() == "h"
    assert s.GBox[int](value=1).with_other_sync[str]("x").value == "x"
    # Two instances of one generic class join to a union of instances, each
    # sent as its member.
    picked = s.generic_choose_sync(s.gbox_of_sync(1), s.gbox_of_sync("x"))
    assert picked.value == 1

    # A host object with no BAML type is refused before the call, as today.
    class HostThing:
        n = 3

    with pytest.raises(TypeError, match="argument `x`: cannot encode HostThing: it has no BAML type"):
        s.generic_ident_sync(HostThing())


def test_generic_functions_from_many_threads():
    import concurrent.futures

    def one(i):
        return s.generic_ident_sync(i) + s.generic_ident_sync[str](str(i)).__len__() * 0

    with concurrent.futures.ThreadPoolExecutor(8) as ex:
        assert sorted(ex.map(one, range(400))) == list(range(400))


def test_unions_of_two_lists_maps_or_tuples_pick_as_today():
    # Two list, map or same-length tuple members: sent self-describing, the
    # library picks the member by today's rule, and refuses what today
    # refuses (an empty container fits both alike). Expected values taken
    # from today's back end.
    assert s.refused_lists_sync(["a"]) == 1 and s.refused_lists_sync([1]) == 1
    assert s.pick_lists_sync(["a"]) == ["a"] and s.pick_lists_sync([1, 2]) == [1, 2]
    assert s.pick_maps_sync({"k": 1}) == {"k": 1} and s.pick_maps_sync({"k": "v"}) == {"k": "v"}
    assert s.pick_tuples_sync((1, "a")) == (1, "a") and s.pick_tuples_sync(("a", 1)) == ("a", 1)
    assert s.pick_tuples_sync([1, "a"]) == (1, "a")
    assert s.pick_field_sync(s.HoldsLists(v=[3])).v == [3]
    assert s.pick_field_sync(s.HoldsLists(v=["x"])).v == ["x"]
    assert s.pick_in_list_sync([["a"], [1]]) == [["a"], [1]]
    assert s.refused_optional_sync(None) == 1 and s.refused_optional_sync({"k": "v"}) == 1
    assert s.refused_wider_sync(True) == 1 and s.refused_wider_sync(("a", "b")) == 1
    assert s.refused_in_map_sync({"k": [1]}) == 1
    for bad in ([], [1.5], [1, "a"]):
        with pytest.raises(TypeError):
            s.pick_lists_sync(bad)
    for f, bad in ((s.pick_maps_sync, {}), (s.pick_tuples_sync, ("a", "b")), (s.pick_in_list_sync, [[]])):
        with pytest.raises(TypeError):
            f(bad)


def test_values_that_cross_as_handles_come_only_from_the_library():
    # `baml.time.Duration` and a class with a private field cross as
    # handles: one built in Python has none to send.
    with pytest.raises(TypeError, match="only a value the library returned"):
        s.with_secret_sync(s.Secret(name="n", field_token="t"))



def test_fields_of_a_handle_value_raise_a_clear_error():
    # A class with a private field crosses as a handle: reading one of its
    # public fields on the value the library returned says so, and never
    # gives None or a stale value. It can still be sent back.
    from baml_sdk._baml_native import NativeUnavailableError

    x = s.make_secret_sync("n")
    with pytest.raises(NativeUnavailableError, match="not available with the native back end"):
        x.name
    with pytest.raises(AttributeError):
        x.name
    assert not hasattr(x, "name")
    assert s.with_secret_sync(x) == "n"
    # One built in Python still has its fields.
    assert s.Secret(name="m", field_token="t").name == "m"


def test_bigint_literals_are_checked_on_the_host():
    # The library reads any bigint for a bigint literal; today's back end
    # refuses another value, and so does this one.
    assert s.lit_big_sync(5) == 5
    assert s.lit_bigs_sync(2) == 2
    assert s.lit_bigs_or_string_sync("x") == "ok"
    assert s.lit_bigs_or_string_sync(1) == "ok"
    with pytest.raises(TypeError, match="expected 5"):
        s.lit_big_sync(6)
    with pytest.raises(TypeError, match=r"not a member of 1n \| 2n"):
        s.lit_bigs_sync(3)
    with pytest.raises(TypeError, match="1n [|] 2n [|] string"):
        s.lit_bigs_or_string_sync(3)


def test_runtime_panics_are_panics():
    from baml_sdk.baml import BamlError, BamlPanic

    with pytest.raises(BamlPanic) as e:
        s.panic_explicit_sync("boom")
    assert e.value.class_name == "baml.panics.UserPanic"
    assert e.value.value.message == "boom"
    with pytest.raises(BamlPanic, match="DivisionByZero"):
        s.panic_divide_sync(0)
    with pytest.raises(BamlPanic, match="StackOverflow"):
        s.panic_recurse_sync(0)
    # The library reports these two as thrown strings, not panics (reported
    # to the library's owner); today's back end raises `BamlPanic`.
    with pytest.raises((BamlError, BamlPanic), match="IndexOutOfBounds"):
        s.panic_index_sync(7)
    with pytest.raises((BamlError, BamlPanic), match="MapKeyNotFound"):
        s.panic_map_key_sync("zz")
    with pytest.raises(BamlPanic, match="UserPanic"):
        asyncio.run(s.panic_explicit("boom"))


def test_bool_is_not_an_int_and_an_int_is_not_a_bool():
    # As today's back end: `bool` is an `int` subclass in Python, but a BAML
    # `int` or `float` refuses it, and a BAML `bool` refuses `1`.
    for fn, v in [(s.p_int_sync, True), (s.p_float_sync, False), (s.p_bool_sync, 1)]:
        with pytest.raises(TypeError, match="expected"):
            fn(v)
    assert s.p_float_sync(1) == 1.0


def test_a_union_the_library_cannot_receive_is_kept_as_a_result():
    assert s.returns_lists_sync(True) == ["a"]
    assert s.returns_lists_sync(False) == [1]
    assert s.returns_maps_sync(True) == {"k": 1}
    assert s.returns_maps_sync(False) == {"k": "v"}
    assert s.returns_tuples_sync(True) == (1, 2)
    assert s.returns_tuples_sync(False) == ("a", "b")


def test_names_that_shadow_python_typescript_or_the_generated_code():
    # names.baml: every Python and TypeScript keyword, builtin and prelude
    # name, and every helper the generated bodies use, that BAML accepts.
    n = s.names_params_sync.__code__.co_argcount
    assert n > 150
    assert s.names_params_sync(*range(1, n + 1)) == n * (n + 1) // 2
    assert s.names_defaults_sync(5) == 5 + n
    f = s.names_make_fields_sync()
    assert s.names_echo_fields_sync(f) == f
    assert asyncio.run(s.names_echo_fields(f)) == f
