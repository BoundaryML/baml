"""Generic *function-call* coverage (generic_tests).

Pins the host->engine call path for generic functions/methods whose TypeVars
must be bound from the call. Cases use the *explicit subscript* form: the caller
binds each TypeVar positionally via `fn[T1, T2](...)` (the callee's own generic
params, in declaration order), and a parameterized `GenericBox[int]` receiver
supplies a generic class's TypeVars (recovered host-side from the Pydantic
generic metadata). `fn[...]` is sugar over the engine's named binding wire; no
test passes `_types=` directly.

(The *inference* variant — bare calls with no caller-specified bindings, which
depend on the not-yet-landed inbound-inference phase — is intentionally not
covered here yet.)
"""

import pytest

import baml_sdk  # noqa: F401  — initializes the BAML runtime
from baml_sdk import ListRef, MapRef
from baml_sdk.generic_tests import (
    StringIntPair,
    GenericPair,
    GenericTriple,
    GenericBox,
    GenericRecursive,
    ContainerShapes,
    NamedStatic,
    identity,
    second_of,
    tag_or_value,
    list_head,
    choose,
    read_items,
    make_triple,
    extract,
    wrap,
    parse_as,
    consume_int_wrapper,
    one_type_arg,
    two_type_args,
    make_int_box,
    make_int_container,
    make_nested_box,
    make_int_str_bool_triple,
)


# ===========================================================================
# basic cases, free functions
# ===========================================================================


# --- identity<T>(x: T) -> T : single TypeVar --------------------------------


async def test_generic_calls_identity_explicit():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


async def test_generic_calls_identity_async_explicit():
    from baml_sdk.generic_tests import identity

    assert await identity[int](7) == 7


# --- tag_or_value<T>(x: T | string | null) -> string : TypeVar in a union ---


async def test_generic_calls_tag_or_value_explicit():
    # `tag_or_value` reflects its bound `T` back as a string; `x` must inhabit
    # the substituted `T | string | null`. Proves `T` is bound from the
    # subscript.
    assert await tag_or_value[int](5) == "int"
    assert await tag_or_value[str]("plain") == "string"
    pair = StringIntPair(my_string="b", my_int=2)
    assert "StringIntPair" in await tag_or_value[StringIntPair](pair)


# --- make_triple<A, B, C>(...) -> GenericTriple<A, B, C> : multiple TypeVars -


async def test_generic_calls_make_triple_explicit():
    # A=int, B=str, C=bool, bound positionally by the subscript.
    t = await make_triple[int, str, bool](
        1, ListRef[str](["a", "b"]), MapRef[str, bool]({"k": True})
    )
    assert isinstance(t, GenericTriple)
    assert t.first == 1
    assert list(t.second) == ["a", "b"]
    assert dict(t.third.items()) == {"k": True}


# --- one_type_arg<T>() / two_type_args<A,B>() : return-position-only TypeVars -
# No argument carries `T`; the binding can only come from the subscript. The
# cleanest proof the inbound path does not rely on argument inference.


async def test_generic_calls_one_type_arg_explicit():
    assert await one_type_arg[int]() == "int"
    assert await one_type_arg[str]() == "string"
    # Nested generic binding must encode fully (base class + concrete arg).
    nested = await one_type_arg[GenericBox[int]]()
    assert "GenericBox" in nested and "int" in nested


async def test_generic_calls_two_type_args_explicit():
    assert await two_type_args[int, str]() == "int | string"


async def test_generic_calls_generic_free_fn_requires_binding():
    # Inbound-inference is now on, so a bare generic call no longer raises in the
    # SDK. But `one_type_arg<T>()` / `two_type_args<A,B>()` are return/body-only:
    # NO argument carries the TypeVar, so inference finds no evidence and the
    # *engine* (Gate A) rejects the call. The rejection is a value/type mismatch
    # (`EngineError::TypeMismatch` ⇒ `baml.errors.TypeMismatch`), surfaced to the
    # client as a native Python `TypeError` whose message names the function and
    # explains the type parameter couldn't be inferred.
    # (Binding via `_types=` / subscript remains the way to call these — see
    # test_one_type_arg_explicit / test_two_type_args_explicit. Inference of
    # value-carried TypeVars lives in test_generic_inference.py.)
    with pytest.raises(TypeError) as exc_one:
        await one_type_arg()
    assert "could not infer a type" in str(exc_one.value)
    assert "one_type_arg" in str(exc_one.value)
    with pytest.raises(TypeError) as exc_two:
        await two_type_args()
    assert "could not infer a type" in str(exc_two.value)


def test_generic_calls_subscript_wrong_arity_raises():
    with pytest.raises(TypeError) as exc:
        two_type_args[int]()  # needs two type args
    assert str(exc.value) == "expected 2 type argument(s) for ['A', 'B'], got 1"


# ===========================================================================
# basic cases, generic classes
# ===========================================================================


# --- consume_int_wrapper(x: GenericBox<int>) -> int : fully-bound TypeVar ----


async def test_generic_calls_consume_int_wrapper_baseline():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


# --- GenericBox<T>.get(self) -> string : class TypeVar from the receiver -----
# Binding-sensitive: `get` is `reflect.Type.of<T>()`. `get` has no own TypeVars,
# so there's nothing to subscript — `T` rides on the parameterized receiver.


