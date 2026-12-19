
from __future__ import annotations

import sys
import typing
from pathlib import Path
from typing import Generic, List, TypeVar

import pydantic

import pytest

from baml_bridge.baml_py import _encode_inbound
from baml_bridge.proto import (  # noqa: E402
    _ty_to_python_type,
    _parameterize_tys,
    python_type_to_wire_ty,
)
from baml_bridge.typemap import BamlTypeMap, get_type_map, set_type_map
from baml_bridge.cffi.v1 import baml_inbound_pb2, baml_outbound_pb2, baml_type_pb2


def _set_primitive(kind):
    def setter(ty):
        ty.primitive.kind = kind
    return setter


SIM_ROOT = Path(__file__).parent / "sim"
if str(SIM_ROOT) not in sys.path:
    sys.path.insert(0, str(SIM_ROOT))

T = TypeVar("T")


class Box(pydantic.BaseModel, Generic[T]):
    model_config = pydantic.ConfigDict(extra="forbid")
    item: T


class Crate(pydantic.BaseModel, Generic[T]):
    model_config = pydantic.ConfigDict(extra="forbid")
    contents: List[T]


class Plain(pydantic.BaseModel):
    a: int


_FQN_BY_NAME = {
    "Box": "user.lorem.Box",
    "Crate": "user.lorem.Crate",
    "Plain": "user.lorem.Plain",
}


def _fresh_typemap_with(*classes: type) -> BamlTypeMap:
    return BamlTypeMap.from_lazy_entries(
        classes={
            _FQN_BY_NAME[cls.__name__]: (cls.__module__, cls.__name__)
            for cls in classes
        },
        enums={},
        type_aliases={},
    )


def _encode_with_typemap(value, *classes: type) -> baml_inbound_pb2.InboundValue:
    saved = get_type_map()
    set_type_map(_fresh_typemap_with(*classes))
    try:
        return baml_inbound_pb2.InboundValue.FromString(_encode_inbound(value, "x"))
    finally:
        set_type_map(saved)


def test_inbound_class_value_carries_base_fqn():
    inbound = _encode_with_typemap(Box[int](item=5), Box)
    assert inbound.WhichOneof("value") == "class_value"
    assert inbound.value_type.class_ty.name == "user.lorem.Box"
    cv = inbound.class_value
    assert len(cv.fields) == 1
    assert cv.fields[0].string_key == "item"
    assert cv.fields[0].value.int_value == 5


def test_baml_ty_int_returns_int():
    ty = baml_type_pb2.BamlTy()
    ty.primitive.kind = baml_type_pb2.BAML_TY_PRIMITIVE_INT
    assert _ty_to_python_type(ty, BamlTypeMap()) is int


def test_baml_ty_string_returns_str():
    ty = baml_type_pb2.BamlTy()
    ty.primitive.kind = baml_type_pb2.BAML_TY_PRIMITIVE_STRING
    assert _ty_to_python_type(ty, BamlTypeMap()) is str


def test_baml_ty_list_int_returns_typing_list_int():
    ty = baml_type_pb2.BamlTy()
    ty.list.item.primitive.kind = baml_type_pb2.BAML_TY_PRIMITIVE_INT
    result = _ty_to_python_type(ty, BamlTypeMap())
    assert typing.get_args(result) == (int,)


def test_baml_ty_optional_string_returns_optional_str():
    ty = baml_type_pb2.BamlTy()
    ty.optional.inner.primitive.kind = baml_type_pb2.BAML_TY_PRIMITIVE_STRING
    result = _ty_to_python_type(ty, BamlTypeMap())
    args = set(typing.get_args(result))
    assert str in args
    assert type(None) in args


def test_baml_ty_unknown_returns_typing_any():
    ty = baml_type_pb2.BamlTy()
    ty.unknown.SetInParent()
    assert _ty_to_python_type(ty, BamlTypeMap()) is typing.Any


def test_baml_ty_union_preserves_members():
    ty = baml_type_pb2.BamlTy()
    ty.union.options.add().primitive.kind = baml_type_pb2.BAML_TY_PRIMITIVE_INT
    ty.union.options.add().primitive.kind = baml_type_pb2.BAML_TY_PRIMITIVE_STRING
    result = _ty_to_python_type(ty, BamlTypeMap())
    assert typing.get_origin(result) is typing.Union
    assert set(typing.get_args(result)) == {int, str}


def test_baml_ty_union_single_member_unwraps():
    ty = baml_type_pb2.BamlTy()
    ty.union.options.add().primitive.kind = baml_type_pb2.BAML_TY_PRIMITIVE_INT
    assert _ty_to_python_type(ty, BamlTypeMap()) is int


