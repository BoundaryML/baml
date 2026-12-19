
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
    consume_int_wrapper_sync,
    one_type_arg_sync,
    two_type_args_sync,
    make_int_box_sync,
    make_int_container_sync,
    make_nested_box_sync,
    make_int_str_bool_triple_sync,
)


def test_generic_calls_identity_explicit():
    assert identity_sync[int](5) == 5
    assert identity_sync[str]("hi") == "hi"

    pair = StringIntPair(my_string="a", my_int=1)
    assert identity_sync[StringIntPair](pair) == pair

    box = GenericBox[GenericBox[str]](value=GenericBox[str](value="hello"))
    assert identity_sync[GenericBox[GenericBox[str]]](box) == box

    triple = GenericTriple[GenericBox[str], float, bool](
        first=GenericBox[str](value="hello"),
        second=[1.1, 2.2],
        third={"lorem": True, "ipsum": False},
    )
    assert identity_sync[GenericTriple[GenericBox[str], float, bool]](triple) == triple


async def test_generic_calls_identity_async_explicit():
    from baml_sdk.generic_tests import identity

    assert await identity[int](7) == 7


def test_generic_calls_tag_or_value_explicit():
    assert tag_or_value_sync[int](5) == "int"
    assert tag_or_value_sync[str]("plain") == "string"
    pair = StringIntPair(my_string="b", my_int=2)
    assert "StringIntPair" in tag_or_value_sync[StringIntPair](pair)


def test_generic_calls_make_triple_explicit():
    t = make_triple_sync[int, str, bool](1, ["a", "b"], {"k": True})
    assert isinstance(t, GenericTriple)
    assert t.first == 1
    assert t.second == ["a", "b"]
    assert t.third == {"k": True}


def test_generic_calls_one_type_arg_explicit():
    assert one_type_arg_sync[int]() == "int"
    assert one_type_arg_sync[str]() == "string"
    nested = one_type_arg_sync[GenericBox[int]]()
    assert "GenericBox" in nested and "int" in nested


def test_generic_calls_two_type_args_explicit():
    assert two_type_args_sync[int, str]() == "int | string"


def test_generic_calls_generic_free_fn_requires_binding():
    with pytest.raises(TypeError) as exc_one:
        one_type_arg_sync()
    assert "could not infer a type" in str(exc_one.value)
    assert "one_type_arg" in str(exc_one.value)
    with pytest.raises(TypeError) as exc_two:
        two_type_args_sync()
    assert "could not infer a type" in str(exc_two.value)


def test_generic_calls_subscript_wrong_arity_raises():
    with pytest.raises(TypeError) as exc:
        two_type_args_sync[int]()
    assert str(exc.value) == "expected 2 type argument(s) for ['A', 'B'], got 1"


def test_generic_calls_consume_int_wrapper_baseline():
    assert consume_int_wrapper_sync(GenericBox[int](value=9)) == 9


def test_generic_calls_genericbox_get_explicit():
    b = GenericBox[int](value=5)
    assert b.get_sync() == "int"


def test_generic_calls_genericbox_pair_with_explicit():
    b = GenericBox[int](value=5)
    assert b.pair_with_sync[str]("hello world") == "int | string"


def test_generic_calls_genericbox_new_static_explicit():
    box = GenericBox.new_sync[int](value=5)
    assert isinstance(box, GenericBox)
    assert box.value == 5


def test_generic_calls_generic_static_infers_binding():
    box = GenericBox.new_sync(value=5)
    assert isinstance(box, GenericBox)
    assert box.value == 5


def test_generic_calls_named_static_distinct_typevar_names():
    assert NamedStatic.make_sync[int, str](1, "x") == "int | string"


def test_generic_calls_instance_method_unparameterized_receiver_raises():
    with pytest.raises(TypeError) as exc:
        GenericBox(value=5).pair_with_sync[str]("x")
    assert str(exc.value) == (
        "_types= on a generic method requires a receiver that carries its "
        "class type args (a reference, or a parameterized Pydantic instance)"
    )


def test_generic_calls_extract_explicit():
    pair = GenericPair[GenericPair[int, str], GenericPair[bool, float]](
        first=GenericPair[int, str](first=1, second="a"),
        second=GenericPair[bool, float](first=True, second=1.5),
    )
    assert extract_sync[int, str, bool, float](pair) == ("int | string | bool | float")


def test_generic_calls_parse_as_explicit():
    pair = parse_as_sync[StringIntPair]('{"my_string": "x", "my_int": 3}')
    assert pair == StringIntPair(my_string="x", my_int=3)
    assert parse_as_sync[int]("42") == 42


def test_generic_calls_second_of_explicit():
    assert second_of_sync[str](GenericPair[int, str](first=1, second="hi")) == "hi"
    pair = StringIntPair(my_string="z", my_int=9)
    p = GenericPair[int, StringIntPair](first=0, second=pair)
    assert second_of_sync[StringIntPair](p) == pair


def test_generic_calls_list_head_explicit():
    linked_list = GenericRecursive[int](
        value=7, next=GenericRecursive[int](value=8, next=None)
    )
    assert list_head_sync[int](linked_list) == 7


def test_generic_calls_choose_explicit():
    assert choose_sync[int](1, 2) == 1
    assert choose_sync[str]("a", "b") == "a"


def test_generic_calls_read_items_explicit():
    container = ContainerShapes[int](
        item=1,
        items=[1, 2, 3],
        by_key={"k": 4},
        maybe=None,
        mixed=None,
    )
    assert read_items_sync[int](container) == [1, 2, 3]


def test_generic_calls_wrap_explicit():
    w = wrap_sync[int](5)
    assert isinstance(w, GenericBox)
    assert w.value == 5


def _type_args(obj):
    return type(obj).__pydantic_generic_metadata__["args"]


def test_generic_calls_make_int_box_reified():
    box = make_int_box_sync()
    assert isinstance(box, GenericBox)
    assert _type_args(box) == (int,)
    assert box.value == 7


def test_generic_calls_make_int_container_reified():
    c = make_int_container_sync()
    assert isinstance(c, ContainerShapes)
    assert _type_args(c) == (int,)
    assert c.item == 1
    assert c.items == [1, 2, 3]
    assert c.by_key == {"k": 4}
    assert c.maybe is None
    assert c.mixed == 5


def test_generic_calls_make_nested_box_reified():
    outer = make_nested_box_sync()
    assert isinstance(outer, GenericBox)
    assert _type_args(outer) == (GenericBox[int],)
    assert isinstance(outer.value, GenericBox)
    assert _type_args(outer.value) == (int,)
    assert outer.value.value == 9


def test_generic_calls_make_int_str_bool_triple_reified():
    t = make_int_str_bool_triple_sync()
    assert isinstance(t, GenericTriple)
    assert _type_args(t) == (int, str, bool)
    assert t.first == 1
    assert t.second == ["a", "b"]
    assert t.third == {"k": True}
