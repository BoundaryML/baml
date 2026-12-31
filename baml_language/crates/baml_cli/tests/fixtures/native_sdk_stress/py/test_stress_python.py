"""The stress project through the Python native SDK: every nesting of alias,
optional and union round-trips; names that collide with the generated code
or Python built-ins work; functions the library cannot run say why."""

import asyncio

from typing import Any, Literal

import pytest

import baml_sdk as s
from baml_sdk import Color, Holder, ListRef, MapRef, Named, TupleRef
from baml_sdk.baml import NativeUnavailableError


@pytest.mark.parametrize(
    "fn, values",
    [
        (s.u_alias, [1, "a", True]),
        (s.u_alias_null, [1, "a", True, None]),
        (s.u_opt_union, [1, "a", True, None]),
        (s.u_opt_alias, [1, "a", None]),
        (s.u_alias_of_opt, [1, "a", 1.5, None]),
        (s.u_opt_outer, [1, "a", False, None]),
        (s.u_two_aliases, [1, "a", None]),
        (s.u_two_opts, [1, "a", None]),
        (s.u_list, [lambda: ListRef[int | str | bool](), lambda: ListRef[int | str | bool]([1, "a", True])]),
        (s.u_map, [lambda: MapRef[str, int | str | None](), lambda: MapRef[str, int | str | None]({"k": 1, "l": "a", "m": None})]),
        (s.u_list_or_scalar, [1, "a", lambda: ListRef[int | str]([1, "b"])]),
        (s.u_list_opt_union, [lambda: ListRef[int | str | bool | None](), lambda: ListRef[int | str | bool | None]([1, "a", True, None])]),
        (s.u_alias_opt_union, [1, "a", True, None, 1.5]),
        (s.u_lit, ["red", "green"]),
        (s.u_one_lit, ["only"]),
        (s.u_enum_or_null, [Color.Red, None]),
        (s.p_int, [0, -(2**63), 2**63 - 1]),
        (s.p_float, [0.0, -1.5]),
        (s.p_bool, [True, False]),
        (s.p_string, ["", "héllo", "\0"]),
        (s.p_bytes, [b"", b"\x00\xff"]),
        (s.p_bigint, [0, -(2**100), 2**100]),
        (s.p_null, [None]),
        (s.p_unknown, [None, 1, "a", lambda: ListRef[Any]([1, MapRef[str, float]({"k": 2.5})]), 2**70]),
    ],
)
def test_values_round_trip(fn, values):
    async def main():
        for raw in values:
            v = raw() if callable(raw) else raw
            assert await fn(v) == v

    asyncio.run(main())


def test_tuples_and_classes():
    async def main():
        t2 = TupleRef[int, str]((1, "a"))
        got_t2 = await s.u_tuples(t2)
        assert got_t2 == t2 and tuple(got_t2) == (1, "a")
        t3 = TupleRef[int, str, bool]((1, "a", True))
        got_t3 = await s.u_tuples(t3)
        assert got_t3 == t3 and tuple(got_t3) == (1, "a", True)
        h = Holder(
            a=1,
            b=None,
            c="x",
            d=ListRef[int | str | None]([1, None, "s"]),
            e=MapRef[str, int | str | None]({"k": None, "l": 2}),
        )
        assert await s.u_holder(h) == h
        h2 = Holder(
            a="a",
            b=True,
            c=None,
            d=ListRef[int | str | None](),
            e=MapRef[str, int | str | None](),
        )
        assert await s.u_holder(h2) == h2
        n = Named(toString=None, hasOwnProperty=3, valueOf="v")
        assert await s.named(n) == n
        pm = MapRef[str, str]({"__proto__": "x", "constructor": "y"})
        back = await s.proto_keys(pm)
        assert back == pm and dict(back) == {"__proto__": "x", "constructor": "y"}

    asyncio.run(main())


def test_async_union_calls_at_once():
    async def main():
        return await asyncio.gather(*(s.u_alias_null(v) for v in [1, "a", True, None] * 50))

    assert asyncio.run(main()) == [1, "a", True, None] * 50


def test_refused_values():
    async def main():
        with pytest.raises(TypeError):
            await s.u_one_lit("other")
        with pytest.raises(TypeError):
            await s.p_null(1)
        with pytest.raises(TypeError):
            await s.u_alias(1.5)

    asyncio.run(main())