def test_baml_ty_union_with_unknown_member_keeps_any_arm():
    ty = baml_type_pb2.BamlTy()
    ty.union.options.add().primitive.kind = baml_type_pb2.BAML_TY_PRIMITIVE_INT
    ty.union.options.add().unknown.SetInParent()
    result = _ty_to_python_type(ty, BamlTypeMap())
    assert typing.get_origin(result) is typing.Union
    assert set(typing.get_args(result)) == {int, typing.Any}


def test_generic_over_union_round_trips():
    py_type = Box[typing.Union[int, str]]
    tm = _fresh_typemap_with(Box)
    saved = get_type_map()
    set_type_map(tm)
    try:
        wire = python_type_to_wire_ty(py_type)
    finally:
        set_type_map(saved)

    assert wire.WhichOneof("ty") == "class_ty"
    assert wire.class_ty.name == "user.lorem.Box"
    assert len(wire.class_ty.type_args) == 1
    union_arg = wire.class_ty.type_args[0]
    assert union_arg.WhichOneof("ty") == "union"
    member_kinds = {opt.primitive.kind for opt in union_arg.union.options}
    assert member_kinds == {
        baml_type_pb2.BAML_TY_PRIMITIVE_INT,
        baml_type_pb2.BAML_TY_PRIMITIVE_STRING,
    }

    decoded = _ty_to_python_type(wire, tm)
    assert decoded is Box[typing.Union[int, str]]
    meta = decoded.__pydantic_generic_metadata__
    assert meta["origin"] is Box
    assert len(meta["args"]) == 1
    union_member = meta["args"][0]
    assert typing.get_origin(union_member) is typing.Union
    assert set(typing.get_args(union_member)) == {int, str}


def _wire_ty(ty_setter):
    ty = baml_type_pb2.BamlTy()
    ty_setter(ty)
    return ty


def test_parameterize_no_args_returns_base():
    assert _parameterize_tys(Box, [], BamlTypeMap()) is Box


def test_parameterize_single_arg_int():
    args = [_wire_ty(_set_primitive(baml_type_pb2.BAML_TY_PRIMITIVE_INT))]
    result = _parameterize_tys(Box, args, BamlTypeMap())
    assert result is Box[int]


def test_parameterize_falls_back_for_non_generic_class():
    args = [_wire_ty(_set_primitive(baml_type_pb2.BAML_TY_PRIMITIVE_INT))]
    assert _parameterize_tys(Plain, args, BamlTypeMap()) is Plain


def test_parameterize_applies_to_generic_type_alias():
    StringList = List[T]  # type: ignore[reportGeneralTypeIssues]  # TypeVar in function body — valid at runtime
    args = [_wire_ty(_set_primitive(baml_type_pb2.BAML_TY_PRIMITIVE_INT))]
    assert _parameterize_tys(StringList, args, BamlTypeMap()) == List[int]


def test_parameterize_falls_back_for_fully_bound_alias():
    Concrete = List[int]
    args = [_wire_ty(_set_primitive(baml_type_pb2.BAML_TY_PRIMITIVE_STRING))]
    assert _parameterize_tys(Concrete, args, BamlTypeMap()) is Concrete


def _build_class_value(fqn: str, fields: list, type_args: list):
    cv = baml_outbound_pb2.BamlValueClass()
    cv.name = fqn
    for ty in type_args:
        cv.type_args.add().CopyFrom(ty)
    for k, v in fields:
        entry = cv.fields.add()
        entry.key = k
        if isinstance(v, bool):
            entry.value.bool_value = v
        elif isinstance(v, int):
            entry.value.int_value = v
        else:
            raise NotImplementedError(f"unsupported test field value: {v!r}")
    return cv


def test_decode_class_parameterizes_with_generic_args():
    from baml_bridge import proto as proto_mod

    tm = _fresh_typemap_with(Box)

    args = [_wire_ty(_set_primitive(baml_type_pb2.BAML_TY_PRIMITIVE_INT))]
    cv = _build_class_value("user.lorem.Box", [("item", 5)], args)
    result = proto_mod._decode_class(cv, tm)

    assert isinstance(result, Box)
    assert result.item == 5
    meta = type(result).__pydantic_generic_metadata__
    assert meta["origin"] is Box
    assert meta["args"] == (int,)


def test_decode_class_graceful_degradation_when_args_empty():
    from baml_bridge import proto as proto_mod

    tm = _fresh_typemap_with(Box)

    cv = _build_class_value("user.lorem.Box", [("item", 5)], [])
    result = proto_mod._decode_class(cv, tm)
    assert isinstance(result, Box)
    assert result.item == 5


