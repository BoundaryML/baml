
import pytest

import baml_sdk  # noqa: F401  — initializes the BAML runtime
from baml_sdk.generic_tests import (
    StringIntPair,
    GenericPair,
    GenericTriple,
    GenericBox,
    GenericRecursive,
    ContainerShapes,
    NamedStatic,
    SomeEnum,
    identity_sync,
    second_of_sync,
    tag_or_value_sync,
    list_head_sync,
    choose_sync,
    read_items_sync,
    make_triple_sync,
    extract_sync,
    wrap_sync,
    parse_as_sync,
    one_type_arg_sync,
    optional_only_sync,
    maybe_id_sync,
    first_or_sync,
    values_of_sync,
    elem_type_sync,
    apply_sync,
    pair_sync,
    merge_sync,
    combine_sync,
    glue_sync,
    triple_choose_sync,
    two_in_union_sync,
)


def _assert_type_error(call, *needles):
    with pytest.raises(TypeError) as excinfo:
        call()
    message = str(excinfo.value)
    for needle in needles:
        assert needle in message, f"missing {needle!r} in TypeError message: {message!r}"
    return excinfo


def test_generic_inference_identity_infers_primitives():
    assert identity_sync(5) == 5
    assert identity_sync("hi") == "hi"
    assert identity_sync(True) is True


def test_generic_inference_identity_infers_user_class():
    pair = StringIntPair(my_string="a", my_int=1)
    assert identity_sync(pair) == pair


def test_generic_inference_identity_infers_generic_instance():
    box = GenericBox[int](value=5)
    assert identity_sync(box) == box

    nested = GenericBox[GenericBox[str]](value=GenericBox[str](value="hello"))
    assert identity_sync(nested) == nested


async def test_generic_inference_identity_async_infers():
    from baml_sdk.generic_tests import identity

    assert await identity(7) == 7


def test_generic_inference_identity_null_binds_null():
    assert identity_sync(None) is None


def test_generic_inference_default_only_value_position():
    _assert_type_error(lambda: optional_only_sync(), "could not infer a type", "optional_only")
    assert optional_only_sync(x=7) == 7
    assert optional_only_sync(_types={"T": int}) is None


def test_generic_inference_identity_unbound_generic_instance_round_trips():
    unbound = GenericBox(value=5)
    assert identity_sync(unbound) == unbound


def test_generic_inference_make_triple_infers_multiple_typevars():
    t = make_triple_sync(1, ["a", "b"], {"k": True})
    assert isinstance(t, GenericTriple)
    assert t.first == 1
    assert t.second == ["a", "b"]
    assert t.third == {"k": True}


def test_generic_inference_second_of_infers_from_nested_generic():
    assert second_of_sync(GenericPair[int, str](first=1, second="hi")) == "hi"
    pair = StringIntPair(my_string="z", my_int=9)
    p = GenericPair[int, StringIntPair](first=0, second=pair)
    assert second_of_sync(p) == pair


def test_generic_inference_read_items_infers_from_instance_wire_args():
    container = ContainerShapes[int](
        item=1, items=[1, 2, 3], by_key={"k": 4}, maybe=None, mixed=None
    )
    assert read_items_sync(container) == [1, 2, 3]

    empty_fields = ContainerShapes[int](
        item=1, items=[], by_key={}, maybe=None, mixed=None
    )
    assert read_items_sync(empty_fields) == []


def test_generic_inference_list_head_infers_from_recursive_generic():
    linked = GenericRecursive[int](
        value=7, next=GenericRecursive[int](value=8, next=None)
    )
    assert list_head_sync(linked) == 7


def test_generic_inference_extract_infers_four_typevars_from_nesting():
    pair = GenericPair[GenericPair[int, str], GenericPair[bool, float]](
        first=GenericPair[int, str](first=1, second="a"),
        second=GenericPair[bool, float](first=True, second=1.5),
    )
    assert extract_sync(pair) == "int | string | bool | float"


def test_generic_inference_choose_infers_unified_typevar():
    assert choose_sync(5, 6) == 5
    assert choose_sync("a", "b") == "a"


def test_generic_inference_choose_infers_divergent_union():
    assert choose_sync(5, "asdf") == 5


def test_generic_inference_make_triple_partial_explicit_then_infer():
    t = make_triple_sync(1, ["x", "y"], {"k": True}, _types={"A": int})
    assert isinstance(t, GenericTriple)
    assert t.first == 1
    assert t.second == ["x", "y"]
    assert t.third == {"k": True}


def test_generic_inference_wrap_infers_and_returns_generic():
    w = wrap_sync(5)
    assert isinstance(w, GenericBox)
    assert w.value == 5


