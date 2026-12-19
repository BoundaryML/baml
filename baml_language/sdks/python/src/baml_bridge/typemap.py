
from __future__ import annotations
import importlib
from dataclasses import dataclass
from typing import Any, Dict, Optional, Protocol, Tuple, Type

from .errors import BamlError

_LazyEntry = Tuple[str, str]

_STDLIB_REVERSE_OVERRIDES: Dict[Tuple[str, str], str] = {
    ("baml_bridge.baml_py", "BamlImage"): "baml.media.Image",
    ("baml_bridge.baml_py", "BamlAudio"): "baml.media.Audio",
    ("baml_bridge.baml_py", "BamlVideo"): "baml.media.Video",
    ("baml_bridge.baml_py", "BamlPdf"): "baml.media.Pdf",
    ("baml_bridge._stream", "BamlStream"): "ai.stream.Stream",
    ("baml_bridge._function_spec", "BamlFunctionSpec"): "ai.FunctionSpec",
}


@dataclass(frozen=True)
class BamlClassInstance:

    class_name: str
    fields: Dict[str, Any]

    def __repr__(self) -> str:
        fields = ", ".join(f"{name}={value!r}" for name, value in self.fields.items())
        return f"{self.class_name}({fields})"


class TypeLookup(Protocol):

    def get_class(self, fqn: str) -> Optional[Type]: ...

    def get_enum(self, fqn: str) -> Optional[Type]: ...

    def get_type_alias(self, fqn: str) -> Optional[object]: ...


class BamlTypeMap:
    __slots__ = (
        "_class_lazy",
        "_enum_lazy",
        "_alias_lazy",
        "_class_cache",
        "_enum_cache",
        "_alias_cache",
        "_reverse",
        "_descriptor",
    )

    def __init__(self) -> None:
        self._class_lazy: Dict[str, _LazyEntry] = {}
        self._enum_lazy: Dict[str, _LazyEntry] = {}
        self._alias_lazy: Dict[str, _LazyEntry] = {}
        self._class_cache: Dict[str, Type] = {}
        self._enum_cache: Dict[str, Type] = {}
        self._alias_cache: Dict[str, object] = {}
        self._reverse: Dict[Tuple[str, str], str] = dict(_STDLIB_REVERSE_OVERRIDES)
        self._descriptor: Optional[bytes] = None

    @classmethod
    def from_lazy_entries(
        cls,
        classes: Dict[str, _LazyEntry],
        enums: Dict[str, _LazyEntry],
        type_aliases: Dict[str, _LazyEntry],
        descriptor: Optional[bytes] = None,
    ) -> "BamlTypeMap":
        m = cls()
        m._class_lazy = dict(classes)
        m._enum_lazy = dict(enums)
        m._alias_lazy = dict(type_aliases)
        m._descriptor = descriptor
        for fqn, (mp, attr) in classes.items():
            m._reverse.setdefault((mp, attr), fqn)
        for fqn, (mp, attr) in enums.items():
            m._reverse.setdefault((mp, attr), fqn)
        return m

    @property
    def descriptor(self) -> Optional[bytes]:
        return self._descriptor

    def get_class(self, fqn: str) -> Type:
        cached = self._class_cache.get(fqn)
        if cached is not None:
            return cached
        entry = self._class_lazy.get(fqn)
        if entry is None:
            raise BamlError(
                f"Unknown class FQN {fqn!r}; codegen did not emit a "
                "typemap entry (or codegen drift left it stale)"
            )
        module_path, attr = entry
        try:
            module = importlib.import_module(module_path)
            cls = getattr(module, attr)
        except (ImportError, AttributeError) as exc:
            raise BamlError(
                f"Could not resolve {fqn!r} → {module_path}.{attr}: {exc}"
            ) from exc
        self._class_cache[fqn] = cls
        return cls

    def get_enum(self, fqn: str) -> Type:
        cached = self._enum_cache.get(fqn)
        if cached is not None:
            return cached
        entry = self._enum_lazy.get(fqn)
        if entry is None:
            raise BamlError(f"Unknown enum FQN {fqn!r}")
        module_path, attr = entry
        try:
            module = importlib.import_module(module_path)
            cls = getattr(module, attr)
        except (ImportError, AttributeError) as exc:
            raise BamlError(
                f"Could not resolve enum {fqn!r} → {module_path}.{attr}: {exc}"
            ) from exc
        self._enum_cache[fqn] = cls
        return cls

    def get_type_alias(self, fqn: str) -> object:
        cached = self._alias_cache.get(fqn)
        if cached is not None:
            return cached
        entry = self._alias_lazy.get(fqn)
        if entry is None:
            raise BamlError(f"Unknown type alias FQN {fqn!r}")
        module_path, attr = entry
        try:
            module = importlib.import_module(module_path)
            alias = getattr(module, attr)
        except (ImportError, AttributeError) as exc:
            raise BamlError(
                f"Could not resolve alias {fqn!r} → {module_path}.{attr}: {exc}"
            ) from exc
        self._alias_cache[fqn] = alias
        return alias

    def where_generated(self) -> "_GeneratedTypes":
        return _GeneratedTypes(self)

    def py_type_to_baml_type(self, cls: type) -> str:
        for c in cls.__mro__:
            fqn = self._reverse.get((c.__module__, c.__qualname__))
            if fqn is not None:
                return fqn
        return ""

    def warm(self) -> None:
        for fqn in list(self._class_lazy):
            self.get_class(fqn)
        for fqn in list(self._enum_lazy):
            self.get_enum(fqn)
        for fqn in list(self._alias_lazy):
            self.get_type_alias(fqn)

    def capture_type(self, cls: type):
        mro = type.__dict__["__mro__"].__get__(cls)
        for base in mro:
            attributes = type.__dict__["__dict__"].__get__(base)
            module = attributes.get("__module__")
            if type(module) is not str:
                continue
            name = type.__dict__["__qualname__"].__get__(base)
            fqn = self._reverse.get((module, name))
            if fqn in self._class_lazy and self.get_class(fqn) is base:
                return fqn, False, base
            if fqn in self._enum_lazy and self.get_enum(fqn) is base:
                return fqn, True, base
        return None


class _GeneratedTypes:

    __slots__ = ("_type_map",)

    def __init__(self, type_map: BamlTypeMap) -> None:
        self._type_map = type_map

    def get_class(self, fqn: str) -> Optional[Type]:
        type_map = self._type_map
        if fqn not in type_map._class_cache and fqn not in type_map._class_lazy:
            return None
        return type_map.get_class(fqn)

    def get_enum(self, fqn: str) -> Optional[Type]:
        type_map = self._type_map
        if fqn not in type_map._enum_cache and fqn not in type_map._enum_lazy:
            return None
        return type_map.get_enum(fqn)

    def get_type_alias(self, fqn: str) -> Optional[object]:
        type_map = self._type_map
        if fqn not in type_map._alias_cache and fqn not in type_map._alias_lazy:
            return None
        return type_map.get_type_alias(fqn)


_TYPE_MAP = BamlTypeMap()


def set_type_map(m: BamlTypeMap) -> None:
    from .baml_py import register_program_descriptor

    global _TYPE_MAP
    _TYPE_MAP = m
    register_program_descriptor(m.descriptor)


def get_type_map() -> BamlTypeMap:
    return _TYPE_MAP