async def test_generic_calls_genericbox_get_explicit():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


# --- GenericBox<T>.pair_with<U>(self, other: U) -> string : class T + method U


async def test_generic_calls_genericbox_pair_with_explicit():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


# --- GenericBox<T>.new<V>(value: V) -> GenericBox<V> : generic STATIC method --
# No receiver, so only the static's own `V` is bound (via the subscript); no
# class type args ride along.


async def test_generic_calls_genericbox_new_static_explicit():
    box = await GenericBox.new[int](value=5)
    assert isinstance(box, GenericBox)
    assert box.value == 5


# SDK_PARITY_LINT(skip): the class-TypeVar static is covered by Go's Test_generic methods test and by Python and TypeScript here (review/gap-ledger)
async def test_generic_calls_genericbox_static_class_type_param():
    # `static_echo(value: T) -> T` uses its class's `T` with no receiver: the
    # value binds it, or `_types=` names it; `static_pair(left: T, right: U)`
    # binds both from the values.
    assert await GenericBox.static_echo(11) == 11
    assert await GenericBox.static_echo("x") == "x"
    assert await GenericBox.static_echo(11, _types={"T": int}) == 11  # pyright: ignore[reportCallIssue]
    assert await GenericBox.static_pair(11, "text") == "int | string"


async def test_generic_calls_generic_static_infers_binding():
    # A generic static method's own `V` appears in a parameter (`value: V`), so
    # a bare call now INFERS it from the value — no subscript needed. (Was a hard
    # SDK error pre-inference; see test_generic_inference.py for the inference
    # suite. The explicit subscript form still works above.)
    box = await GenericBox.new(value=5)
    assert isinstance(box, GenericBox)
    assert box.value == 5


# --- NamedStatic<A,B,C>.make<D,E> : static TypeVar names DIFFER from the class -
# Proves the named `TyArg` wire slots each binding by TypeVar *name* into the
# static frame's own params (`[D, E]`) — no phantom class params. This is the
# case the named wire exists for (01pt5).


async def test_generic_calls_named_static_distinct_typevar_names():
    assert await NamedStatic.make[int, str](1, "x") == "int | string"


# --- Negative: an instance method needing class args on an UN-parameterized
# receiver must raise (the class TypeVars can't be recovered).


async def test_generic_calls_instance_method_unparameterized_receiver_raises():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


# --- extract<A, B, C, D>(a: GenericPair<GenericPair<A,B>, GenericPair<C,D>>) --
# Nested generic. Binding-sensitive: body is `reflect.Type.of<A|B|C|D>()`.


async def test_generic_calls_extract_explicit():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


# ===========================================================================
# basic case, `T` in return position only
# ===========================================================================


# --- parse_as<T>(source: string) -> T : return-position-only TypeVar --------


async def test_generic_calls_parse_as_explicit():
    # `T` bound by the host via the subscript (Python surface for `$types`).
    pair = await parse_as[StringIntPair]('{"my_string": "x", "my_int": 3}')
    assert isinstance(pair, StringIntPair)
    assert (pair.my_string, pair.my_int) == ("x", 3)
    assert await parse_as[int]("42") == 42


# ===========================================================================
# complex cases
# ===========================================================================


# --- second_of<T>(p: GenericPair<int, T>) -> T : partially-bound class param -


async def test_generic_calls_second_of_explicit():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


# --- list_head<T>(list: GenericRecursive<T>) -> T : recursive generic arg ----


async def test_generic_calls_list_head_explicit():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


# --- choose<T>(left: T, right: T) -> T : unification across two args ---------


async def test_generic_calls_choose_explicit():
    assert await choose[int](1, 2) == 1
    assert await choose[str]("a", "b") == "a"


# --- read_items<T>(shape: ContainerShapes<T>) -> T[] : one T, many fields ----


async def test_generic_calls_read_items_explicit():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


# ===========================================================================
# outbound generics
# ===========================================================================


# --- wrap<T>(x: T) -> GenericBox<T> : bind `T`, return a generic over it ------


async def test_generic_calls_wrap_explicit():
    w = await wrap[int](5)
    assert isinstance(w, GenericBox)
    assert w.value == 5


# ===========================================================================
# reified generics returned by NON-generic functions
# ===========================================================================
# The outbound mirror of `consume_int_wrapper`: no TypeVar binding and no
# inference — the callee's return type pins the class type args at the
# definition site, so the host only has to decode a fully-concrete generic
# instance flowing back out. One test per reification shape.


def _type_args(obj):
    """The concrete type args bound on a returned Pydantic generic instance.

    A reified generic comes back as a *parametrized* subclass (`GenericBox[int]`),
    whose `__pydantic_generic_metadata__["args"]` holds the bound args. A bare,
    unbound instance instead has empty `args` and a leftover `~T` in `parameters`
    — so a non-empty tuple here proves the host actually bound the TypeVars.
    """
    return type(obj).__pydantic_generic_metadata__["args"]


# --- make_int_box() -> GenericBox<int> : one TypeVar, used once -------------


async def test_generic_calls_make_int_box_reified():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


async def test_generic_calls_make_int_container_reified():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


async def test_generic_calls_make_nested_box_reified():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


async def test_generic_calls_make_int_str_bool_triple_reified():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")
