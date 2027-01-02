"""Generic *function-call* coverage — the INFERENCE variant (generic_tests).

Sibling of `test_generic_calls.py` (the explicit-subscript suite). Here every
call is **bare**: no `fn[T](...)` subscript and no `_types=`. The engine solves
each TypeVar from the argument *values* (inbound-inference, 01a/01b), so these
calls produce the same result the explicit form does — minus the binding the
caller no longer has to write.

Case labels map to `thoughts/.../inbound-inference/00b3-labeled-cases.md`.
A TypeVar buried in a union beside a concrete member (00b3 G5/§H) is now IN
SCOPE (02a reverses G5): inference subtracts the concrete siblings and routes
the residual to the TypeVar. Genuinely uninferable cases (return/body-only
vars, §E; a value fully absorbed by a concrete sibling) still require `_types=`
and are pinned here as negative cases — inference leaves them for Gate A.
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
    SomeEnum,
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
    one_type_arg,
    optional_only,
    maybe_id,
    first_or,
    values_of,
    elem_type,
    apply,
    pair,
    merge,
    combine,
    glue,
    triple_choose,
    two_in_union,
)


async def _assert_type_error(call, *needles):
    """A failed generic call must surface as a Python ``TypeError`` (the engine's
    `EngineError::TypeMismatch` ⇒ `baml.errors.TypeMismatch` ⇒ native `TypeError`,
    not an opaque `BamlPanic`), and its message must mention each `needle`. Pins
    both the *type* and the *message* of every inference rejection."""
    with pytest.raises(TypeError) as excinfo:
        await call()
    message = str(excinfo.value)
    for needle in needles:
        assert needle in message, f"missing {needle!r} in TypeError message: {message!r}"
    return excinfo


# ===========================================================================
# §A — single TypeVar inferred from one argument value
# ===========================================================================


async def test_generic_inference_identity_infers_primitives():
    # T1/T2: T bound from the value; identity returns it unchanged.
    assert await identity(5) == 5
    assert await identity("hi") == "hi"
    assert await identity(True) is True


async def test_generic_inference_identity_infers_user_class():
    # T3: T = StringIntPair, recovered from the instance value.
    pair = StringIntPair(my_string="a", my_int=1)
    assert await identity(pair) == pair


async def test_generic_inference_identity_infers_generic_instance():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


async def test_generic_inference_identity_async_infers():
    # T5: the async path infers identically.
    from baml_sdk.generic_tests import identity

    assert await identity(7) == 7


async def test_generic_inference_identity_null_binds_null():
    # §I I4: `None` is a value of exactly one BAML type, `null`, and the engine
    # infers from the concrete types of the values that arrived ⇒ T = null, as
    # the compile-time unifier does; the value round-trips.
    assert await identity(None) is None


# SDK_PARITY_LINT(skip): validates Python default-argument stubs and runtime TypeVar inference
async def test_generic_inference_default_only_value_position():
    # With the only argument left to its default, no value arrives to bind `T`,
    # and BAML never guesses a type argument ⇒ must-specify; a value binds it.
    await _assert_type_error(lambda: optional_only(), "could not infer a type", "optional_only")
    assert await optional_only(x=7) == 7
    assert await optional_only(_types={"T": int}) is None


async def test_generic_inference_identity_unbound_generic_instance_round_trips():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


# ===========================================================================
# §B — structural / container solving across one or more arguments
# ===========================================================================


async def test_generic_inference_make_triple_infers_multiple_typevars():
    # T6: A=int (scalar), B=string (list element), C=bool (map value) — all three
    # inferred from differently-shaped arguments at once.
    t = await make_triple(
        1, ListRef[str](["a", "b"]), MapRef[str, bool]({"k": True})
    )
    assert isinstance(t, GenericTriple)
    assert t.first == 1
    assert list(t.second) == ["a", "b"]
    assert dict(t.third.items()) == {"k": True}


async def test_generic_inference_second_of_infers_from_nested_generic():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


async def test_generic_inference_read_items_infers_from_instance_wire_args():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


async def test_generic_inference_list_head_infers_from_recursive_generic():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


async def test_generic_inference_extract_infers_four_typevars_from_nesting():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


# ===========================================================================
# §C — union unification: one TypeVar across two argument positions
# ===========================================================================


async def test_generic_inference_choose_infers_unified_typevar():
    # T14: choose(5, 6) ⇒ T = int (the two bindings merge to one). Body returns
    # `left`, so the call returns 5.
    assert await choose(5, 6) == 5
    assert await choose("a", "b") == "a"


async def test_generic_inference_choose_infers_divergent_union():
    # T15: choose(5, "asdf") ⇒ T = int | string (a capability inference unlocks
    # over the explicit form, which forces a single T). Returns `left` = 5.
    assert await choose(5, "asdf") == 5


# ===========================================================================
# §D — partial binding: explicit seed for one TypeVar, infer the rest
# ===========================================================================


async def test_generic_inference_make_triple_partial_explicit_then_infer():
    t = await make_triple(
        1, ListRef[str](["x", "y"]), MapRef[str, bool]({"k": True}), _types={"A": int}
    )
    assert isinstance(t, GenericTriple)
    assert t.first == 1
    assert list(t.second) == ["x", "y"]
    assert dict(t.third.items()) == {"k": True}


# ===========================================================================
# §G/outbound — infer T, return a generic over it
# ===========================================================================


async def test_generic_inference_wrap_infers_and_returns_generic():
    # T29: wrap(5) infers T=int and returns a GenericBox<int>.
    w = await wrap(5)
    assert isinstance(w, GenericBox)
    assert w.value == 5


# ===========================================================================
# §K — methods: class T from the receiver, method TypeVars inferred from args
# ===========================================================================


async def test_generic_inference_genericbox_pair_with_infers_method_typevar():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


async def test_generic_inference_generic_static_infers_own_typevar():
    # T38: GenericBox.new<V>(value: V) — V inferred from the value, no subscript.
    box = await GenericBox.new(value=5)
    assert isinstance(box, GenericBox)
    assert box.value == 5


async def test_generic_inference_named_static_infers_distinct_typevars():
    # T39: NamedStatic.make<D,E>(d, e) — D=int, E=string inferred from the args.
    assert await NamedStatic.make(1, "x") == "int | string"


# ===========================================================================
# Out-of-scope / must-specify: inference finds no evidence ⇒ engine rejects
# ===========================================================================


async def test_generic_inference_union_with_concrete_sibling_infers_typevar():
    # 02a reverses 00b3 G5/§H: a TypeVar buried in a union beside concrete
    # members (`x: T | string | null`) is NOW solved by inference. The `int`
    # actual is not absorbed by the `string`/`null` siblings, so it routes to
    # `T` ⇒ T=int, matching the explicit form `tag_or_value[int](5) == "int"`.
    assert await tag_or_value(5) == "int"


async def test_generic_inference_union_concrete_sibling_absorbs_value_binds_never():
    # §H H3: a `string` actual IS absorbed by the concrete `string` sibling, so
    # nothing pins `T`: the value could be a `T` or not, and the tie breaks to
    # `T = never`. Naming `T` still wins.
    assert await tag_or_value("hi") == "never"
    assert await tag_or_value("hi", _types={"T": int}) == "int"


async def test_generic_inference_union_null_actual_binds_never():
    # `None` is a `null`, and the `null` sibling of `T | string | null` takes
    # it exactly as the `string` sibling takes "hi": nothing pins `T`, and the
    # tie breaks to `T = never`, the type no value has.
    assert await tag_or_value(None) == "never"


async def test_generic_inference_return_only_var_still_requires_binding():
    # §E: parse_as<T>(source: string) -> T — T appears only in return position,
    # so no argument can carry it. Inference finds nothing ⇒ the engine rejects
    # the call as a TYPE error (Python `TypeError`), and the message complains
    # that the type parameter couldn't be inferred and names the function.
    await _assert_type_error(
        lambda: parse_as("42"),
        "could not infer a type",
        "parse_as",
    )


async def test_generic_inference_body_only_var_still_requires_binding():
    # §E: one_type_arg<T>() reflects T but takes no argument ⇒ uninferable ⇒ a
    # Python `TypeError` whose message complains about the un-inferrable type
    # parameter and names the function.
    await _assert_type_error(
        lambda: one_type_arg(),
        "could not infer a type",
        "one_type_arg",
    )


# ===========================================================================
# §J — variance soundness (02d/02e): conflicting occurrences of one TypeVar
# across invariant/covariant positions have no consistent binding ⇒ REJECT,
# instead of fabricating an unsound union. Agreeing occurrences still bind.
# ===========================================================================


async def test_generic_inference_pair_invariant_list_conflict_rejects():
    await _assert_type_error(
        lambda: pair(ListRef[int]([1, 2]), ListRef[str](["a", "b"])),
        "can't be reconciled",
        "pair",
        "int",
        "string",
    )


async def test_generic_inference_pair_invariant_list_agree_binds():
    assert await pair(ListRef[int]([1, 2]), ListRef[int]([3, 4])) == "int"


async def test_generic_inference_choose_union_outside_container_is_sound():
    left = ListRef[int]([1, 2])
    res = await choose(left, ListRef[str](["a"]))
    assert res is left
    assert list(res) == [1, 2]


async def test_generic_inference_merge_invariant_map_value_conflict_rejects():
    await _assert_type_error(
        lambda: merge(MapRef[str, int]({"k": 1}), MapRef[str, str]({"k": "a"})),
        "can't be reconciled",
        "merge",
    )


async def test_generic_inference_combine_invariant_class_arg_conflict_rejects():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


async def test_generic_inference_glue_invariant_vs_covariant_conflict_rejects():
    await _assert_type_error(
        lambda: glue(1, ListRef[str](["a"])),
        "can't be reconciled",
        "glue",
    )


async def test_generic_inference_glue_invariant_and_covariant_agree_binds():
    assert await glue(1, ListRef[int]([2, 3])) == "int"


async def test_generic_inference_two_typevar_union_is_uninferrable_rejects():
    # J12: two_in_union<T,U>(x: T | U | int) ⇒ two free vars in one union have no
    # principled split without an explicit hint ⇒ reject as a Python `TypeError`
    # (distinct from §H, which is ONE var beside concrete members).
    await _assert_type_error(
        lambda: two_in_union("hello"),
        "two_in_union",
    )


# ===========================================================================
# §D — n-ary covariant join, and §B heterogeneous container element
# ===========================================================================


async def test_generic_inference_triple_choose_three_covariant_join():
    # D3: triple_choose(5, "asdf", True) ⇒ T = int | string | bool — three
    # covariant bare-arg occurrences union-merge (n-ary, not pairwise).
    assert await triple_choose(5, "asdf", True) == "int | string | bool"


async def test_generic_inference_make_triple_heterogeneous_list_element_unions():
    t = await make_triple(
        1, ListRef[int | str]([1, "x"]), MapRef[str, bool]({"k": True})
    )
    assert isinstance(t, GenericTriple)
    assert list(t.second) == [1, "x"]


async def test_generic_inference_choose_divergent_generic_instances_union():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


async def test_generic_inference_tag_or_value_binds_generic_instance():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


# ===========================================================================
# §B — empty collections on a FREE function
# ===========================================================================


# SDK_PARITY_LINT(skip): Bridge3 v7 ListRef[T]() carries explicit element type; plain [] is rejected
async def test_generic_inference_first_or_empty_list_requires_binding():
    with pytest.raises(TypeError):
        await first_or([])  # type: ignore[arg-type]
    assert await first_or(ListRef[int](), _types={"T": int}) is None
    assert await first_or(ListRef[int]()) is None


async def test_generic_inference_first_or_nonempty_infers_element():
    assert await first_or(ListRef[int]([7, 8, 9])) == 7


# SDK_PARITY_LINT(skip): Bridge3 v7 MapRef[K, V]() carries explicit value type; plain {} is rejected
async def test_generic_inference_values_of_empty_map_requires_binding():
    with pytest.raises(TypeError):
        await values_of({})  # type: ignore[arg-type]
    assert list(await values_of(MapRef[str, int](), _types={"T": int})) == []
    assert list(await values_of(MapRef[str, int]())) == []


async def test_generic_inference_values_of_nonempty_returns_values():
    assert list(await values_of(MapRef[str, int]({"a": 1, "b": 2}))) == [1, 2]


# ===========================================================================
# §C — caller-specified & partial binding via the SUBSCRIPT host surface
# (distinct from the `_types=` surface above). C1 seeds one var, C3 seeds all.
# ===========================================================================


def test_generic_inference_make_triple_partial_subscript_requires_full_arity():
    with pytest.raises(TypeError):
        make_triple[int](5, ListRef[str](["hello", "world"]), MapRef[str, int]({"asdf": 5}))


async def test_generic_inference_make_triple_subscript_fully_bound():
    t = await make_triple[int, str, bool](
        5, ListRef[str](["x"]), MapRef[str, bool]({"k": True})
    )
    assert isinstance(t, GenericTriple)
    assert t.first == 5
    assert list(t.second) == ["x"]
    assert dict(t.third.items()) == {"k": True}


# ===========================================================================
# §E — must-specify (negatives above); the explicit `_types=` form succeeds.
# ===========================================================================


async def test_generic_inference_one_type_arg_explicit_types_succeeds():
    # E2: the body-only var is uninferable (E1), but supplying it via `_types=`
    # succeeds and reflects the bound type.
    assert await one_type_arg(_types={"T": int}) == "int"


async def test_generic_inference_parse_as_explicit_types_succeeds():
    # E4: the return-only var is uninferable (E3); `_types=` binds it and the
    # value parses to the bound type.
    assert await parse_as("42", _types={"T": int}) == 42


# ===========================================================================
# §G — unbound generic instances: the bridge recovers the type arguments from
# the fields, so bound and unbound instances cross the wire alike.
# ===========================================================================


async def test_generic_inference_second_of_unbound_instance_recovers_field_type():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


async def test_generic_inference_identity_nested_unbound_round_trips():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


async def test_generic_inference_wrap_infers_and_returns_bound_generic():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


# ===========================================================================
# §I — nullable param, literal/enum widening edges.
# ===========================================================================


async def test_generic_inference_maybe_id_present_value_infers():
    # I1: the non-null arm of `T?` binds against the int actual ⇒ T=int; the value
    # round-trips.
    assert await maybe_id(5) == 5


async def test_generic_inference_maybe_id_null_round_trips():
    # I4: a `null` actual is a value of type `null`; under `T?` the engine
    # binds what the union leaves to `T` and the value round-trips. Naming `T`
    # explicitly is accepted too.
    assert await maybe_id(None) is None
    assert await maybe_id(None, _types={"T": int}) is None


async def test_generic_inference_identity_enum_round_trips():
    # I3 (python surface): an enum value rides through inference and round-trips.
    # The codegen emits `SomeEnum(str, enum.Enum)`, but proto.py's `enum` arm now
    # precedes its `str` arm, so a str-enum encodes on the wire as an
    # `EnumVariant` (T binds to the enum type `SomeEnum`, not `string`) and the
    # value decodes back to the enum member — matching the bex layer, where a
    # `Variant` actual is unambiguously an enum. The `isinstance` check is
    # load-bearing: a bare `string` round-trip (the old behavior) would still pass
    # `== SomeEnum.VARIANT` via str-enum equality, so only the type assertion
    # proves the value came back as a real enum member rather than its string value.
    result = await identity(SomeEnum.VARIANT)
    assert result == SomeEnum.VARIANT
    assert isinstance(result, SomeEnum)


# ===========================================================================
# §F — host-only object boundary (the `baml.host.Value` round-trip lives at the
# bex layer).
# ===========================================================================


async def test_generic_inference_host_only_object_not_encodable_from_python():
    # §F (host boundary): the §F `baml.host.Value` round-trip (an arbitrary host
    # object riding opaquely) is reachable at the bex/value layer, but the Python bridge
    # only encodes primitives, lists, maps, callables, and Pydantic models — an
    # arbitrary Python object has no wire encoding and is rejected at encode time
    # with a TypeError BEFORE the call reaches the engine. This pins the SDK-side
    # boundary that makes F1–F3 a bex-only concern.
    class HostThing:
        def __init__(self, n: int) -> None:
            self.n = n

    with pytest.raises(TypeError) as excinfo:
        await identity(HostThing(3))
    assert "cannot encode" in str(excinfo.value)
    assert "no BAML type" in str(excinfo.value)


# ===========================================================================
# §J J13 — a function-typed (host callable) argument poisons its TypeVars: they
# must be specified up front (the bridge can't infer from / validate against an
# opaque handle), even though `x` would otherwise pin `T`.
# ===========================================================================


async def test_generic_inference_apply_closure_poisons_typevars_must_specify():
    # J13: `apply(lambda v: v + 1, 5)` — `T` is poisoned by its occurrence in the
    # closure parameter `(T)` (even though `x=5` would pin it) and `R` lives only
    # in the closure's return, so both must be specified; bare ⇒ rejected as a
    # Python `TypeError` complaining that a type parameter couldn't be inferred.
    await _assert_type_error(
        lambda: apply(lambda v: v + 1, 5),
        "could not infer a type",
        "apply",
    )


async def test_generic_inference_apply_closure_typevars_specified_succeeds():
    # J13 (positive): once `T` and `R` are specified, the call goes through and the
    # callable is invoked ⇒ apply(lambda v: v + 1, 5) == 6.
    assert await apply(lambda v: v + 1, 5, _types={"T": int, "R": int}) == 6


# ===========================================================================
# §L — methods: class T from the receiver, method vars from method args.
# ===========================================================================


async def test_generic_inference_genericbox_get_infers_class_var_from_receiver():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


async def test_generic_inference_genericbox_pair_with_unbound_receiver_recovers_class_var():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


async def test_generic_inference_make_triple_types_kwarg_contradicted_by_actual_rejects():
    await _assert_type_error(
        lambda: make_triple(
            "nope",
            ListRef[str](["x"]),
            MapRef[str, bool]({"k": True}),
            _types={"A": int},
        ),
        "make_triple",
    )


async def test_generic_inference_make_triple_full_subscript_contradicted_by_actual_rejects():
    await _assert_type_error(
        lambda: make_triple[int, str, bool](
            "nope", ListRef[str](["x"]), MapRef[str, bool]({"k": True})
        ),
        "make_triple",
    )


async def test_generic_inference_elem_type_heterogeneous_array_unifies():
    assert await elem_type(ListRef[int | str]([1, "x"])) == "int | string"


async def test_generic_inference_elem_type_homogeneous_array_is_single_type():
    assert await elem_type(ListRef[int]([1, 2, 3])) == "int"


async def test_generic_inference_elem_type_three_way_heterogeneous_array_unifies():
    rendered = await elem_type(ListRef[int | str | bool]([1, "x", True]))
    assert "int" in rendered and "string" in rendered and "bool" in rendered


async def test_generic_inference_read_items_unbound_container_recovers_t_from_fields():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


async def test_generic_inference_list_head_unbound_recursive_recovers_t_from_fields():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


async def test_generic_inference_extract_fully_unbound_nested_pair_recovers_all_vars():
    pytest.skip("deferred to Bridge3 generic/interface handle follow-up PR")


# ===========================================================================
# §D concrete-type join — the covariant union-merge also handles non-primitive
# actuals: a concrete BAML class and an enum participate in the join.
# ===========================================================================


async def test_generic_inference_triple_choose_join_includes_concrete_class():
    # triple_choose(int, StringIntPair, string) — the covariant join merges a
    # primitive, a concrete BAML class, and a primitive ⇒ T includes StringIntPair.
    rendered = await triple_choose(5, StringIntPair(my_string="a", my_int=1), "x")
    assert "int" in rendered and "StringIntPair" in rendered and "string" in rendered


async def test_generic_inference_triple_choose_join_includes_enum_variant():
    # triple_choose(int, SomeEnum, StringIntPair) — the covariant join merges a
    # primitive, an enum, and a concrete class. proto.py now encodes a str-enum as
    # an `EnumVariant` (see test_identity_enum_round_trips), so the enum actual
    # rides as the enum type `SomeEnum` and the join is the full
    # `T = int | SomeEnum | StringIntPair`.
    rendered = await triple_choose(
        5, SomeEnum.VARIANT, StringIntPair(my_string="a", my_int=1)
    )
    assert (
        "int" in rendered and "SomeEnum" in rendered and "StringIntPair" in rendered
    )