def test_generic_inference_genericbox_pair_with_infers_method_typevar():
    b = GenericBox[int](value=5)
    assert b.pair_with_sync("hello world") == "int | string"


def test_generic_inference_generic_static_infers_own_typevar():
    box = GenericBox.new_sync(value=5)
    assert isinstance(box, GenericBox)
    assert box.value == 5


def test_generic_inference_named_static_infers_distinct_typevars():
    assert NamedStatic.make_sync(1, "x") == "int | string"


def test_generic_inference_union_with_concrete_sibling_infers_typevar():
    assert tag_or_value_sync(5) == "int"


def test_generic_inference_union_concrete_sibling_absorbs_value_binds_never():
    assert tag_or_value_sync("hi") == "never"
    assert tag_or_value_sync("hi", _types={"T": int}) == "int"


def test_generic_inference_union_null_actual_binds_never():
    assert tag_or_value_sync(None) == "never"


def test_generic_inference_return_only_var_still_requires_binding():
    _assert_type_error(
        lambda: parse_as_sync("42"),
        "could not infer a type",
        "parse_as",
    )


def test_generic_inference_body_only_var_still_requires_binding():
    _assert_type_error(
        lambda: one_type_arg_sync(),
        "could not infer a type",
        "one_type_arg",
    )


def test_generic_inference_pair_invariant_list_conflict_rejects():
    _assert_type_error(
        lambda: pair_sync([1, 2], ["a", "b"]),
        "can't be reconciled",
        "pair",
        "int",
        "string",
    )


def test_generic_inference_pair_invariant_list_agree_binds():
    assert pair_sync([1, 2], [3, 4]) == "int"


def test_generic_inference_choose_union_outside_container_is_sound():
    assert choose_sync([1, 2], ["a"]) == [1, 2]


def test_generic_inference_merge_invariant_map_value_conflict_rejects():
    _assert_type_error(
        lambda: merge_sync({"k": 1}, {"k": "a"}),
        "can't be reconciled",
        "merge",
    )


def test_generic_inference_combine_invariant_class_arg_conflict_rejects():
    _assert_type_error(
        lambda: combine_sync(GenericBox[int](value=1), GenericBox[str](value="x")),
        "can't be reconciled",
        "combine",
    )


def test_generic_inference_glue_invariant_vs_covariant_conflict_rejects():
    _assert_type_error(
        lambda: glue_sync(1, ["a"]),
        "can't be reconciled",
        "glue",
    )


def test_generic_inference_glue_invariant_and_covariant_agree_binds():
    assert glue_sync(1, [2, 3]) == "int"


def test_generic_inference_two_typevar_union_is_uninferrable_rejects():
    _assert_type_error(
        lambda: two_in_union_sync("hello"),
        "two_in_union",
    )


def test_generic_inference_triple_choose_three_covariant_join():
    assert triple_choose_sync(5, "asdf", True) == "int | string | bool"


def test_generic_inference_make_triple_heterogeneous_list_element_unions():
    t = make_triple_sync(1, [1, "x"], {"k": True})
    assert isinstance(t, GenericTriple)
    assert t.second == [1, "x"]


def test_generic_inference_choose_divergent_generic_instances_union():
    left = GenericBox[int](value=1)
    assert choose_sync(left, GenericBox[str](value="x")) == left


def test_generic_inference_tag_or_value_binds_generic_instance():
    rendered = tag_or_value_sync(GenericBox[str](value="asdf"))
    assert "GenericBox" in rendered and "string" in rendered


def test_generic_inference_first_or_empty_list_requires_binding():
    _assert_type_error(lambda: first_or_sync([]), "could not infer a type", "first_or")
    assert first_or_sync([], _types={"T": int}) is None


def test_generic_inference_first_or_nonempty_infers_element():
    assert first_or_sync([7, 8, 9]) == 7


def test_generic_inference_values_of_empty_map_requires_binding():
    _assert_type_error(lambda: values_of_sync({}), "could not infer a type", "values_of")
    assert values_of_sync({}, _types={"T": int}) == []


def test_generic_inference_values_of_nonempty_returns_values():
    assert values_of_sync({"a": 1, "b": 2}) == [1, 2]


def test_generic_inference_make_triple_partial_subscript_requires_full_arity():
    with pytest.raises(TypeError):
        make_triple_sync[int](5, ["hello", "world"], {"asdf": 5})


def test_generic_inference_make_triple_subscript_fully_bound():
    t = make_triple_sync[int, str, bool](5, ["x"], {"k": True})
    assert isinstance(t, GenericTriple)
    assert t.first == 5
    assert t.second == ["x"]
    assert t.third == {"k": True}