def test_decode_class_nested_generic():
    from baml_bridge import proto as proto_mod

    tm = _fresh_typemap_with(Box, Crate)

    box_args = [_wire_ty(_set_primitive(baml_type_pb2.BAML_TY_PRIMITIVE_INT))]
    box_a = _build_class_value("user.lorem.Box", [("item", 5)], box_args)
    box_b = _build_class_value("user.lorem.Box", [("item", 6)], box_args)

    def set_outer_arg(ty):
        ty.class_ty.name = "user.lorem.Box"
        inner = ty.class_ty.type_args.add()
        inner.primitive.kind = baml_type_pb2.BAML_TY_PRIMITIVE_INT

    crate_cv = _build_class_value("user.lorem.Crate", [], [_wire_ty(set_outer_arg)])
    contents_field = crate_cv.fields.add()
    contents_field.key = "contents"
    for box_cv in (box_a, box_b):
        contents_field.value.list_value.items.add().class_value.CopyFrom(box_cv)

    result = proto_mod._decode_class(crate_cv, tm)
    assert isinstance(result, Crate)
    assert len(result.contents) == 2
    for item in result.contents:
        assert isinstance(item, Box)
    assert [b.item for b in result.contents] == [5, 6]


from baml_bridge import _resolve_types_kwarg  # noqa: E402


def test_generic_instance_carries_sparse_value_type():
    inbound = _encode_with_typemap(Box[int](item=5), Box)
    assert inbound.HasField("value_type")
    assert len(inbound.value_type.class_ty.type_args) == 1
    assert inbound.value_type.class_ty.type_args[0].primitive.kind == baml_type_pb2.BAML_TY_PRIMITIVE_INT


def test_unbound_generic_instance_carries_nominal_sparse_value_type():
    inbound = _encode_with_typemap(Box(item=5), Box)
    assert inbound.WhichOneof("value") == "class_value"
    assert inbound.HasField("value_type")
    assert inbound.value_type.class_ty.name == "user.lorem.Box"
    assert len(inbound.value_type.class_ty.type_args) == 0


def test_non_generic_instance_value_type_has_no_type_args():
    inbound = _encode_with_typemap(Plain(a=1), Plain)
    assert inbound.HasField("value_type")
    assert inbound.value_type.class_ty.name == "user.lorem.Plain"
    assert len(inbound.value_type.class_ty.type_args) == 0


def test_resolve_types_accepts_only_a_dict_for_generic():
    with pytest.raises(TypeError, match="must be a dict"):
        _resolve_types_kwarg(int, ["T"])
    with pytest.raises(TypeError, match="must be a dict"):
        _resolve_types_kwarg((int, str), ["A", "B"])


def test_resolve_types_leaves_unnamed_params_for_the_engine_to_infer():
    assert _resolve_types_kwarg(None, ["T"]) == [None]
    assert _resolve_types_kwarg({"A": int}, ["A", "B"]) == [int, None]


def test_resolve_types_rejects_unknown_keys():
    with pytest.raises(TypeError, match=r"unknown type parameter\(s\) \['Z'\]"):
        _resolve_types_kwarg({"A": int, "Z": str}, ["A"])


def test_resolve_types_dict_maps_by_name_in_declaration_order():
    assert _resolve_types_kwarg({"B": str, "A": int}, ["A", "B"]) == [int, str]


def test_resolve_types_empty_params_rejects_types_kwarg():
    assert _resolve_types_kwarg(None, []) == []
    with pytest.raises(TypeError):
        _resolve_types_kwarg({"T": int}, [])


from baml_bridge import _GenericCallable  # noqa: E402


def test_generic_callable_subscript_desugars_to_types_dict():
    captured = {}

    def fake_call(*args, **kwargs):
        captured["args"] = args
        captured["kwargs"] = kwargs
        return "ok"

    fn = _GenericCallable(fake_call, ["A", "B"])
    assert fn[int, str]() == "ok"
    assert captured["kwargs"]["_types"] == {"A": int, "B": str}

    one = _GenericCallable(fake_call, ["T"])
    one[bool]()
    assert captured["kwargs"]["_types"] == {"T": bool}


def test_generic_callable_subscript_arity_mismatch_raises():
    fn = _GenericCallable(lambda **k: None, ["A", "B"])
    import pytest

    with pytest.raises(TypeError):
        fn[int]()


def test_generic_callable_explicit_types_still_works():
    captured = {}

    def fake_call(**kwargs):
        captured.update(kwargs)

    fn = _GenericCallable(fake_call, ["T"])
    fn(_types={"T": int})
    assert captured["_types"] == {"T": int}
