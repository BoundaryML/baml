from __future__ import annotations

import pytest

from baml_bridge import BamlError
from baml_bridge.typemap import BamlTypeMap


def test_from_lazy_entries_resolves_class_via_importlib():
    tm = BamlTypeMap.from_lazy_entries(
        classes={"std.collections.OrderedDict": ("collections", "OrderedDict")},
        enums={},
        type_aliases={},
    )
    import collections
    cls = tm.get_class("std.collections.OrderedDict")
    assert cls is collections.OrderedDict
    assert tm.get_class("std.collections.OrderedDict") is collections.OrderedDict


def test_get_class_unknown_fqn_raises():
    tm = BamlTypeMap()
    with pytest.raises(BamlError, match="Unknown class FQN"):
        tm.get_class("user.lorem.Nope")


def test_get_enum_unknown_fqn_raises():
    tm = BamlTypeMap()
    with pytest.raises(BamlError, match="Unknown enum FQN"):
        tm.get_enum("user.lorem.Nope")


def test_get_type_alias_unknown_fqn_raises():
    tm = BamlTypeMap()
    with pytest.raises(BamlError, match="Unknown type alias FQN"):
        tm.get_type_alias("user.lorem.Nope")


def test_get_class_unresolvable_module_raises():
    tm = BamlTypeMap.from_lazy_entries(
        classes={"user.lorem.Mystery": ("nonexistent.package", "Mystery")},
        enums={},
        type_aliases={},
    )
    with pytest.raises(BamlError, match="nonexistent.package.Mystery"):
        tm.get_class("user.lorem.Mystery")


def test_py_type_to_baml_type_walks_mro():
    import collections
    tm = BamlTypeMap.from_lazy_entries(
        classes={"std.collections.OrderedDict": ("collections", "OrderedDict")},
        enums={},
        type_aliases={},
    )

    class MyOrderedDict(collections.OrderedDict):
        pass

    assert tm.py_type_to_baml_type(MyOrderedDict) == "std.collections.OrderedDict"


def test_py_type_to_baml_type_returns_empty_for_unknown():
    tm = BamlTypeMap()

    class Unrelated:
        pass

    assert tm.py_type_to_baml_type(Unrelated) == ""


def test_stdlib_reverse_overrides_seeded():
    from baml_bridge.baml_py import BamlImage, BamlAudio, BamlVideo, BamlPdf
    from baml_bridge import BamlStream

    tm = BamlTypeMap()
    assert tm.py_type_to_baml_type(BamlImage) == "baml.media.Image"
    assert tm.py_type_to_baml_type(BamlAudio) == "baml.media.Audio"
    assert tm.py_type_to_baml_type(BamlVideo) == "baml.media.Video"
    assert tm.py_type_to_baml_type(BamlPdf) == "baml.media.Pdf"
    assert tm.py_type_to_baml_type(BamlStream) == "ai.stream.Stream"