def test_names_that_collide():
    async def main():
        assert await s.under(1, 2, 3, 4, 5, 6) == 21
        assert await s.letters(1, 1, 1, 1, 1, 1, 1, 1, 1) == 9
        assert await s.defaults(1) == 1123
        assert await s.defaults(1, toString=4) == 1423
        assert await s.builtins(1, "s", True, 1.0) == "s"
        # The user's `init_native` is renamed; the loader keeps its name.
        assert await s.init_native_(7) == 7
        assert callable(s.init_native)
        assert await s.ensure(3) == 3 and await s.prepare(4) == 4
        with pytest.raises(s.baml.BamlError) as e:
            await s.p_int(1, nope=2)
        assert e.value.class_name == "baml.errors.InvalidArgument"

    asyncio.run(main())


@pytest.mark.parametrize(
    "fn, why",
    [
        (s.json_or_secret, "json"),
    ],
)
def test_unavailable_functions_say_why(fn, why):
    with pytest.raises(NativeUnavailableError, match=why):
        asyncio.run(fn(None))


def test_unavailable_async_binding_raises_when_awaited():
    coro = s.json_or_secret(1)
    with pytest.raises(NativeUnavailableError):
        asyncio.run(coro)


def test_gbox_or_int_works_with_realized_type_handles():
    async def main():
        assert await s.gbox_or_int(1) == 1
        box = await s.gbox_of(7)
        assert await s.gbox_or_int(box) == 1

    asyncio.run(main())


def test_a_recursive_alias_round_trips():
    deep = ListRef[s.Rec]([1, ListRef[s.Rec]([2, ListRef[s.Rec]([3, ListRef[s.Rec]()])])])
    got = asyncio.run(s.recursive(deep))
    assert got == deep


def test_generic_functions_through_instantiation():
    # A generic function: the type argument from the subscript or inferred
    # from the value, the library's derived function called like any other.
    async def main():
        assert await s.generic_ident(5) == 5
        assert await s.generic_ident[str]("x") == "x"
        int_list = ListRef[int]([1, 2])
        assert list(await s.generic_ident[list[int]](int_list)) == [1, 2]
        m = MapRef[str, ListRef[float]]({"k": ListRef[float]([1.5])})
        got_m = await s.generic_ident(m)
        assert list(got_m["k"]) == [1.5]
        assert await s.generic_ident(None) is None
        assert await s.generic_ident[int](7) == 7
        with pytest.raises(TypeError, match="expected 1 type argument"):
            await s.generic_ident[int, str](1)
        with pytest.raises(TypeError, match="invalid argument"):
            await s.generic_ident[int]("not an int")

    asyncio.run(main())


def test_generic_classes_and_methods_through_instantiation():
    # Generic class handles (`GBox<T>` carrying receiver type arguments) are
    # intentionally deferred to a follow-up PR; verify returned GBox handle
    # field access and HostThing refusal on generic_ident.
    async def main():
        b = await s.gbox_of(3)
        assert isinstance(b, s.GBox) and b.value == 3

        # A host object with no BAML type is refused before the call, as today.
        class HostThing:
            n = 3

        with pytest.raises(TypeError, match="argument `x`: cannot encode HostThing: it has no BAML type"):
            await s.generic_ident(HostThing())

    asyncio.run(main())


def test_generic_functions_from_many_threads():
    import concurrent.futures

    def one(i):
        async def run():
            return await s.generic_ident(i) + len(await s.generic_ident[str](str(i))) * 0

        return asyncio.run(run())

    with concurrent.futures.ThreadPoolExecutor(8) as ex:
        assert sorted(ex.map(one, range(200))) == list(range(200))


def test_unions_of_two_lists_maps_or_tuples_pick_as_today():
    async def main():
        str_list = ListRef[str](["a"])
        int_list = ListRef[int]([1, 2])
        int_map = MapRef[str, int]({"k": 1})
        str_map = MapRef[str, str]({"k": "v"})
        tup_is = TupleRef[int, str]((1, "a"))
        tup_si = TupleRef[str, int](("a", 1))
        assert await s.refused_lists(str_list) == 1 and await s.refused_lists(int_list) == 1
        assert list(await s.pick_lists(str_list)) == ["a"] and list(await s.pick_lists(int_list)) == [1, 2]
        assert dict(await s.pick_maps(int_map)) == {"k": 1} and dict(await s.pick_maps(str_map)) == {"k": "v"}
        assert tuple(await s.pick_tuples(tup_is)) == (1, "a") and tuple(await s.pick_tuples(tup_si)) == ("a", 1)
        assert list((await s.pick_field(s.HoldsLists(v=ListRef[int]([3])))).v) == [3]
        assert list((await s.pick_field(s.HoldsLists(v=ListRef[str](["x"])))).v) == ["x"]
        in_list = ListRef[ListRef[str] | ListRef[int]]([ListRef[str](["a"]), ListRef[int]([1])])
        assert [list(x) for x in await s.pick_in_list(in_list)] == [["a"], [1]]
        assert await s.refused_optional(None) == 1 and await s.refused_optional(str_map) == 1
        assert await s.refused_wider(True) == 1 and await s.refused_wider(TupleRef[str, str](("a", "b"))) == 1
        assert await s.refused_in_map(MapRef[str, ListRef[str] | ListRef[int]]({"k": ListRef[int]([1])})) == 1
        for bad in ([], [1.5], [1, "a"], ListRef[float]([1.5])):
            with pytest.raises(TypeError):
                await s.pick_lists(bad)
        for f, bad in ((s.pick_maps, {}), (s.pick_tuples, TupleRef[str, str](("a", "b"))), (s.pick_in_list, [[]])):
            with pytest.raises(TypeError):
                await f(bad)

    asyncio.run(main())