def test_generic_inference_one_type_arg_explicit_types_succeeds():
    assert one_type_arg_sync(_types={"T": int}) == "int"


def test_generic_inference_parse_as_explicit_types_succeeds():
    assert parse_as_sync("42", _types={"T": int}) == 42


def test_generic_inference_second_of_unbound_instance_recovers_field_type():
    assert second_of_sync(GenericPair(first=1, second="hi")) == "hi"


def test_generic_inference_identity_nested_unbound_round_trips():
    nested = GenericBox(value=GenericBox(value="hello"))
    assert identity_sync(nested) == nested


def test_generic_inference_wrap_infers_and_returns_bound_generic():
    assert wrap_sync(5) == GenericBox[int](value=5)


def test_generic_inference_maybe_id_present_value_infers():
    assert maybe_id_sync(5) == 5


def test_generic_inference_maybe_id_null_round_trips():
    assert maybe_id_sync(None) is None
    assert maybe_id_sync(None, _types={"T": int}) is None


def test_generic_inference_identity_enum_round_trips():
    result = identity_sync(SomeEnum.VARIANT)
    assert result == SomeEnum.VARIANT
    assert isinstance(result, SomeEnum)


def test_generic_inference_host_only_object_not_encodable_from_python():
    class HostThing:
        def __init__(self, n: int) -> None:
            self.n = n

    with pytest.raises(TypeError) as excinfo:
        identity_sync(HostThing(3))
    assert "cannot encode" in str(excinfo.value)
    assert "no BAML type" in str(excinfo.value)


def test_generic_inference_apply_closure_poisons_typevars_must_specify():
    _assert_type_error(
        lambda: apply_sync(lambda v: v + 1, 5),
        "could not infer a type",
        "apply",
    )


def test_generic_inference_apply_closure_typevars_specified_succeeds():
    assert apply_sync(lambda v: v + 1, 5, _types={"T": int, "R": int}) == 6


def test_generic_inference_genericbox_get_infers_class_var_from_receiver():
    assert GenericBox[int](value=5).get_sync() == "int"


def test_generic_inference_genericbox_pair_with_unbound_receiver_recovers_class_var():
    assert GenericBox(value=5).pair_with_sync("x") == "int | string"


def test_generic_inference_make_triple_types_kwarg_contradicted_by_actual_rejects():
    _assert_type_error(
        lambda: make_triple_sync("nope", ["x"], {"k": True}, _types={"A": int}),
        "make_triple",
    )


def test_generic_inference_make_triple_full_subscript_contradicted_by_actual_rejects():
    _assert_type_error(
        lambda: make_triple_sync[int, str, bool]("nope", ["x"], {"k": True}),
        "make_triple",
    )


def test_generic_inference_elem_type_heterogeneous_array_unifies():
    assert elem_type_sync([1, "x"]) == "int | string"


def test_generic_inference_elem_type_homogeneous_array_is_single_type():
    assert elem_type_sync([1, 2, 3]) == "int"


def test_generic_inference_elem_type_three_way_heterogeneous_array_unifies():
    rendered = elem_type_sync([1, "x", True])
    assert "int" in rendered and "string" in rendered and "bool" in rendered


def test_generic_inference_read_items_unbound_container_recovers_t_from_fields():
    unbound = ContainerShapes(
        item=1, items=[1, 2, 3], by_key={"k": 4}, maybe=None, mixed=None
    )
    assert read_items_sync(unbound) == [1, 2, 3]


def test_generic_inference_list_head_unbound_recursive_recovers_t_from_fields():
    unbound = GenericRecursive(value=7, next=GenericRecursive(value=8, next=None))
    assert list_head_sync(unbound) == 7


def test_generic_inference_extract_fully_unbound_nested_pair_recovers_all_vars():
    fully_unbound = GenericPair(
        first=GenericPair(first=1, second="a"),
        second=GenericPair(first=True, second=1.5),
    )
    assert extract_sync(fully_unbound) == "int | string | bool | float"


def test_generic_inference_triple_choose_join_includes_concrete_class():
    rendered = triple_choose_sync(5, StringIntPair(my_string="a", my_int=1), "x")
    assert "int" in rendered and "StringIntPair" in rendered and "string" in rendered


def test_generic_inference_triple_choose_join_includes_enum_variant():
    rendered = triple_choose_sync(
        5, SomeEnum.VARIANT, StringIntPair(my_string="a", my_int=1)
    )
    assert (
        "int" in rendered and "SomeEnum" in rendered and "StringIntPair" in rendered
    )