def test_a_class_with_a_private_field_crosses_by_its_fields():
    # The underscore means nothing: `Secret` (with `_token`) is a plain
    # class, built in Python or returned by BAML, with every field readable.
    async def main():
        assert await s.with_secret(s.Secret(name="n", field_token="t")) == "n"
        x = await s.make_secret("n")
        assert isinstance(x, s.Secret)
        assert x.name == "n" and x.field_token == "t"
        assert await s.with_secret(x) == "n"

    asyncio.run(main())


def test_bigint_literals_are_checked_on_the_host():
    # The library reads any bigint for a bigint literal; today's back end
    # refuses another value, and so does this one.
    async def main():
        assert await s.lit_big(5) == 5
        assert await s.lit_bigs(2) == 2
        assert await s.lit_bigs_or_string("x") == "ok"
        assert await s.lit_bigs_or_string(1) == "ok"
        with pytest.raises(TypeError, match="expected 5"):
            await s.lit_big(6)
        with pytest.raises(TypeError, match=r"expected a union member|does not match any union member|not a member of 1n \| 2n"):
            await s.lit_bigs(3)
        with pytest.raises(TypeError, match=r"expected a union member|does not match any union member|1n [|] 2n [|] string"):
            await s.lit_bigs_or_string(3)

    asyncio.run(main())


def test_runtime_panics_are_panics():
    from baml_sdk.baml import BamlError, BamlPanic

    async def main():
        with pytest.raises(BamlPanic) as e:
            await s.panic_explicit("boom")
        assert e.value.class_name == "baml.panics.UserPanic"
        assert e.value.value.message == "boom"
        with pytest.raises(BamlPanic, match="DivisionByZero"):
            await s.panic_divide(0)
        with pytest.raises(BamlPanic, match="StackOverflow"):
            await s.panic_recurse(0)
        # The library reports these two as thrown strings, not panics (reported
        # to the library's owner); today's back end raises `BamlPanic`.
        with pytest.raises((BamlError, BamlPanic), match="IndexOutOfBounds"):
            await s.panic_index(7)
        with pytest.raises((BamlError, BamlPanic), match="MapKeyNotFound"):
            await s.panic_map_key("zz")

    asyncio.run(main())


def test_bool_is_not_an_int_and_an_int_is_not_a_bool():
    # As today's back end: `bool` is an `int` subclass in Python, but a BAML
    # `int` or `float` refuses it, and a BAML `bool` refuses `1`.
    async def main():
        for fn, v in [(s.p_int, True), (s.p_float, False), (s.p_bool, 1)]:
            with pytest.raises(TypeError, match="expected"):
                await fn(v)
        assert await s.p_float(1) == 1.0

    asyncio.run(main())


def test_a_union_the_library_cannot_receive_is_kept_as_a_result():
    async def main():
        assert list(await s.returns_lists(True)) == ["a"]
        assert list(await s.returns_lists(False)) == [1]
        assert dict(await s.returns_maps(True)) == {"k": 1}
        assert dict(await s.returns_maps(False)) == {"k": "v"}
        assert tuple(await s.returns_tuples(True)) == (1, 2)
        assert tuple(await s.returns_tuples(False)) == ("a", "b")

    asyncio.run(main())


def test_names_that_shadow_python_typescript_or_the_generated_code():
    # names.baml: every Python and TypeScript keyword, builtin and prelude
    # name, and every helper the generated bodies use, that BAML accepts.
    async def main():
        n = s.names_params.__code__.co_argcount
        assert n > 150
        assert await s.names_params(*range(1, n + 1)) == n * (n + 1) // 2
        assert await s.names_defaults(5) == 5 + n
        f = await s.names_make_fields()
        assert await s.names_echo_fields(f) == f

    asyncio.run(main())
