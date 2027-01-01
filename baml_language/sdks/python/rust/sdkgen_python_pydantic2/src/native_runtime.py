# pyright: reportOptionalCall=false, reportArgumentType=false, reportOptionalMemberAccess=false, reportAttributeAccessIssue=false, reportRedeclaration=false, reportGeneralTypeIssues=false, reportOptionalSubscript=false, reportCallIssue=false, reportIndexIssue=false, reportReturnType=false, reportAssignmentType=false, reportOperatorIssue=false, reportOptionalIterable=false, reportPossiblyUnboundVariable=false, reportFunctionMemberAccess=false
# Untyped by design (tables bound when the library loads); the rules above
# would only flag that, under the SDK tests' pyright settings.
"""Runtime of a BAML SDK generated with `backend = "native"`.

The SDK calls a BAML program compiled to a shared library (`baml pack --native
--shared`) through its `baml_lib_*` C functions, with `ctypes` (standard
library only). Arguments and results cross as bytes in the library's format
(`bex2_boundary/README.md`); `_baml_codecs.py`, generated next to this file,
holds one encoder and one decoder per type. This file is the same for every
program: it loads the library, runs calls, pumps the library's events into
asyncio, maps call statuses to exceptions, and reads the self-describing form.

It also defines, under the names the generated tree imports, what the
bridge runtime (`baml_bridge`) provides to SDKs of the default back end:
`BamlError`, `BamlPanic`, `UNSET`, and placeholders for handle types (files,
streams, media...) that the native library cannot carry yet.
"""

from __future__ import annotations

import asyncio
import atexit
import base64 as _base64
import collections
import contextvars
import ctypes
import enum
import functools
import inspect
import json
import logging
import os
import queue
import re
import select
import signal
import struct
import sys
import threading
import time
import traceback
import types
import typing
import weakref
from collections.abc import Mapping

# ----------------------------------------------------------------------------
# Names the generated tree imports
# ----------------------------------------------------------------------------

try:
    from typing import TypeAliasType as TypeAliasType
except ImportError:
    try:
        from typing_extensions import TypeAliasType as TypeAliasType
    except ImportError:

        class TypeAliasType:
            __slots__ = ("__name__", "__value__")

            def __init__(self, name, value):
                self.__name__ = name
                self.__value__ = value

            def __repr__(self) -> str:
                return self.__name__


try:
    from typing_extensions import Sentinel as _Sentinel

    UNSET = _Sentinel("UNSET")
except ImportError:  # typing_extensions < 4.14 or not installed

    class _Unset:
        __slots__ = ()

        def __repr__(self) -> str:
            return "UNSET"

        def __bool__(self) -> bool:
            return False

    UNSET = _Unset()


def _format_message(class_name, value) -> str:
    if class_name is None and isinstance(value, str):
        return value
    name = class_name or type(value).__name__
    return f"{name}: {value!r}"


class BamlError(Exception):
    """A BAML function threw a value. `.value` is the thrown value (an
    instance of the generated class when the SDK has one), `.class_name` its
    BAML name. The native library reports no BAML stack, so `.baml_trace` is
    empty."""

    def __init__(self, value, baml_trace=None, class_name=None):
        self._value = value
        self._baml_trace = list(baml_trace) if baml_trace else []
        self._class_name = class_name
        super().__init__(_format_message(class_name, value))

    @property
    def value(self):
        return self._value

    @property
    def baml_trace(self):
        return self._baml_trace

    @property
    def class_name(self):
        return self._class_name


class BamlPanic(BaseException):
    """A BAML function panicked (division by zero, `baml.sys.panic`, ...).
    A `BaseException`, like `asyncio.CancelledError`, so `except Exception`
    does not swallow it."""

    def __init__(self, value, baml_trace=None, class_name=None):
        self._value = value
        self._baml_trace = list(baml_trace) if baml_trace else []
        self._class_name = class_name
        super().__init__(_format_message(class_name, value))

    @property
    def value(self):
        return self._value

    @property
    def baml_trace(self):
        return self._baml_trace

    @property
    def class_name(self):
        return self._class_name


class BamlCancelledError(BamlPanic):
    """The call was cancelled. Sync calls raise it; async calls raise
    `asyncio.CancelledError`."""


class BamlTimeoutError(BamlCancelledError):
    """The call ran past its `timeout_ms`."""


def cancellation_reason(exc):
    """Why a cancelled or timed-out async BAML call ended: the
    `BamlCancelledError` (a `BamlTimeoutError` for a timeout) the SDK puts
    on the `asyncio.CancelledError` it raises, as its `reason`, as today's
    back end does. On Python 3.11 and later that `CancelledError` reaches
    the awaiter; on 3.10 a Task that ends cancelled hands the awaiter a new
    one, with the SDK's in `__context__`. This looks in both places, so
    `cancellation_reason(e)` works on every supported version. None when
    the exception carries no reason (a cancellation that did not come from
    the call)."""
    seen = set()
    while exc is not None and id(exc) not in seen:
        seen.add(id(exc))
        reason = getattr(exc, "reason", None)
        if isinstance(reason, BamlCancelledError):
            return reason
        exc = exc.__context__ if exc.__context__ is not None else exc.__cause__
    return None


class BamlRefusedError(BamlError, TypeError):
    """The library did not run the call (an argument it could not read, too
    many calls in flight, a function that waits on a platform that cannot
    switch tasks, ...), or could not copy the result back. `.value` is the
    library's message. Also a `TypeError`: most refusals are arguments the
    library rejects, which the default back end reports as `TypeError`."""


class ReleasedHandleError(BamlError):
    """Raised when an operation is attempted on a released or stale BAML handle."""


class TypeMismatchError(BamlError, TypeError):
    """Raised when a handle operation receives a value or handle of the wrong type."""


class FieldNotFoundError(BamlError, AttributeError):
    """Raised when a field lookup targets a field that does not exist."""


class NativeUnavailableError(NotImplementedError):
    """This part of the SDK does not exist on the native back end yet: an LLM
    function, a stream, a method, a handle type, or a function the library
    was built without."""


def _unavailable(what: str):
    raise NativeUnavailableError(f"{what} is not available on the native back end")


class _PlaceholderType(type):
    # `Any`: with no annotation pyright infers `None`, and `X.of(...)` on a
    # placeholder becomes an error the bridge package does not have.
    def __getattr__(cls, name) -> typing.Any:
        if name.startswith("__"):
            raise AttributeError(name)
        _unavailable(f"{cls.__name__}.{name}")


class _Placeholder(metaclass=_PlaceholderType):
    """Base of the handle classes (files, sockets, streams, media, ...) the
    native library cannot carry yet. Subclassing works, so the generated
    classes import; building one or using its methods raises."""

    def __init__(self, *args, **kwargs):
        _unavailable(type(self).__name__)

    def __class_getitem__(cls, item):
        return cls


class BamlPyHandle(_Placeholder):
    pass


class BamlOpaque(_Placeholder):
    """A value the library holds for the host (a file, a socket, a cancel
    token, a capability of the runtime): the host keeps a handle to it and
    passes it back, and never reads into it. Only the library makes one;
    the handle is released when the object is collected, or earlier with
    `release(obj)` from this module (a method name here could clash with
    the class's own BAML methods, such as `File.close`)."""

    def __repr__(self):
        return f"<{type(self).__name__}>"

    # Equal to another reference to the same object of the library (the
    # same load and handle id), whichever call returned it.
    def __eq__(self, other):
        a, b = handle_ref(self), handle_ref(other)
        if a is None or b is None:
            return self is other
        return a == b

    def __hash__(self):
        ref = handle_ref(self)
        return hash(ref) if ref is not None else id(self)


class BamlStream(_Placeholder):
    pass


class BamlFunctionSpec(_Placeholder):
    pass


def _media_mime_for(source: str, fallback: str) -> str:
    path = source
    if "://" in source:
        q = path.find("?")
        if q >= 0:
            path = path[:q]
        f = path.find("#")
        if f >= 0:
            path = path[:f]
    dot = path.rfind(".")
    ext = path[dot + 1 :] if dot >= 0 else ""
    if "/" in ext or "\\" in ext:
        return fallback
    audio = fallback.startswith("audio/")
    ext = ext.lower()
    if ext in ("jpg", "jpeg"):
        return "image/jpeg"
    if ext == "png":
        return "image/png"
    if ext == "webp":
        return "image/webp"
    if ext == "gif":
        return "image/gif"
    if ext == "svg":
        return "image/svg+xml"
    if ext == "wav":
        return "audio/wav"
    if ext == "mp3":
        return "audio/mpeg"
    if ext == "flac":
        return "audio/flac"
    if ext == "ogg":
        return "audio/ogg"
    if ext == "webm":
        return "audio/webm" if audio else "video/webm"
    if ext == "mov":
        return "video/quicktime"
    if ext == "mp4":
        return "audio/mp4" if audio else "video/mp4"
    if ext == "avi":
        return "video/x-msvideo"
    if ext == "mkv":
        return "audio/x-matroska" if audio else "video/x-matroska"
    if ext == "pdf":
        return "application/pdf"
    return fallback


def _media_file_name(path: str) -> str | None:
    trimmed = path
    while len(trimmed) > 1 and trimmed.endswith(("/", "\\")):
        trimmed = trimmed[:-1]
    base = os.path.basename(trimmed)
    if base in ("", "/", ".."):
        return None
    return base


def _media_io_error(message: str) -> BamlError:
    import importlib

    pkg = __name__.rpartition(".")[0]
    try:
        io_cls = getattr(importlib.import_module(f"{pkg}.baml.errors"), "Io")
        return BamlError(io_cls(message=message))
    except Exception:
        return BamlError(message)


class _BamlMedia:
    _default_mime: str = "application/octet-stream"
    _default_url_mime: str | None = None
    _url: str | None
    _bytes: bytes | None
    _base64: str | None
    _mime_type: str | None
    _name: str | None

    def __init__(self, *args, **kwargs):
        raise TypeError(
            f"{type(self).__name__} cannot be constructed directly; use from_url, from_base64, from_bytes, or from_file"
        )

    @classmethod
    def _make(
        cls,
        *,
        url: str | None = None,
        raw_bytes: bytes | None = None,
        b64: str | None = None,
        mime_type: str | None = None,
        name: str | None = None,
    ):
        obj = object.__new__(cls)
        obj._url = url
        obj._bytes = raw_bytes
        obj._base64 = b64
        obj._mime_type = mime_type
        obj._name = name
        return obj

    @classmethod
    def from_url(cls, url: str, mime_type: str | None = None):
        return cls._make(
            url=url,
            mime_type=mime_type if mime_type is not None else cls._default_url_mime,
        )

    @classmethod
    def from_base64(cls, base64: str, mime_type: str | None = None):
        return cls._make(b64=base64, mime_type=mime_type)

    @classmethod
    def from_bytes(cls, data: bytes, mime_type: str | None = None):
        return cls._make(raw_bytes=bytes(data), mime_type=mime_type)

    @classmethod
    def from_file(cls, path: str, mime_type: str | None = None):
        try:
            with open(path, "rb") as fh:
                raw = fh.read()
        except OSError as exc:
            raise _media_io_error(str(exc)) from exc
        base = _media_file_name(path)
        inferred = (
            mime_type
            if mime_type is not None
            else _media_mime_for(base or "", cls._default_mime)
        )
        return cls._make(raw_bytes=raw, mime_type=inferred, name=base)

    @classmethod
    def from_file_content(
        cls, path: str, base64: str, mime_type: str | None = None
    ):
        base = _media_file_name(path)
        inferred = (
            mime_type
            if mime_type is not None
            else _media_mime_for(base or "", cls._default_mime)
        )
        return cls._make(b64=base64, mime_type=inferred, name=base)

    def url(self) -> str | None:
        return self._url

    def mime_type(self) -> str | None:
        return self._mime_type

    def name(self) -> str | None:
        return self._name

    def effective_mime_type(self) -> str:
        if self._mime_type is not None:
            return self._mime_type
        return _media_mime_for(self._url or self._name or "", self._default_mime)

    def bytes(self) -> bytes:
        if self._bytes is not None:
            return bytes(self._bytes)
        if self._base64 is not None:
            return _base64.b64decode(self._base64)
        raise ValueError("media holds no local bytes or base64 content")

    def base64(self) -> str:
        if self._base64 is not None:
            return self._base64
        if self._bytes is not None:
            return _base64.b64encode(self._bytes).decode("ascii")
        raise ValueError("media holds no local bytes or base64 content")

    def is_url(self) -> bool:
        return self._url is not None

    def is_base64(self) -> bool:
        return self._url is None and (self._base64 is not None or self._bytes is not None)

    def as_url(self) -> str | None:
        return self._url

    def as_base64(self) -> tuple[str, str | None] | None:
        if self._url is not None:
            return None
        if self._base64 is not None:
            return (self._base64, self._mime_type)
        if self._bytes is not None:
            return (_base64.b64encode(self._bytes).decode("ascii"), self._mime_type)
        return None

    def __eq__(self, other: object) -> bool:
        if type(other) is not type(self):
            return NotImplemented
        if self._mime_type != other._mime_type:
            return False
        if self._url is not None or other._url is not None:
            return self._url == other._url
        try:
            return self.bytes() == other.bytes()
        except Exception:
            return self._base64 == other._base64

    def __repr__(self) -> str:
        if self._url is not None:
            return f"{type(self).__name__}(url={self._url!r}, mime_type={self._mime_type!r})"
        return f"{type(self).__name__}(mime_type={self._mime_type!r}, name={self._name!r})"


class BamlImage(_BamlMedia):
    _default_mime = "image/png"


class BamlAudio(_BamlMedia):
    _default_mime = "audio/mpeg"


class BamlPdf(_BamlMedia):
    _default_mime = "application/pdf"
    _default_url_mime = "application/pdf"


class BamlVideo(_BamlMedia):
    _default_mime = "video/mp4"


_MEDIA_BY_QN = {
    "baml.media.Image": BamlImage,
    "baml.media.Audio": BamlAudio,
    "baml.media.Pdf": BamlPdf,
    "baml.media.Video": BamlVideo,
}
_MEDIA_QN_BY_CLS = {v: k for k, v in _MEDIA_BY_QN.items()}


class _BamlTuple(tuple):
    """A tuple decoded from BAML that retains its carried slot types."""

    _baml_carried_type: bytes

    def __new__(cls, items, carried_type: bytes):
        obj = super().__new__(cls, items)
        obj._baml_carried_type = carried_type
        return obj


class Type(_Placeholder):
    pass


class TraceUsageError(Exception):
    pass


# -- generic functions --------------------------------------------------------
#
# The library runs a generic function after `baml_lib_instantiate` with the
# call's type arguments (in `describe`'s type syntax): a derived function with
# the substituted signature, called like any other. Its arguments and result
# are encoded and decoded with codecs built once per instance from that
# description (`_codec`): the generated codec of every class the SDK has,
# small combinators for the shapes that exist only in the instance. Type
# arguments come, as on today's back end, from the subscript (`f[int](...)`),
# from a parametrized receiver (`GenericBox[int](...).get()`), and otherwise
# from the values.

_NOT_INSTANTIABLE = 9


_ALIAS_QN_BY_ID: dict[int, str] = {}
_property = property


def register_alias(alias, qn: str):
    """Registers a runtime recursive/named alias object so `ListRef[Alias]` /
    `MapRef[str, Alias]` can lower it to `{"kind": "alias", "qualified_name": qn}`."""
    _ALIAS_QN_BY_ID[id(alias)] = qn
    return alias


def _qn_of_class(st, cls):
    """The `describe` name of a generated class or enum (unparametrized)."""
    origin = typing.get_origin(cls)
    if origin is not None:
        cls = origin
    try:
        baml_qn = getattr(cls, "_baml_qn", None)
    except Exception:
        baml_qn = None
    if baml_qn is not None:
        return baml_qn
    qn = st.class_qn.get(cls)
    if qn is not None:
        return qn
    for name in st.codecs.NAMES:
        if st.host_type(name) is cls:
            return name
    return None


def _desc_of_pytype(st, t):
    """A Python runtime type annotation (as written in `ListRef[T]`,
    `MapRef[K, V]`, `TupleRef[T1, T2]`, or `f[...]`) as a `describe` type,
    or None when it has no BAML form."""
    import typing as _ty

    alias_qn = _ALIAS_QN_BY_ID.get(id(t))
    if alias_qn is not None:
        return {"kind": "alias", "qualified_name": alias_qn}
    if isinstance(t, TypeAliasType):
        tname = getattr(t, "__name__", None)
        if tname is not None:
            for a in st.describe.get("aliases", ()):
                aqn = a.get("qualified_name", "")
                if aqn == tname or aqn.endswith(f".{tname}"):
                    return {"kind": "alias", "qualified_name": aqn}

    if t is int:
        return {"kind": "int"}
    if t is float:
        return {"kind": "float"}
    if t is str:
        return {"kind": "string"}
    if t is bool:
        return {"kind": "bool"}
    if t is bytes:
        return {"kind": "bytes"}
    if t is type(None) or t is None:
        return {"kind": "null"}
    if t is list:
        return {"kind": "list", "of": {"kind": "unknown"}}
    if t is dict:
        return {"kind": "map", "key": {"kind": "string"}, "value": {"kind": "unknown"}}
    if t is _ty.Any or t is object:
        return {"kind": "unknown"}
    origin = _ty.get_origin(t)
    args = _ty.get_args(t)
    if origin is ListRef or origin in (list, _ty.List):
        if not args:
            return {"kind": "list", "of": {"kind": "unknown"}}
        if len(args) != 1:
            return None
        elem = _desc_of_pytype(st, args[0])
        return None if elem is None else {"kind": "list", "of": elem}
    if origin is MapRef or origin in (dict, _ty.Dict):
        if not args:
            return {"kind": "map", "key": {"kind": "string"}, "value": {"kind": "unknown"}}
        if len(args) != 2:
            return None
        kt = _desc_of_pytype(st, args[0])
        vt = _desc_of_pytype(st, args[1])
        return None if (kt is None or vt is None) else {"kind": "map", "key": kt, "value": vt}
    if origin is TupleRef or origin in (tuple, _ty.Tuple):
        items = []
        for a in args:
            if a == ():
                continue
            dt = _desc_of_pytype(st, a)
            if dt is None:
                return None
            items.append(dt)
        return {"kind": "tuple", "items": items}
    if origin is FutureRef:
        ok = _desc_of_pytype(st, args[0]) if args else {"kind": "unknown"}
        return None if ok is None else {"kind": "future", "of": ok, "throws": {"kind": "never"}}
    import collections.abc as _cabc
    if origin is _cabc.Callable:
        if len(args) == 2 and isinstance(args[0], list):
            params = []
            for a in args[0]:
                dt = _desc_of_pytype(st, a)
                if dt is None:
                    return None
                params.append(dt)
            ret = _desc_of_pytype(st, args[1])
            if ret is None:
                return None
            return {
                "kind": "function",
                "params": params,
                "returns": ret,
                "throws": {"kind": "never"},
            }
        return None
    if origin is _ty.Union or isinstance(t, types.UnionType):
        members = [a for a in args if a is not type(None) and a is not None]
        nullable = len(members) < len(args)
        if not members:
            return {"kind": "null"}
        conv = []
        for a in members:
            dt = _desc_of_pytype(st, a)
            if dt is None:
                return None
            conv.append(dt)
        core = conv[0] if len(conv) == 1 else {"kind": "union", "members": conv}
        return _normalize_desc_t({"kind": "optional", "of": core} if nullable else core)
    if origin is _ty.Literal:
        if len(args) == 1:
            return {"kind": "literal", "value": args[0]}
        return _normalize_desc_t({"kind": "union", "members": [{"kind": "literal", "value": a} for a in args]})
    if isinstance(origin, type) and issubclass(origin, BamlInterface):
        qn = _qn_of_class(st, origin)
        if qn is not None:
            entry = st.type_by_name.get(qn) if hasattr(st, "type_by_name") else None
            node = {"kind": "interface", "qualified_name": qn}
            if entry is not None:
                node["id"] = entry["id"]
            elif getattr(origin, "_baml_type_id", None) is not None:
                node["id"] = origin._baml_type_id
            if args:
                conv = [_desc_of_pytype(st, a) for a in args]
                if any(x is None for x in conv):
                    return None
                node["args"] = conv
            return node
    if isinstance(origin, type) and issubclass(origin, BamlRef):
        qn = _qn_of_class(st, origin)
        if qn is not None:
            entry = st.type_by_name.get(qn) if hasattr(st, "type_by_name") else None
            node = {"kind": "class", "qualified_name": qn}
            if entry is not None:
                node["id"] = entry["id"]
            elif origin._baml_type_id is not None:
                node["id"] = origin._baml_type_id
            if args:
                conv = [_desc_of_pytype(st, a) for a in args]
                if any(x is None for x in conv):
                    return None
                node["args"] = conv
            return node
    if isinstance(t, type) and issubclass(t, BamlInterface):
        qn = _qn_of_class(st, t)
        if qn is not None:
            entry = st.type_by_name.get(qn) if hasattr(st, "type_by_name") else None
            node = {"kind": "interface", "qualified_name": qn}
            if entry is not None:
                node["id"] = entry["id"]
            elif getattr(t, "_baml_type_id", None) is not None:
                node["id"] = t._baml_type_id
            return node
    if isinstance(t, type):
        qn = _qn_of_class(st, t)
        if qn is not None:
            entry = st.type_by_name.get(qn) if hasattr(st, "type_by_name") else None
            kind = (entry or {}).get("kind", "class")
            if kind == "interface":
                node = {"kind": "interface", "qualified_name": qn}
            else:
                node = {"kind": "enum" if kind == "enum" else "class", "qualified_name": qn}
            if entry is not None:
                node["id"] = entry["id"]
            elif getattr(t, "_baml_type_id", None) is not None:
                node["id"] = t._baml_type_id
            return node
    return None


class _NoBamlType(TypeError):
    """A value inference cannot type: an object with no BAML form."""


def _join(types):
    """The join of `describe` types a value position showed: one type, or a
    flat union of the distinct ones in order (None when there are none)."""
    out = []
    for t in types:
        for m in (t["members"] if t.get("kind") == "union" else [t]):
            if m not in out:
                out.append(m)
    if not out:
        return None
    nullable = {"kind": "null"} in out and len(out) > 1
    if nullable:
        out = [m for m in out if m != {"kind": "null"}]
    core = out[0] if len(out) == 1 else {"kind": "union", "members": out}
    return {"kind": "optional", "of": core} if nullable else core


def _desc_of_value(st, v):
    """The type a host value has, as a `describe` type (for inference), or
    None when the value says nothing (an empty container)."""
    if isinstance(v, (View, _InterfaceProxyMixin)):
        v = v._baml_target
    if isinstance(v, ListRef):
        elem_t = getattr(v, "_elem_t", None)
        if elem_t is not None:
            return {"kind": "list", "of": elem_t}
        el = _join([t for x in list(v) if (t := _desc_of_value(st, x)) is not None])
        return {"kind": "list", "of": el} if el is not None else None
    if isinstance(v, MapRef):
        key_t = getattr(v, "_key_t", None) or {"kind": "string"}
        val_t = getattr(v, "_val_t", None)
        if val_t is not None:
            return {"kind": "map", "key": key_t, "value": val_t}
        vt = _join([t for x in v.values() if (t := _desc_of_value(st, x)) is not None])
        return {"kind": "map", "key": key_t, "value": vt} if vt is not None else None
    if isinstance(v, TupleRef):
        items_t = getattr(v, "_items_t", None)
        if items_t is not None:
            return {"kind": "tuple", "items": list(items_t)}
        elems = [t for x in tuple(v) if (t := _desc_of_value(st, x)) is not None]
        return {"kind": "tuple", "items": elems} if len(elems) == len(v) else None
    if isinstance(v, BamlRef):
        if v._baml_desc_ty is not None:
            return v._baml_desc_ty
        if v._baml_qn is not None:
            entry = st.type_by_name.get(v._baml_qn)
            node = {"kind": "class", "qualified_name": v._baml_qn}
            if entry is not None:
                node["id"] = entry["id"]
            return node
        if v._baml_inst_tid is not None and v._baml_inst_tid < len(st.types):
            return {
                "kind": "class",
                "id": v._baml_inst_tid,
                "qualified_name": st.types[v._baml_inst_tid]["qualified_name"],
            }
        return {"kind": "unknown"}
    if v is None:
        return {"kind": "null"}
    if isinstance(v, bool):
        return {"kind": "bool"}
    if isinstance(v, int) and not isinstance(v, enum.Enum):
        return {"kind": "int"} if -(1 << 63) <= v < (1 << 63) else {"kind": "bigint"}
    if isinstance(v, float):
        return {"kind": "float"}
    if isinstance(v, str) and not isinstance(v, enum.Enum):
        return {"kind": "string"}
    if isinstance(v, (bytes, bytearray)):
        return {"kind": "bytes"}
    node = _desc_of_pytype(st, type(v))
    if node is None and not callable(v) and not isinstance(v, (HostValue, NativeHandle)):
        raise _NoBamlType(type(v).__name__)
    return node


def _infer(st, tmpl, v, obs, invariant):
    """Records, per type parameter `tmpl` mentions (`{"kind": "erased",
    "type_param": i}`), the type the host value `v` shows there and whether
    the position is invariant (inside a container or a class argument)."""
    k = tmpl.get("kind")
    if k == "erased" and "type_param" in tmpl:
        i = tmpl["type_param"]
        t = _desc_of_value(st, v)
        if i < len(obs) and t is not None:
            obs[i].append((t, invariant))
        return
    if k == "optional":
        if v is None:
            # A null under `T | ... | null`: the parameters only that union
            # names bind `never` unless something else binds them.
            inner = tmpl["of"]
            members = inner.get("members", [inner]) if inner.get("kind") == "union" else [inner]
            for m in members:
                if m.get("kind") == "erased" and "type_param" in m and m["type_param"] < len(obs):
                    obs[m["type_param"]].append(({"kind": "never"}, False))
            return
        _infer(st, tmpl["of"], v, obs, invariant)
        return
    if v is None:
        return
    if k == "list" and isinstance(v, (list, tuple, ListRef)):
        el = _desc_of_value(st, v)
        if el is not None and tmpl["of"].get("kind") == "erased":
            _record(st, tmpl["of"], el["of"], obs, True)
        elif isinstance(v, ListRef) and getattr(v, "_elem_t", None) is not None:
            _record(st, tmpl["of"], v._elem_t, obs, True)
        else:
            for x in (list(v) if isinstance(v, ListRef) else v):
                _infer(st, tmpl["of"], x, obs, True)
    elif k == "map" and isinstance(v, (Mapping, MapRef)):
        el = _desc_of_value(st, v)
        if el is not None and tmpl["value"].get("kind") == "erased":
            _record(st, tmpl["value"], el["value"], obs, True)
        elif isinstance(v, MapRef) and getattr(v, "_val_t", None) is not None:
            _record(st, tmpl["value"], v._val_t, obs, True)
        else:
            for x in v.values():
                _infer(st, tmpl["value"], x, obs, True)
    elif k == "tuple" and isinstance(v, (list, tuple, TupleRef)):
        items = tuple(v) if isinstance(v, TupleRef) else v
        for t, x in zip(tmpl["items"], items):
            _infer(st, t, x, obs, invariant)
    elif k == "union":
        params = [m for m in tmpl["members"] if m.get("kind") == "erased"]
        # With two parameters in one union a value cannot say which it is.
        if len(params) == 1:
            got = _desc_of_value(st, v)
            concrete = [m for m in tmpl["members"] if m.get("kind") != "erased"]
            if got is not None and got not in concrete:
                _infer(st, params[0], v, obs, invariant)
            elif got is not None and params[0]["type_param"] < len(obs):
                # A concrete sibling takes the value: nothing pins the
                # parameter, which binds `never` unless something else does.
                obs[params[0]["type_param"]].append(({"kind": "never"}, False))
    elif k == "class" and tmpl.get("args"):
        got = _desc_of_value(st, v)
        if got and got.get("args"):
            for t, a in zip(tmpl["args"], got["args"]):
                _record(st, t, a, obs, True)
    elif k == "interface" and tmpl.get("args"):
        iqn = st._resolve_desc_qn(tmpl)
        iargs = st.resolve_iface_args(v, iqn) if iqn else None
        if iargs is not None:
            for t, a in zip(tmpl["args"], iargs):
                _record(st, t, a, obs, True)


def _record(st, tmpl, t, obs, invariant):
    """`t` (a `describe` type) seen where `tmpl` stands."""
    if tmpl.get("kind") == "erased" and "type_param" in tmpl:
        i = tmpl["type_param"]
        if i < len(obs):
            obs[i].append((t, invariant))
    elif tmpl.get("kind") == "interface" and tmpl.get("args") and t.get("kind") in ("class", "interface"):
        iqn = st._resolve_desc_qn(tmpl)
        if t.get("kind") == "interface" and st._resolve_desc_qn(t) == iqn:
            iargs = t.get("args") or ()
        else:
            iargs = st.resolve_iface_args_for_desc(t, iqn) if iqn else None
        if iargs is not None:
            for a, b in zip(tmpl["args"], iargs):
                _record(st, a, b, obs, True)
    elif tmpl.get("kind") == t.get("kind"):
        for key in ("of", "key", "value"):
            if key in tmpl and key in t:
                _record(st, tmpl[key], t[key], obs, True)
        for a, b in zip(tmpl.get("args") or (), t.get("args") or ()):
            _record(st, a, b, obs, True)
        for a, b in zip(tmpl.get("items") or (), t.get("items") or ()):
            _record(st, a, b, obs, invariant)


def _resolve_obs(o, conflict):
    """One type parameter's binding from its observations: the invariant
    ones must agree and take every covariant one; covariant ones alone join.
    `conflict(detail)` raises when they cannot be reconciled."""
    inv = []
    for t, invariant in o:
        if invariant and t not in inv:
            inv.append(t)
    cov = [t for t, invariant in o if not invariant and t.get("kind") != "never"]
    if len(inv) > 1:
        if conflict is not None:
            conflict(f"It was seen as {json.dumps(inv[0])} and as {json.dumps(inv[1])}.")
        return None
    if inv:
        allowed = inv[0]["members"] if inv[0].get("kind") == "union" else [inv[0]]
        for t in cov:
            if t != inv[0] and t not in allowed:
                if conflict is not None:
                    conflict(f"It was seen as {json.dumps(inv[0])} and as {json.dumps(t)}.")
                return None
        return inv[0]
    if cov:
        return _join(cov)
    if any(t.get("kind") == "never" for t, _ in o):
        return {"kind": "never"}
    return None


_DESC_KIND_RANK = {
    "bool": 0,
    "int": 1,
    "bigint": 2,
    "float": 3,
    "string": 4,
    "bytes": 5,
    "literal": 6,
    "class": 7,
    "enum": 8,
    "list": 9,
    "map": 10,
    "tuple": 11,
    "function": 12,
    "future": 13,
    "type": 14,
    "host_value": 15,
    "unknown": 16,
    "erased": 17,
}


def _normalize_desc_t(t):
    """Normalizes a substituted `describe` type the same way the library does:
    collapses nested optionals, flattens nested unions/optionals/nulls,
    deduplicates members, and sorts union members into canonical order."""
    if not isinstance(t, dict):
        return t
    k = t.get("kind")
    if k == "optional":
        inner = _normalize_desc_t(t["of"])
        if isinstance(inner, dict) and inner.get("kind") in ("optional", "null"):
            return inner
        return {"kind": "optional", "of": inner}
    if k == "union":
        flat = []
        seen = set()
        nullable = False

        def add(m):
            nonlocal nullable
            m = _normalize_desc_t(m)
            if not isinstance(m, dict):
                return
            mk = m.get("kind")
            if mk == "null":
                nullable = True
            elif mk == "optional":
                nullable = True
                add(m["of"])
            elif mk == "union":
                for sub in m.get("members", ()):
                    add(sub)
            elif mk == "never":
                return
            else:
                key = json.dumps(m, sort_keys=True)
                if key not in seen:
                    seen.add(key)
                    flat.append(((_DESC_KIND_RANK.get(mk, 99), key), m))

        for m in t.get("members", ()):
            add(m)
        if not flat:
            return {"kind": "null"} if nullable else {"kind": "never"}
        flat.sort(key=lambda pair: pair[0])
        members = [m for _, m in flat]
        core = members[0] if len(members) == 1 else {"kind": "union", "members": members}
        return {"kind": "optional", "of": core} if nullable else core
    return t


# ----------------------------------------------------------------------------
# Zero-dependency Borsh wire decoder for `baml_type::RealizedTy<WireHead>`
# ----------------------------------------------------------------------------

_MAX_WIRE_DEPTH = 100

_BORSH_U32 = struct.Struct("<I").unpack_from
_BORSH_U64 = struct.Struct("<Q").unpack_from
_BORSH_I64 = struct.Struct("<q").unpack_from

_BORSH_UNIT_KINDS = {
    0: "int",
    1: "bigint",
    2: "float",
    3: "string",
    4: "bool",
    5: "null",
    6: "uint8_array",
    19: "type",
    20: "resource",
    21: "prompt_ast",
    27: "unknown",
    28: "never",
}


def _borsh_u8(buf, p, end):
    if p >= end:
        raise ValueError("unexpected EOF")
    return buf[p], p + 1


def _borsh_u32(buf, p, end):
    if end - p < 4:
        raise ValueError("unexpected EOF")
    return _BORSH_U32(buf, p)[0], p + 4


def _borsh_u64(buf, p, end):
    if end - p < 8:
        raise ValueError("unexpected EOF")
    return _BORSH_U64(buf, p)[0], p + 8


def _borsh_i64(buf, p, end):
    if end - p < 8:
        raise ValueError("unexpected EOF")
    return _BORSH_I64(buf, p)[0], p + 8


def _borsh_bytes(buf, p, end):
    n, p = _borsh_u32(buf, p, end)
    if n > end - p:
        raise ValueError("unexpected EOF")
    return buf[p : p + n], p + n


def _borsh_str(buf, p, end):
    raw, p = _borsh_bytes(buf, p, end)
    return bytes(raw).decode("utf-8"), p


def _borsh_wire_head(buf, p, end):
    type_tag, p = _borsh_u64(buf, p, end)
    opt, p = _borsh_u8(buf, p, end)
    if opt == 0:
        describe_type_id = None
    elif opt == 1:
        describe_type_id, p = _borsh_u32(buf, p, end)
    else:
        raise ValueError(f"invalid Option tag {opt}")
    qualified_name, p = _borsh_str(buf, p, end)
    return {
        "type_tag": type_tag,
        "describe_type_id": describe_type_id,
        "qualified_name": qualified_name,
    }, p


def _borsh_literal(buf, p, end):
    tag, p = _borsh_u8(buf, p, end)
    if tag == 0:
        val, p = _borsh_i64(buf, p, end)
        return "int", val, p
    if tag == 1:
        raw, p = _borsh_bytes(buf, p, end)
        return "bigint", int.from_bytes(raw, "little", signed=True), p
    if tag == 2:
        val, p = _borsh_str(buf, p, end)
        return "float", val, p
    if tag == 3:
        val, p = _borsh_str(buf, p, end)
        return "string", val, p
    if tag == 4:
        b, p = _borsh_u8(buf, p, end)
        if b == 0:
            return "bool", False, p
        if b == 1:
            return "bool", True, p
        raise ValueError(f"invalid bool byte {b}")
    raise ValueError(f"invalid Literal discriminant {tag}")


def _borsh_realized_ty(buf, p, end, depth=1):
    if depth > _MAX_WIRE_DEPTH:
        raise ValueError(
            f"realized type nesting depth exceeds maximum supported depth {_MAX_WIRE_DEPTH}"
        )
    tag, p = _borsh_u8(buf, p, end)
    uk = _BORSH_UNIT_KINDS.get(tag)
    if uk is not None:
        return {"kind": uk}, p
    if tag == 8:
        lk, lv, p = _borsh_literal(buf, p, end)
        f, p = _borsh_u8(buf, p, end)
        if f == 0:
            freshness = "fresh"
        elif f == 1:
            freshness = "regular"
        else:
            raise ValueError(f"invalid Freshness discriminant {f}")
        return {
            "kind": "literal",
            "literal_kind": lk,
            "value": lv,
            "freshness": freshness,
        }, p
    if tag == 9:
        head, p = _borsh_wire_head(buf, p, end)
        n, p = _borsh_u32(buf, p, end)
        if n > end - p:
            raise ValueError("unexpected EOF")
        type_args = []
        for _ in range(n):
            arg, p = _borsh_realized_ty(buf, p, end, depth + 1)
            type_args.append(arg)
        return {"kind": "class", "head": head, "type_args": type_args}, p
    if tag == 10:
        head, p = _borsh_wire_head(buf, p, end)
        n_gen, p = _borsh_u32(buf, p, end)
        if n_gen > end - p:
            raise ValueError("unexpected EOF")
        generics = []
        for _ in range(n_gen):
            g, p = _borsh_realized_ty(buf, p, end, depth + 1)
            generics.append(g)
        n_assoc, p = _borsh_u32(buf, p, end)
        if n_assoc > end - p:
            raise ValueError("unexpected EOF")
        associated_types = []
        for _ in range(n_assoc):
            name, p = _borsh_str(buf, p, end)
            ty, p = _borsh_realized_ty(buf, p, end, depth + 1)
            associated_types.append({"name": name, "ty": ty})
        return {
            "kind": "interface",
            "head": head,
            "generics": generics,
            "associated_types": associated_types,
        }, p
    if tag == 11:
        head, p = _borsh_wire_head(buf, p, end)
        return {"kind": "enum", "head": head}, p
    if tag == 12:
        head, p = _borsh_wire_head(buf, p, end)
        variant, p = _borsh_str(buf, p, end)
        return {"kind": "enum_variant", "head": head, "variant": variant}, p
    if tag == 13:
        elem, p = _borsh_realized_ty(buf, p, end, depth + 1)
        return {"kind": "list", "element": elem}, p
    if tag == 14:
        key, p = _borsh_realized_ty(buf, p, end, depth + 1)
        value, p = _borsh_realized_ty(buf, p, end, depth + 1)
        return {"kind": "map", "key": key, "value": value}, p
    if tag == 15:
        n, p = _borsh_u32(buf, p, end)
        if n > end - p:
            raise ValueError("unexpected EOF")
        members = []
        for _ in range(n):
            m, p = _borsh_realized_ty(buf, p, end, depth + 1)
            members.append(m)
        return {"kind": "union", "members": members}, p
    if tag == 16:
        n, p = _borsh_u32(buf, p, end)
        if n > end - p:
            raise ValueError("unexpected EOF")
        params = []
        for _ in range(n):
            opt, p = _borsh_u8(buf, p, end)
            if opt == 0:
                pname = None
            elif opt == 1:
                pname, p = _borsh_str(buf, p, end)
            else:
                raise ValueError(f"invalid Option tag {opt}")
            pty, p = _borsh_realized_ty(buf, p, end, depth + 1)
            mode_tag, p = _borsh_u8(buf, p, end)
            if mode_tag == 0:
                mode = "required"
            elif mode_tag == 1:
                mode = "optional"
            else:
                raise ValueError(f"invalid FunctionParamMode discriminant {mode_tag}")
            params.append({"name": pname, "ty": pty, "mode": mode})
        ret, p = _borsh_realized_ty(buf, p, end, depth + 1)
        throws, p = _borsh_realized_ty(buf, p, end, depth + 1)
        return {"kind": "function", "params": params, "ret": ret, "throws": throws}, p
    if tag == 17:
        value, p = _borsh_realized_ty(buf, p, end, depth + 1)
        throws, p = _borsh_realized_ty(buf, p, end, depth + 1)
        return {"kind": "future", "value": value, "throws": throws}, p
    if tag == 24:
        head, p = _borsh_wire_head(buf, p, end)
        return {"kind": "type_alias", "head": head}, p
    if tag == 38:
        n, p = _borsh_u32(buf, p, end)
        if n > end - p:
            raise ValueError("unexpected EOF")
        elements = []
        for _ in range(n):
            e, p = _borsh_realized_ty(buf, p, end, depth + 1)
            elements.append(e)
        return {"kind": "tuple", "elements": elements}, p
    raise ValueError(f"unknown RealizedTy discriminant {tag}")


def _decode_realized_ty(buf: bytes) -> dict:
    """Pure-stdlib Borsh wire decoder for `baml_type::RealizedTy<WireHead>`."""
    mv = memoryview(buf)
    end = len(mv)
    ty, p = _borsh_realized_ty(mv, 0, end, 1)
    if p != end:
        raise ValueError(f"trailing {end - p} bytes after RealizedTy")
    return ty


def _realized_ty_to_desc(rt: dict, st=None) -> dict:
    """Translates a decoded `RealizedTy` dict into the runtime's internal
    `describe`-compatible codec descriptor."""
    k = rt["kind"]
    if k in ("int", "bigint", "float", "string", "bool", "null", "type", "unknown", "never"):
        return {"kind": k}
    if k == "uint8_array":
        return {"kind": "bytes"}
    if k in ("resource", "prompt_ast"):
        return {"kind": "unknown"}
    if k == "literal":
        lk = rt["literal_kind"]
        lv = rt["value"]
        if lk == "bigint":
            return {"kind": "literal", "value": str(lv), "bigint": True}
        if lk == "float":
            return {"kind": "literal", "value": float(lv)}
        return {"kind": "literal", "value": lv}
    if k == "class":
        head = rt["head"]
        qn = head["qualified_name"]
        if qn == "baml.host.Value":
            return {"kind": "host_value"}
        tid = head["describe_type_id"]
        if tid is None and st is not None and qn:
            td = st.type_by_name.get(qn)
            if td is not None:
                tid = td["id"]
        node = {"kind": "class"}
        if tid is not None:
            node["id"] = tid
        if qn:
            node["qualified_name"] = qn
        targs = rt.get("type_args")
        if targs:
            node["args"] = [_realized_ty_to_desc(a, st) for a in targs]
        return node
    if k == "interface":
        head = rt["head"]
        qn = head["qualified_name"]
        tid = head["describe_type_id"]
        if tid is None and st is not None and qn:
            td = st.type_by_name.get(qn)
            if td is not None:
                tid = td["id"]
        node = {"kind": "interface"}
        if tid is not None:
            node["id"] = tid
        if qn:
            node["qualified_name"] = qn
        gens = rt.get("generics")
        if gens:
            node["args"] = [_realized_ty_to_desc(g, st) for g in gens]
        assoc = rt.get("associated_types")
        if assoc:
            node["associated_types"] = [
                [b["name"], _realized_ty_to_desc(b["ty"], st)] for b in assoc
            ]
        return node
    if k == "enum":
        head = rt["head"]
        qn = head["qualified_name"]
        tid = head["describe_type_id"]
        if tid is None and st is not None and qn:
            td = st.type_by_name.get(qn)
            if td is not None:
                tid = td["id"]
        node = {"kind": "enum"}
        if tid is not None:
            node["id"] = tid
        if qn:
            node["qualified_name"] = qn
        return node
    if k == "enum_variant":
        head = rt["head"]
        qn = head["qualified_name"]
        tid = head["describe_type_id"]
        if tid is None and st is not None and qn:
            td = st.type_by_name.get(qn)
            if td is not None:
                tid = td["id"]
        node = {"kind": "enum"}
        if tid is not None:
            node["id"] = tid
        if qn:
            node["qualified_name"] = qn
        if st is not None and tid is not None and tid < len(st.types):
            variants = st.types[tid].get("variants", ())
            vname = rt["variant"]
            if vname in variants:
                node["variant"] = variants.index(vname)
        return node
    if k == "list":
        return {"kind": "list", "of": _realized_ty_to_desc(rt["element"], st)}
    if k == "map":
        return {
            "kind": "map",
            "key": _realized_ty_to_desc(rt["key"], st),
            "value": _realized_ty_to_desc(rt["value"], st),
        }
    if k == "union":
        return _normalize_desc_t(
            {"kind": "union", "members": [_realized_ty_to_desc(m, st) for m in rt["members"]]}
        )
    if k == "function":
        params = [_realized_ty_to_desc(p["ty"], st) for p in rt["params"]]
        ret = _realized_ty_to_desc(rt["ret"], st)
        throws = _realized_ty_to_desc(rt["throws"], st)
        node = {"kind": "function", "params": params, "returns": ret, "throws": throws}
        pnames = tuple(p["name"] for p in rt["params"])
        popt = tuple(p["mode"] == "optional" for p in rt["params"])
        if any(n is not None for n in pnames):
            node["_param_names"] = pnames
        if any(popt):
            node["_param_optional"] = popt
        return node
    if k == "future":
        return {
            "kind": "future",
            "of": _realized_ty_to_desc(rt["value"], st),
            "throws": _realized_ty_to_desc(rt["throws"], st),
        }
    if k == "type_alias":
        return {"kind": "alias", "qualified_name": rt["head"]["qualified_name"]}
    if k == "tuple":
        return {"kind": "tuple", "items": [_realized_ty_to_desc(e, st) for e in rt["elements"]]}
    return {"kind": "unknown"}


def _subst_t(t, args):
    """`t` with each `{"kind": "erased", "type_param": i}` replaced by
    `args[i]` (a class's fields over its parameters), normalized to match
    the library's substituted wire layout."""
    if isinstance(t, dict):
        if t.get("kind") == "erased" and "type_param" in t and t["type_param"] < len(args):
            return _normalize_desc_t(args[t["type_param"]])
        return _normalize_desc_t({k: _subst_t(x, args) for k, x in t.items()})
    if isinstance(t, list):
        return [_subst_t(x, args) for x in t]
    return t


def _subst_desc(t, bindings, self_desc=None):
    """Like `_subst_t`, supporting dict or sequence `bindings` and
    `{"kind": "erased", "self": true}` -> `self_desc`."""
    if isinstance(t, dict):
        if t.get("kind") == "erased":
            if t.get("self") and self_desc is not None:
                return _normalize_desc_t(self_desc)
            if "type_param" in t:
                idx = t["type_param"]
                if isinstance(bindings, dict):
                    if idx in bindings:
                        return _normalize_desc_t(bindings[idx])
                elif idx < len(bindings):
                    return _normalize_desc_t(bindings[idx])
            return t
        return _normalize_desc_t({k: _subst_desc(x, bindings, self_desc) for k, x in t.items()})
    if isinstance(t, list):
        return [_subst_desc(x, bindings, self_desc) for x in t]
    return t


def _desc_has_type_param(t):
    if isinstance(t, dict):
        if t.get("kind") == "erased" and "type_param" in t:
            return True
        return any(_desc_has_type_param(v) for v in t.values())
    if isinstance(t, list):
        return any(_desc_has_type_param(x) for x in t)
    return False


def _pattern_specificity(pattern):
    """Counts non-TypeVar structural nodes in a `for_args` pattern so more
    specific specialized impls (e.g. `Box<int>`) beat generic ones (`Box<T>`)."""
    if not isinstance(pattern, dict):
        return 0
    if pattern.get("kind") == "erased":
        return 0
    score = 1
    for key in ("of", "key", "value", "returns", "throws"):
        if key in pattern:
            score += _pattern_specificity(pattern[key])
    for key in ("args", "items", "members", "params"):
        for item in pattern.get(key) or ():
            score += _pattern_specificity(item)
    if "signature" in pattern and isinstance(pattern["signature"], dict):
        score += _pattern_specificity(pattern["signature"])
    return score


def _encode_export_args(st, fqn, name, params, kw):
    """Format v7 export argument bytes: `u32 count` + `count` flat slots
    (`_SLOT_OMITTED` for omitted defaulted parameters)."""
    w = bytearray()
    w += _U32p(len(params))
    for p in params:
        pname = p["name"]
        if pname in kw:
            try:
                st.encode_slot(kw[pname], p["type"], w)
            except ArgError as e:
                raise bad_argument(fqn, e, pname) from None
        elif p.get("has_default"):
            w.append(_SLOT_OMITTED)
        else:
            raise TypeError(f"{name}() missing required argument {pname!r}")
    return bytes(w)


def _norm_t(st, t):
    """A `describe` type with classes and enums by qualified name (ids and
    display names dropped), for comparing types."""
    if isinstance(t, dict):
        out = {k: _norm_t(st, x) for k, x in t.items() if k not in ("id", "name")}
        if "id" in t and t.get("kind") in ("class", "enum", "interface") and t["id"] < len(st.types):
            out["qualified_name"] = st.types[t["id"]]["qualified_name"]
        return out
    if isinstance(t, list):
        return [_norm_t(st, x) for x in t]
    return t


def _instantiate(st, fid, targs):
    """The derived function of generic function `fid` for `targs` (a list of
    `describe` types): `(derived id, description)`, cached on the library
    state (a new `baml_lib_init` starts a new cache)."""
    key = (fid, json.dumps(targs, sort_keys=True))
    cache = st.__dict__.setdefault("_derived", {})
    hit = cache.get(key)
    if hit is not None:
        return hit
    f = st.lib.baml_lib_instantiate
    f.restype = ctypes.c_int32
    f.argtypes = [
        ctypes.c_uint64, ctypes.c_char_p, ctypes.c_size_t, ctypes.POINTER(ctypes.c_uint64),
        ctypes.c_void_p, ctypes.c_size_t, ctypes.POINTER(ctypes.c_size_t),
    ]
    raw = json.dumps(targs).encode()
    derived = ctypes.c_uint64(0)
    n = ctypes.c_size_t(0)
    cap = 1 << 14
    while True:
        buf = ctypes.create_string_buffer(cap)
        rc = f(fid, raw, len(raw), ctypes.byref(derived), buf, cap, ctypes.byref(n))
        if rc == 1 and n.value > cap:  # TOO_SMALL
            cap = n.value
            continue
        break
    text = buf.raw[: min(n.value, cap)].decode("utf-8", "replace")
    if rc == _NOT_INSTANTIABLE:
        raise TypeError(text)
    if rc != 0:
        raise RuntimeError(f"baml_lib_instantiate failed ({rc}): {text}")
    out = (derived.value, json.loads(text))
    cache[key] = out
    return out


def _described_entry(st, fqn):
    """The `describe` entry of a function of another package, by qualified
    name (a method by its class, `method_of`, and its own name)."""
    cache = st.__dict__.setdefault("_described", {})
    if fqn in cache:
        return cache[fqn]
    e = None
    cls_qn, _, meth = fqn.rpartition(".")
    short = fqn[5:] if fqn.startswith("user.") else fqn
    cls_short = cls_qn[5:] if cls_qn.startswith("user.") else cls_qn
    for f in st.describe["functions"]:
        if f["name"] in (fqn, short) or f.get("qualified_name") == fqn:
            e = f
            break
        mo = f.get("method_of")
        if mo is not None and mo < len(st.types) and "interface" not in f and "virtual_interface" not in f:
            tqn = st.types[mo]["qualified_name"]
            if tqn in (cls_qn, cls_short) and f["name"].rpartition(".")[2] == meth:
                e = f
                break
    cache[fqn] = e
    return e


class _DescribedCall:
    """A function of another package: the library exports it (by default
    `baml.spawn.CancelToken`; a library packed with
    `BAML_BOUNDARY_EXPORT_PACKAGES` exports more), and its arguments and
    result are coded from `describe`."""

    def __init__(self, fqn, mode, required, optional, aliases, name):
        self.fqn, self.mode, self.name = fqn, mode, name
        self.required, self.optional = list(required), list(optional or ())
        self.aliases = dict(aliases or {})

    def _prepare(self, args, kwargs):
        opts = kwargs.pop("_baml", None)
        st = ensure()
        entry = _described_entry(st, self.fqn)
        if entry is None:
            raise NativeUnavailableError(
                f"`{self.fqn}` is not available on the native back end: the library does not export it "
                "(of other packages a library exports `baml.spawn.CancelToken` unless it is packed with "
                "BAML_BOUNDARY_EXPORT_PACKAGES)"
            )
        if entry.get("type_params"):
            raise NativeUnavailableError(
                f"`{self.fqn}` is not available on the native back end: the library describes it as generic, "
                "but this SDK was generated without its type parameters (regenerate the SDK)"
            )
        names = self.required + self.optional
        if len(args) > len(names):
            raise TypeError(f"{self.name}() takes {len(names)} positional argument(s), got {len(args)}")
        kw = dict(zip(names, args))
        for k, v in kwargs.items():
            k = self.aliases.get(k, k)
            if k not in names:
                raise TypeError(f"{self.name}() got an unexpected keyword argument {k!r}")
            if k in kw:
                raise TypeError(f"{self.name}() got multiple values for argument {k!r}")
            kw[k] = v
        dec = st.build_slot_decoder(entry["returns"], entry.get("throws"))
        opts = start(opts)
        try:
            data = _encode_export_args(st, self.fqn, self.name, entry["params"], kw)
        except BaseException:
            _drop_pending()
            raise
        return st, entry["id"], data, opts, dec

    def call(self, args, kwargs):
        if self.mode == "async":

            async def run():
                st, fid, data, opts, dec = self._prepare(args, dict(kwargs))
                return await st.run_async(0, fid, data, opts, self.fqn, dec)

            return run()
        st, fid, data, opts, dec = self._prepare(args, dict(kwargs))
        return st.run_sync(0, fid, data, opts, self.fqn, dec)


def _generic_entry(st, dname, instance):
    """The generic function's entry in `describe`: a free function by name, a
    method by its class (`method_of`) and its own name."""
    cache = st.__dict__.setdefault("_generic_entries", {})
    e = cache.get(dname)
    if e is not None:
        return e
    cls_qn, _, meth = dname.rpartition(".")
    for f in st.describe["functions"]:
        if f["name"] == dname or f.get("qualified_name") == dname:
            e = f
            break
        mo = f.get("method_of")
        if mo is not None and mo < len(st.types) and "interface" not in f and "virtual_interface" not in f:
            if st.types[mo]["qualified_name"] == cls_qn and f["name"].rpartition(".")[2] == meth:
                e = f
                break
    if e is None:
        raise NativeUnavailableError(f"`{dname}` is not available on the native back end: the library does not export it")
    cache[dname] = e
    return e


class _GenericCall:
    """One generic function's binding: `f(...)` infers its type arguments
    from the values; `f[T, ...](...)` gives its own ones; a method's class
    arguments come from a parametrized receiver."""

    def __init__(
        self,
        fqn,
        mode,
        required,
        optional,
        type_params,
        class_type_params,
        aliases,
        name,
        owner_type_params=None,
        def_arg_tmpls=None,
        owner_qn=None,
    ):
        self.fqn, self.mode = fqn, mode
        self.required, self.optional = list(required), list(optional or ())
        self.type_params = list(type_params or ())
        self.class_type_params = list(class_type_params or ())
        self.owner_type_params = (
            list(self.class_type_params) if owner_type_params is None else list(owner_type_params)
        )
        self.def_arg_tmpls = def_arg_tmpls
        self.owner_qn = owner_qn
        self.aliases = dict(aliases or {})
        self.name = name

    def _type_args(self, st, entry, kw, explicit, named, iface_args=None):
        names = entry.get("type_param_names") or (self.class_type_params + self.type_params)
        bound = [None] * len(names)
        ncls = len(names) - len(self.type_params) if len(names) >= len(self.type_params) else 0
        instance = "self" in self.required[:1]
        recv = kw.get("self")
        if self.class_type_params and self.fqn.startswith("<dyn "):
            def_qn = self.fqn[5:].partition(">.")[0]
            self_desc = _desc_of_value(st, recv) if recv is not None else None
            resolved_iface = None
            if iface_args is not None and not named:
                owner_descs = []
                for a in iface_args:
                    d = _desc_of_pytype(st, a)
                    if d is None:
                        raise TypeError(f"{a!r} has no BAML type")
                    owner_descs.append(d)
                if self.def_arg_tmpls is not None:
                    resolved_iface = [
                        st._hydrate_desc(_subst_desc(tmpl, owner_descs, self_desc))
                        for tmpl in self.def_arg_tmpls
                    ]
                else:
                    resolved_iface = owner_descs
            elif not named:
                if self.def_arg_tmpls is not None:
                    if not self.owner_type_params:
                        resolved_iface = [
                            st._hydrate_desc(_subst_desc(tmpl, (), self_desc))
                            for tmpl in self.def_arg_tmpls
                        ]
                    else:
                        owner_descs = (
                            st.resolve_iface_args(recv, self.owner_qn)
                            if (recv is not None and self.owner_qn)
                            else None
                        )
                        if owner_descs is not None:
                            resolved_iface = [
                                st._hydrate_desc(_subst_desc(tmpl, owner_descs, self_desc))
                                for tmpl in self.def_arg_tmpls
                            ]
                        elif not any(_desc_has_type_param(tmpl) for tmpl in self.def_arg_tmpls):
                            resolved_iface = [
                                st._hydrate_desc(_subst_desc(tmpl, (), self_desc))
                                for tmpl in self.def_arg_tmpls
                            ]
                        elif recv is not None:
                            resolved_iface = st.resolve_iface_args(recv, def_qn)
                elif recv is not None:
                    resolved_iface = st.resolve_iface_args(recv, def_qn)
            if resolved_iface:
                for i, a in enumerate(resolved_iface[:ncls]):
                    bound[i] = a
        elif self.class_type_params and recv is not None:
            baml_targs = getattr(recv, "_baml_type_args", None)
            if baml_targs:
                for i, a in enumerate(baml_targs[:ncls]):
                    bound[i] = a
            else:
                orig = getattr(recv, "__orig_class__", None)
                margs = typing.get_args(orig) if orig is not None else ()
                for i, a in enumerate(margs[:ncls]):
                    bound[i] = _desc_of_pytype(st, a)
                if (explicit is not None or named) and ncls and not margs:
                    raise TypeError(
                        "_types= on a generic method requires a receiver that carries its class type args"
                    )
        if explicit is not None:
            for j, t in enumerate(explicit):
                d = _desc_of_pytype(st, t)
                if d is None:
                    raise TypeError(f"{t!r} has no BAML type")
                bound[ncls + j] = d
        for n, t in (named or {}).items():
            if n not in names:
                raise TypeError(f"`{self.name}` has no type parameter {n!r} (it has {names!r})")
            d = _desc_of_pytype(st, t)
            if d is None:
                raise TypeError(f"{t!r} has no BAML type")
            bound[names.index(n)] = d
        obs = [[] for _ in names]
        for p in entry.get("params", []):
            if p["name"] in kw:
                try:
                    _infer(st, p["type"], kw[p["name"]], obs, False)
                except _NoBamlType as e:
                    raise TypeError(f"argument `{p['name']}`: cannot encode {e}: it has no BAML type") from None

        def conflict(detail):
            raise TypeError(
                f"`{self.name}` was called with arguments whose types can't be reconciled. {detail}"
            )

        for i in range(len(names)):
            # A given type argument wins; a value that does not fit it is
            # refused when it is encoded.
            if bound[i] is None:
                bound[i] = _resolve_obs(obs[i], conflict)
        for i, t in enumerate(bound):
            if t is None and i < ncls and not instance:
                # A static method does not use its class's parameters.
                bound[i] = {"kind": "unknown"}
        for i, t in enumerate(bound):
            if t is None:
                ph = ", ".join("int" for _ in names)
                raise TypeError(
                    f"`{self.name}` is a generic BAML function, and BAML could not infer a type for its type "
                    f"parameter `{names[i]}` from the call arguments. Pass the type arguments explicitly, as "
                    f"`{self.name}<{ph}>(...)` would in BAML."
                )
        return bound

    def _prepare(self, args, kwargs, explicit, iface_args=None):
        from . import _baml_codecs

        opts = kwargs.pop("_baml", None)
        named = kwargs.pop("_types", None)
        if named is not None and not isinstance(named, Mapping):
            raise TypeError("_types= takes a dict of type parameter names to types")
        dname = self.fqn if self.fqn.startswith("<dyn ") else _baml_codecs.GENERIC.get(self.fqn)
        st = ensure()
        if dname is None:
            reason = _baml_codecs.WHY.get(self.fqn)
            raise NativeUnavailableError(
                f"`{self.fqn}` is not available on the native back end" + (f": {reason}" if reason else "")
            )
        kw = {}
        names = self.required + self.optional
        if len(args) > len(names):
            raise TypeError(f"{self.name}() takes {len(names)} positional argument(s), got {len(args)}")
        for n, v in zip(names, args):
            kw[n] = v
        for k, v in kwargs.items():
            k = self.aliases.get(k, k)
            if k not in names:
                raise TypeError(f"{self.name}() got an unexpected keyword argument {k!r}")
            if k in kw:
                raise TypeError(f"{self.name}() got multiple values for argument {k!r}")
            kw[k] = v
        for n in self.required:
            if n not in kw:
                raise TypeError(f"{self.name}() missing required argument {n!r}")
        entry = _generic_entry(st, dname, "self" in self.required[:1])
        targs = self._type_args(st, entry, kw, explicit, named, iface_args=iface_args)
        derived, desc = _instantiate(st, entry["id"], targs)
        dec = st.build_slot_decoder(desc["returns"], desc.get("throws"))
        opts = start(opts)
        try:
            data = _encode_export_args(st, self.fqn, self.name, desc["params"], kw)
        except BaseException:
            _drop_pending()
            raise
        return st, derived, data, opts, dec

    def call(self, args, kwargs, explicit=None, iface_args=None):
        if self.mode == "async":
            async def run():
                st, derived, data, opts, dec = self._prepare(args, dict(kwargs), explicit, iface_args=iface_args)
                return await st.run_async(0, derived, data, opts, self.fqn, dec)

            return run()
        st, derived, data, opts, dec = self._prepare(args, dict(kwargs), explicit, iface_args=iface_args)
        return st.run_sync(0, derived, data, opts, self.fqn, dec)


class _GenericBinding(staticmethod):
    """`f[...]` for a generic function or method (a `staticmethod`, which
    pydantic leaves alone in a class body); its `__get__` binds an instance
    method's receiver, as today's back end does."""

    def __new__(cls, call, owner=None):
        return super().__new__(cls, call.call)

    def __init__(self, call, owner=None):
        super().__init__(call.call)
        self._call = call
        self._owner = owner
        self.__name__ = call.name

    def __get__(self, obj, objtype=None):
        if obj is None or "self" not in self._call.required[:1]:
            return self
        return _GenericBinding(self._call, obj)

    def _pre(self, args):
        return ((self._owner,) + tuple(args)) if self._owner is not None else tuple(args)

    def __call__(self, *args, **kwargs):
        return self._call.call(self._pre(args), kwargs)

    def __getitem__(self, key):
        types = key if isinstance(key, tuple) else (key,)
        own = self._call.type_params
        if len(types) != len(own):
            raise TypeError(f"expected {len(own)} type argument(s) for {own!r}, got {len(types)}")
        return lambda *a, **k: self._call.call(self._pre(a), k, types)


def define_function(fqn, mode="sync", *args, **kwargs) -> typing.Any:
    """The binding of a generated function. One of three:

    - a generic function or method (`type_params` or `class_type_params`):
      a `_GenericCall`, run through `baml_lib_instantiate`;
    - a function of another package: a `_DescribedCall`, bound from the
      library's `describe` at its first call;
    - a function the native library cannot run (a stream,
      a handle type): calling it raises, with the generator's reason.

    An async binding is a coroutine function, so a failure surfaces where
    it is awaited."""

    def why():
        from . import _baml_codecs

        reason = _baml_codecs.WHY.get(fqn)
        return NativeUnavailableError(
            f"`{fqn}` is not available on the native back end" + (f": {reason}" if reason else "")
        )

    required = args[0] if args and isinstance(args[0], list) else []
    optional = args[1] if len(args) > 1 and isinstance(args[1], list) else []
    def unavailable(*a, **k):
        raise why()

    if mode == "async":

        async def unavailable_async(*a, **k):
            raise why()

        unavailable = unavailable_async

    unavailable.__name__ = kwargs.get("binding_name", fqn.rpartition(".")[2])
    params = kwargs.get("type_params")
    class_params = kwargs.get("class_type_params")
    if not fqn.startswith("user.") and not (params or class_params):
        # A function of another package: bound from the library's
        # `describe` when the library exports it (by default
        # `baml.spawn.CancelToken`), at its first call.
        call = _DescribedCall(fqn, mode, required, optional, kwargs.get("param_aliases"), unavailable.__name__)
        if mode == "async":

            async def described(*a, **k):
                return await call.call(a, k)

        else:

            def described(*a, **k):
                return call.call(a, k)

        described.__name__ = unavailable.__name__
        return described
    if params or class_params:
        call = _GenericCall(
            fqn, mode, required, optional, params, class_params, kwargs.get("param_aliases"),
            unavailable.__name__,
        )
        if params:
            return _GenericBinding(call)
        # Only the class's parameters (from the receiver): a plain method.
        if mode == "async":

            async def method(*a, **k):
                return await call.call(a, k)

        else:

            def method(*a, **k):
                return call.call(a, k)

        method.__name__ = unavailable.__name__
        return method
    return unavailable


def instrument(function_or_options=None, *, name=None):
    """Tracing is not wired to the native library: a no-op decorator."""
    if callable(function_or_options):
        return function_or_options
    return lambda f: f


def register_capture(*args, **kwargs):
    return None


def capture_for(*args, **kwargs):
    return None


def current_context():
    _unavailable("trace.current_context")


def current_cancel_token():
    return None


def invoke(*args, **kwargs):
    _unavailable("experimental.invoke")


def invoke_sync(*args, **kwargs):
    _unavailable("experimental.invoke_sync")


# ----------------------------------------------------------------------------
# Bytes
# ----------------------------------------------------------------------------

_I64 = struct.Struct("<q")
_I64p = _I64.pack
_I64u = _I64.unpack_from
_F64 = struct.Struct("<d")
_F64p = _F64.pack
_F64u = _F64.unpack_from
_U32 = struct.Struct("<I")
_U32p = _U32.pack
_U32u = _U32.unpack_from
_I64_MIN = -(1 << 63)
_I64_MAX = (1 << 63) - 1

# Statuses of a finished call.
RETURNED, THREW, PANICKED, EXITED, CANCELLED, TIMED_OUT, REFUSED = range(7)
_OK, _TOO_SMALL, _EMPTY, _ALREADY, _UNKNOWN_HANDLE = 0, 1, 2, 3, 5
_HOST_CALL, _UNKNOWN_REPLY, _WRONG_REPLY = 6, 7, 8
_ERR_TYPE_MISMATCH = -5
_ERR_INDEX_OUT_OF_BOUNDS = -6
_ERR_KEY_NOT_FOUND = -7
_ERR_INVALID_OPERATION = -9
_ERR_FIELD_NOT_FOUND = -10
_TARGET_EXPORT = 0
_TARGET_CALLABLE = 1
_SLOT_NULL = 0
_SLOT_BOOL = 1
_SLOT_INT = 2
_SLOT_FLOAT = 3
_SLOT_STRING = 4
_SLOT_BYTES = 5
_SLOT_BIGINT = 6
_SLOT_ENUM = 7
_SLOT_UNLISTED_ENUM = 8
_SLOT_HANDLE = 9
_SLOT_REF_HANDLE = 10
_SLOT_HOST_FUNCTION = 11
_SLOT_HOST_VALUE = 12
_SLOT_TYPE = 13
_SLOT_OMITTED = 14
_SLOT_PANIC_RECORD = 15
_HANDLE_KIND_FUNCTION = 0
_HANDLE_KIND_FUTURE = 1
_HANDLE_KIND_OBJECT = 2
_HANDLE_KIND_INSTANCE = 3
_HANDLE_KIND_LIST = 4
_HANDLE_KIND_MAP = 5
_HANDLE_KIND_TUPLE = 6
_EVENT_FINISHED, _EVENT_HOST_CALL, _EVENT_HOST_FN_DROPPED, _EVENT_UNHANDLED = 1, 2, 3, 4
_REPLY_RETURNED, _REPLY_THREW, _REPLY_HOST_ERROR, _REPLY_PANIC = 0, 1, 2, 3
_EVENT_HOST_VALUE_DROPPED = 5
_EVENT_SYSOP = 6

_SYSOP_POLICY_SET = 1
_SYSOP_STATUS_DATA = 0
_SYSOP_STATUS_END = 1
_SYSOP_STATUS_ERROR = 2
_SYSOP_STATUS_TIMEOUT = 3

_SYSOP_KINDS = {
    "clock": 0,
    "random": 1,
    "output": 2,
    "env": 3,
    "args": 4,
    "filesystem": 5,
    "fs": 5,
    "http": 6,
    "websocket": 7,
    "ws": 7,
    "net": 8,
    "process": 9,
    "runtime_compile": 10,
}

_SYSOP_KIND_ENV = 3
_SYSOP_KIND_FS = 5
_SYSOP_KIND_HTTP = 6
_SYSOP_KIND_WS = 7


def _parse_sysops(sysops):
    """Parse `sysops` dict passed to `init_native(..., sysops=...)`.

    Returns `(sysop_flags, policy_mask, env_json_bytes, handlers)` where
    `handlers` maps `kind_id -> callable`.
    """
    if not sysops:
        return 0, 0, None, {}
    if not isinstance(sysops, dict):
        raise TypeError("sysops must be a dict mapping capability names to 'native', 'denied', a dict, or a handler")
    policy_mask = 0
    env_json = None
    handlers = {}
    for raw_name, val in sysops.items():
        name = str(raw_name).lower()
        if name not in _SYSOP_KINDS:
            raise ValueError(f"unknown sysop capability {raw_name!r}")
        kind = _SYSOP_KINDS[name]
        shift = 2 * kind
        if val == "native":
            pol = 0
        elif val == "denied":
            pol = 2
        elif kind == _SYSOP_KIND_ENV and isinstance(val, dict):
            pol = 1
            env_json = json.dumps({str(k): str(v) for k, v in val.items()}).encode("utf-8")
        elif callable(val) and kind in (_SYSOP_KIND_ENV, _SYSOP_KIND_FS, _SYSOP_KIND_HTTP, _SYSOP_KIND_WS):
            pol = 1
            handlers[kind] = val
        else:
            raise TypeError(f"unsupported sysop override for {raw_name!r}: {val!r}")
        policy_mask = (policy_mask & ~(3 << shift)) | (pol << shift)
    return _SYSOP_POLICY_SET, policy_mask, env_json, handlers
# The byte format this runtime reads (`"format"` in describe).
_FORMAT = 7


def e_bigint(v, w):
    m = -v if v < 0 else v
    mb = m.to_bytes((m.bit_length() + 7) // 8, "little")
    w.append(1 if v < 0 else 0)
    w += _U32p(len(mb))
    w += mb


def d_bigint(b, p):
    neg = b[p]
    n = _U32u(b, p + 1)[0]
    q = p + 5 + n
    m = int.from_bytes(b[p + 5 : q], "little")
    return (-m if neg else m), q


def d_str(b, p):
    n = _U32u(b, p)[0]
    q = p + 4 + n
    return b[p + 4 : q].decode(), q


def d_bytes(b, p):
    n = _U32u(b, p)[0]
    q = p + 4 + n
    return b[p + 4 : q], q


_MISSING = object()


class NativeObject:
    """A class instance the SDK has no class for (a runtime error class of
    the library, for example): its BAML name and fields."""

    __slots__ = ("class_name", "fields")

    def __init__(self, class_name, fields):
        self.class_name = class_name
        self.fields = fields

    def __getattr__(self, name):
        try:
            return self.fields[name]
        except KeyError:
            raise AttributeError(name) from None

    def __repr__(self):
        inner = ", ".join(f"{k}={v!r}" for k, v in self.fields.items())
        return f"{self.class_name}({inner})"

    def __eq__(self, other):
        return (
            isinstance(other, NativeObject)
            and other.class_name == self.class_name
            and other.fields == self.fields
        )


# ----------------------------------------------------------------------------
# Handles: values the library holds for the host
# ----------------------------------------------------------------------------

_U64 = struct.Struct("<Q")
_U64p = _U64.pack
_U64u = _U64.unpack_from
# Set at interpreter exit: the process is going away, so nothing is released
# one by one any more (the library's memory goes with the process).
_exiting = False


def _at_exit():
    global _exiting
    _exiting = True


atexit.register(_at_exit)


class HandleRef:
    """One handle the library issued, owned by one Python object. Released
    with `baml_lib_release` when the object is collected (from whatever
    thread drops it: the call is thread-safe) or closed; never at
    interpreter exit, nor in a forked child. A call that sends it pins it
    until the call ends (an async call's arguments are read on a library
    worker after `baml_lib_call` returns): a close meanwhile takes effect
    when the last call that sent it has ended."""

    __slots__ = ("id", "state", "load", "pins", "closed", "__weakref__")

    def __init__(self, hid, state):
        self.id = hid
        self.state = state
        # The load the handle belongs to: kept after a close, for equality.
        self.load = state
        self.pins = 0
        self.closed = False

    # One BAML object is one reference: while the host holds it, every
    # crossing of the object carries the same id, and the library counts
    # each one (each received reference gives one count back when it is
    # closed or collected). Two references are equal exactly when they come
    # from the same load and carry the same id; they hash by the id.
    def __eq__(self, other):
        if not isinstance(other, HandleRef):
            return NotImplemented
        return self.id == other.id and self.load is other.load

    def __hash__(self):
        return hash(self.id)

    def close(self):
        with _pin_lock:
            self.closed = True
            if self.pins:
                return
            st, self.state = self.state, None
        if st is not None and not _exiting and not st.broken:
            st.release(self.id)

    def __del__(self):
        try:
            self.close()
        except Exception:  # noqa: BLE001 - a finalizer must not raise
            pass

    def __copy__(self):
        return self

    def __deepcopy__(self, memo):
        # A copy of the Python object shares the library's object (as two
        # references to it would).
        return self

    def __reduce__(self):
        raise TypeError("a value the BAML library holds (a handle) cannot be pickled")

    def live(self, what):
        """The handle id, pinned for the call being encoded. The check and
        the pin are one step under the lock: a `close` on another thread
        either comes first (refused here) or waits for this pin to go, so
        the runtime never names a handle after releasing it."""
        with _pin_lock:
            if self.closed or self.state is None:
                raise ArgError(f"{what} was closed: its handle is released")
            if self.state is not _state:
                raise ArgError(f"{what} belongs to another load of the library")
            self.pins += 1
        _plist("refs").append(self)
        return self.id


# Every shared counter and table is updated under a lock: the runtime does not
# rely on the global interpreter lock (free-threaded Python has none). The
# locks are re-entrant: any allocation can start a garbage collection, which
# can run a finalizer that makes a BAML call on this thread, and that call
# takes the same locks. Every section leaves the tables consistent at each
# allocation, and objects a section lets go of are dropped after it (their
# finalizers run outside the lock).
_pin_lock = threading.RLock()


def _unpin(refs):
    for ref in refs:
        with _pin_lock:
            ref.pins -= 1
            last = ref.closed and not ref.pins
        if last:
            ref.close()


def _take_pins():
    return _take("refs")


def handle_obj(cls, hid):
    """An instance of the generated class `cls` (a `BamlOpaque` subclass: a
    Rust-backed class, the only kind of class that crosses as a handle)
    that owns the handle `hid`."""
    o = object.__new__(cls)
    object.__setattr__(o, "_baml_handle", HandleRef(hid, _state))
    return o


class NativeHandle:
    """A value the library holds, of an opaque class the SDK has no class
    for (reached only through `unknown`, a thrown value or a function
    type): it can be passed back, and its handle is released when it is
    collected."""

    __slots__ = ("class_name", "type_id", "kind", "_baml_handle", "__weakref__")

    def __init__(self, class_name, type_id, hid, kind=2):
        self.class_name = class_name
        self.type_id = type_id
        self.kind = kind  # tag 12's kind: 1 a future, 2 an object
        self._baml_handle = HandleRef(hid, _state)

    def __eq__(self, other):
        if not isinstance(other, NativeHandle):
            return NotImplemented
        return self._baml_handle == other._baml_handle

    def __hash__(self):
        return hash(self._baml_handle)

    def __repr__(self):
        return f"<{self.class_name}>"


def any_handle(v, qn):
    """The handle id of a value the library returned for opaque class `qn`
    (a generated class's instance or a `NativeHandle`), pinned for the call."""
    if isinstance(v, NativeHandle):
        if v.class_name != qn:
            bad_value(f"a {qn}", v)
        return v._baml_handle.live(f"this {qn}")
    ref = handle_ref(v)
    if ref is None:
        raise ArgError(
            f"{qn} crosses as a handle: only a value the library returned can be sent back "
            "(one built in Python has no handle)"
        )
    return ref.live(f"this {qn}")


def handle_ref(v):
    if not isinstance(v, BamlOpaque):
        return None
    try:
        return object.__getattribute__(v, "_baml_handle")
    except AttributeError:
        return None


def handle_of(v, cls):
    """The handle id an instance of `cls` holds. Only an object the library
    returned holds one: an instance built in Python has nothing to send."""
    if not isinstance(v, cls):
        bad_value(f"a {cls.__name__}", v)
    ref = handle_ref(v)
    if ref is None:
        raise ArgError(
            f"{cls.__name__} crosses as a handle: only a value the library returned can be "
            "sent back (one built in Python has no handle)"
        )
    return ref.live(f"this {cls.__name__}")


def release(v):
    """Lets go of the handle a value the library returned holds (also done
    when the value is collected)."""
    if isinstance(v, _InterfaceProxyMixin):
        v._baml_target.release()
        return
    if isinstance(v, (BamlRef, WeakRef, NativeClosure)):
        v.release()
        return
    if isinstance(v, NativeHandle):
        ref = v._baml_handle
    else:
        ref = handle_ref(v)
    if ref is not None:
        ref.close()


# ----------------------------------------------------------------------------
# Function types: host functions and function values
# ----------------------------------------------------------------------------


_OMITTED = object()


class FnSpec:
    """A function type's parameter names and canonical key (`describe` types
    for params/returns/throws live on `_State.fn_types[spec]`)."""

    __slots__ = ("names", "key", "optional")

    def __init__(self, names, key="", optional=()):
        self.names = names
        self.key = key
        self.optional = optional


class NativeClosure:
    """A BAML function value the library returned: `await f(...)` runs it as
    an async call, `f.call_sync(...)` blocks, as today's `BamlClosure`.
    Arguments go by position or by the function type's parameter names.
    The handle is released when the object is collected."""

    __slots__ = ("_ref", "_spec", "_baml_realized_ty", "_baml_rtid", "__weakref__")

    def __init__(self, spec, hid, realized_ty=None, rtid=0xFFFFFFFF, state=None):
        self._spec = spec
        self._ref = HandleRef(hid, state if state is not None else _state)
        self._baml_realized_ty = realized_ty
        self._baml_rtid = rtid

    @property
    def _baml_released(self) -> bool:
        return self._ref.closed

    def release(self) -> None:
        st = self._ref.state
        if st is not None:
            with st._intern_lock:
                if st._intern.get(self._ref.id) is self:
                    st._intern.pop(self._ref.id, None)
        self._ref.close()

    def realized_type(self):
        rt = self._baml_realized_ty
        if rt is None and not self._ref.closed and self._ref.state is not None:
            rt = self._ref.state._get_realized_type(self._baml_rtid, self._ref.id)
            self._baml_realized_ty = rt
        return rt

    def as_concrete(self):
        return self

    # The same function value of the library (the same load and id).
    def __eq__(self, other):
        if not isinstance(other, NativeClosure):
            return NotImplemented
        return self._ref == other._ref

    def __hash__(self):
        return hash(self._ref)

    def _encode(self, args, kwargs):
        names = self._spec.names
        if names is None:
            raise NativeUnavailableError(
                "a BAML function value that came through `unknown` can be released, not called, "
                "by the native library (it calls only function values of an exact declared type)"
            )
        if len(args) > len(names):
            raise TypeError(
                f"got {len(args)} positional arguments but this BAML closure accepts {len(names)}"
            )
        values = list(args) + [_MISSING] * (len(names) - len(args))
        for k, v in kwargs.items():
            if v is UNSET:
                continue
            try:
                i = names.index(k)
            except ValueError:
                raise TypeError(f"unexpected keyword argument {k!r}") from None
            if values[i] is not _MISSING:
                raise TypeError(f"multiple values for argument {k!r}")
            values[i] = v
        opt = self._spec.optional
        for i, v in enumerate(values):
            if v is _MISSING:
                if i < len(opt) and opt[i]:
                    values[i] = _OMITTED
                else:
                    missing_argument("BAML closure", names[i] or f"arg{i}")
        st = self._ref.state or _state or ensure()
        ft = st.fn_types.get(self._spec)
        params = ft.get("params", ()) if ft is not None else ()
        w = bytearray()
        w += _U32p(len(values))
        try:
            for idx, val in enumerate(values):
                if val is _OMITTED:
                    w.append(_SLOT_OMITTED)
                else:
                    pty = params[idx] if idx < len(params) else None
                    st.encode_slot(val, pty, w)
        except ArgError as e:
            raise bad_argument("BAML closure", e, e.param) from None
        return bytes(w)

    def _prepare(self, args, kwargs):
        opts = start(kwargs.pop("_baml", None))
        try:
            data = self._encode(args, kwargs)
            hid = self._ref.live("this BAML closure")
        except BaseException:
            _drop_pending()
            raise
        return data, opts, hid

    async def __call__(self, *args, **kwargs):
        data, opts, hid = self._prepare(args, kwargs)
        st = self._ref.state or _state or ensure()
        return await st.run_async(_TARGET_CALLABLE, hid, data, opts, "BAML closure", st.fn_result(self._spec))

    def call_sync(self, *args, **kwargs):
        data, opts, hid = self._prepare(args, kwargs)
        st = self._ref.state or _state or ensure()
        return st.run_sync(_TARGET_CALLABLE, hid, data, opts, "BAML closure", st.fn_result(self._spec))

    def __repr__(self):
        return "<BamlClosure>"


BamlClosure = NativeClosure
FnRef = NativeClosure


class _FnResult:
    """How a call through a function value reads what it gets back."""

    __slots__ = ("st", "returns", "throws")

    def __init__(self, st, returns, throws):
        self.st = st
        self.returns = returns
        self.throws = throws

    def __call__(self, b):
        return self.st.decode_slot(b, 0, self.returns)[0]


_UNTYPED_FN = None  # set below, once FnSpec exists


def closure(spec, hid):
    return NativeClosure(spec, hid)


class _HostFn:
    """A Python callable passed for a function-typed parameter."""

    __slots__ = ("fn", "spec", "loop", "ctx", "name")

    def __init__(self, fn, spec):
        self.fn = fn
        self.spec = spec
        self.loop = None
        self.ctx = None
        self.name = getattr(fn, "__qualname__", None) or type(fn).__name__


_host_ids = iter(range(1, 1 << 62))
_pending = threading.local()
_SLOT = {"ids": 0, "refs": 1, "tokens": 2}
_NOTHING = ((), (), ())


def _stack():
    st = getattr(_pending, "s", None)
    if st is None:
        st = _pending.s = []
    return st


def _begin():
    _stack().append(None)


def _plist(name):
    st = _stack()
    if not st:
        st.append(None)
    f = st[-1]
    if f is None:
        f = st[-1] = [None, None, None]
    i = _SLOT[name]
    xs = f[i]
    if xs is None:
        xs = f[i] = []
    return xs


def _take(name):
    st = getattr(_pending, "s", None)
    if not st:
        return ()
    f = st[-1]
    if f is None:
        return ()
    i = _SLOT[name]
    xs = f[i]
    if not xs:
        return ()
    f[i] = None
    return xs


def _take_reply():
    """(pinned handles, host value sends) of the reply being encoded."""
    st = getattr(_pending, "s", None)
    f = st.pop() if st else None
    if f is None:
        return (), ()
    return f[1] or (), f[2] or ()


def _take_all():
    """(host function ids, pinned handles, host value sends)
    the call's arguments registered: its frame is taken."""
    st = getattr(_pending, "s", None)
    f = st.pop() if st else None
    if f is None:
        return _NOTHING
    return f[0] or (), f[1] or (), f[2] or ()


def _drop_pending():
    """The arguments of a call were refused before the call started: release
    host functions and pinned handles."""
    ids, refs, _tokens = _take_all()
    _unpin(refs)
    st = _state
    if st is not None and ids:
        for hid in ids:
            st.host_fns.pop(hid, None)


def _mark():
    """Where this frame's lists are: a union member that fails after
    registering something rolls back to it (`_rollback`)."""
    st = getattr(_pending, "s", None)
    if not st:
        return (0, 0, 0)
    f = st[-1]
    if f is None:
        return (0, 0, 0)
    return (len(f[0] or ()), len(f[1] or ()), len(f[2] or ()))


def _rollback(m):
    stack = getattr(_pending, "s", None)
    if not stack or stack[-1] is None:
        return
    ids, refs, tokens = (x if x is not None else [] for x in stack[-1])
    st = _state
    for hid in ids[m[0]:]:
        if st is not None:
            st.host_fns.pop(hid, None)
    del ids[m[0]:]
    _unpin(refs[m[1]:])
    del refs[m[1]:]
    del tokens[m[2]:]


# ----------------------------------------------------------------------------
# Host values (`baml.host.Value`) and host errors
# ----------------------------------------------------------------------------


class HostValue(BamlPyHandle):
    """A value the host owns that BAML holds (`baml.host.Value`), such as the
    `_handle` of a `baml.errors.HostCallable`: as today, only one BAML gave
    you can be sent; `.value` is the Python object it stands for."""

    __slots__ = ("token", "value")

    def __repr__(self):
        return f"<baml.host.Value {self.value!r}>"


_host_tokens = iter(range(1, 1 << 62))
_host_lock = threading.RLock()


def _send_host_value(obj, token=None):
    """Flat slot `_SLOT_HOST_VALUE` (12) and the token for `obj` (a new token
    when None). The send is counted only when the library accepts the bytes
    (`_commit_tokens`)."""
    if token is None:
        with _host_lock:
            token = next(_host_tokens)
    _plist("tokens").append((token, obj))
    return bytes([_SLOT_HOST_VALUE]) + _U64p(token)


def _commit_tokens(st, sends):
    """Counts sends the library is about to be handed (before the call, so
    a drop notice can never come first)."""
    with _host_lock:
        for token, obj in sends:
            entry = st.host_values.get(token)
            if entry is None:
                st.host_values[token] = [obj, 1]
            else:
                entry[1] += 1


def _uncommit_tokens(st, sends):
    """The library did not take the bytes (a refused call or reply)."""
    dead = []
    with _host_lock:
        for token, _ in sends:
            _forget_token(st, token, dead)
    dead.clear()  # outside the lock: their finalizers may call BAML


def _forget_token(st, token, dead):
    """One drop of `token`; the object goes to `dead` when it was the last,
    for the caller to let go of after it releases the lock."""
    entry = st.host_values.get(token)
    if entry is not None:
        entry[1] -= 1
        if entry[1] <= 0:
            dead.append(st.host_values.pop(token))


def _host_value_dropped(st, token):
    """`HOST_VALUE_DROPPED`: applied at once unless bytes received before it
    are still undecoded (they may name the token); then it waits for those,
    and only those (the payloads open when the notice was read)."""
    dead = []
    with _host_lock:
        st.dseq += 1
        if st.open_seqs and min(st.open_seqs) < st.dseq:
            st.deferred_drops.append((st.dseq, token))
        else:
            _forget_token(st, token, dead)
    dead.clear()


def host_value_bytes(v):
    """A `baml.host.Value` argument: tag 17 and its token. Only one BAML gave
    (a `HostValue`) can be sent, as today."""
    if type(v) is not HostValue:
        raise ArgError("baml.host.Value is built only by BAML; pass the instance you received")
    return _send_host_value(v.value, v.token)


def host_value_of(token):
    st = _state or ensure()
    with _host_lock:
        entry = st.host_values.get(token)
    hv = object.__new__(HostValue)
    object.__setattr__(hv, "token", token)
    object.__setattr__(hv, "value", entry[0] if entry is not None else None)
    return hv


def _host_error_bytes(exc):
    """A Format v7 host error reply (`REPLY_HOST_ERROR`): `u32 field_count` +
    flat slots for `baml.errors.HostCallable` (`message`, `class_name`,
    `language`, `traceback`, `_handle`)."""
    try:
        shown = str(exc)
    except BaseException:  # noqa: BLE001
        shown = "<exception str() failed>"
    try:
        qualname = type(exc).__qualname__
        if not isinstance(qualname, str):
            raise TypeError
    except BaseException:  # noqa: BLE001
        qualname = "<unknown exception type>"
    try:
        name = type(exc).__name__
        if not isinstance(name, str):
            raise TypeError
    except BaseException:  # noqa: BLE001
        name = qualname
    message = f"{qualname}: {shown}"
    tb = None
    if exc.__traceback__ is not None:
        try:
            tb = "".join(traceback.format_exception(type(exc), exc, exc.__traceback__))
        except Exception:  # noqa: BLE001
            tb = None
    w = bytearray()
    w += _U32p(5)
    for text in (message, name, "python"):
        b = text.encode("utf-8", "backslashreplace")
        w.append(_SLOT_STRING)
        w += _U32p(len(b))
        w += b
    if tb is None:
        w.append(_SLOT_NULL)
    else:
        b = tb.encode("utf-8", "backslashreplace")
        w.append(_SLOT_STRING)
        w += _U32p(len(b))
        w += b
    w += _send_host_value(exc)
    return bytes(w)


def _host_exception(value):
    """The Python exception a thrown `baml.errors.HostCallable` (decoded)
    stands for, if it is one of this process's host errors."""
    if isinstance(value, (View, _InterfaceProxyMixin)):
        value = value._baml_target
    if _class_name(value) != "baml.errors.HostCallable":
        return None
    handle = None
    if isinstance(value, BamlRef):
        st = value._baml_state
        tid = value._baml_inst_tid
        if tid is not None and tid < len(st.types):
            fields = st.types[tid].get("fields", ())
            for idx, fd in enumerate(fields):
                if fd["name"] == "_handle":
                    try:
                        data = st._run_staged(
                            lambda b, cap, ln, tk: st.lib.baml_lib_field_get(value._baml_hid, tid, idx, b, cap, ln, tk),
                            value._baml_hid,
                        )
                        handle = st.decode_slot(data, 0, fd["type"])[0]
                    except Exception:
                        handle = None
                    break
        obj = getattr(handle, "value", None)
        if isinstance(obj, BaseException):
            value.release()
            return obj
        return None
    handle = value.fields.get("_handle") if isinstance(value, NativeObject) else getattr(value, "field_handle", None)
    obj = getattr(handle, "value", None)
    return obj if isinstance(obj, BaseException) else None


# ----------------------------------------------------------------------------
# Failures nobody awaited (as today's `set_unhandled_spawn_error_handler`)
# ----------------------------------------------------------------------------


def default_unhandled_spawn_error_handler(error: BaseException, cancelled: bool) -> None:
    """Print the error of a spawned task that nothing observed, and end the
    process unless the task was cancelled (as today's back end does)."""
    traceback.print_exception(error)
    if not cancelled:
        sys.stderr.flush()
        if os.name == "nt":
            os.kill(os.getpid(), signal.SIGTERM)
        else:
            os._exit(1)


_unhandled_spawn_error_handler = default_unhandled_spawn_error_handler


def set_unhandled_spawn_error_handler(handler):
    """Choose what happens when a BAML `spawn { ... }` task ends with an
    error that nothing observed: `handler(error, cancelled)`. Returns the
    handler it replaces; None restores the default, which ends the process.
    The library reports such a failure once its collector finds the task's
    future unreachable, so possibly long after the call returned. The
    handler runs on the thread that reads the library's events: it must
    return soon."""
    global _unhandled_spawn_error_handler
    previous = _unhandled_spawn_error_handler
    _unhandled_spawn_error_handler = default_unhandled_spawn_error_handler if handler is None else handler
    return previous


def _report_unhandled(status, data):
    try:
        if status == THREW:
            value = _state.decode_slot(data, 0, None)[0]
            raise _host_exception(value) or BamlError(value, class_name=_class_name(value))
        raise_status(status, data, "spawned task")
    except BaseException as error:  # noqa: BLE001 - every failure is reported
        try:
            _unhandled_spawn_error_handler(error, False)
        except BaseException:  # noqa: BLE001 - the handler failed: report both
            traceback.print_exception(error)
            traceback.print_exc()


# ----------------------------------------------------------------------------
# The library
# ----------------------------------------------------------------------------


class _Result(ctypes.Structure):
    _fields_ = [
        ("call", ctypes.c_uint64),
        ("status", ctypes.c_uint32),
        ("kind", ctypes.c_uint32),
        ("len", ctypes.c_uint64),
        ("reply", ctypes.c_uint64),
        ("host_fn", ctypes.c_uint64),
    ]


class _Event(ctypes.Structure):
    _fields_ = [
        ("call", ctypes.c_uint64),
        ("kind", ctypes.c_uint32),
        ("status", ctypes.c_uint32),
        ("len", ctypes.c_uint64),
        ("reply", ctypes.c_uint64),
        ("host_fn", ctypes.c_uint64),
    ]


class _Config(ctypes.Structure):
    _fields_ = [
        ("size", ctypes.c_uint32),
        ("workers", ctypes.c_uint32),
        ("max_calls", ctypes.c_uint32),
        ("sysop_flags", ctypes.c_uint32),
        ("sysop_policy_mask", ctypes.c_uint64),
        ("env_overrides", ctypes.c_char_p),
        ("env_overrides_len", ctypes.c_size_t),
    ]


_SLOT_CAP = 512


class _Slot:
    """Buffers for one `call_sync` at a time: a result struct and a byte
    buffer. Slots are reused from a free list, so concurrent threads never
    share one."""

    __slots__ = ("buf", "res", "pres")

    def __init__(self):
        self.buf = ctypes.create_string_buffer(_SLOT_CAP)
        self.res = _Result()
        self.pres = ctypes.pointer(self.res)


def _set_exception(fut, e):
    if not fut.done():
        fut.set_exception(e)


_DEFAULT_LIB_STEM = "baml_program"


def _default_library_path() -> str:
    here = os.path.dirname(os.path.abspath(__file__))
    ext = {"darwin": "dylib", "win32": "dll"}.get(sys.platform, "so")
    return os.path.join(here, f"{_DEFAULT_LIB_STEM}.{ext}")


class _OpenFailed(OSError):
    """The library file could not be opened: nothing was loaded, so a later
    `init_native` with another path may try again."""


class _State:
    def __init__(self, path, workers, max_calls, codecs, sysops=None):
        sysop_flags, sysop_policy_mask, env_json, sysop_handlers = _parse_sysops(sysops)
        try:
            lib = ctypes.CDLL(path, mode=getattr(os, "RTLD_LOCAL", 0))
        except OSError as e:
            raise _OpenFailed(f"cannot open the BAML library {path}: {e}") from e
        u8p, sz = ctypes.c_char_p, ctypes.c_size_t
        lib.baml_lib_init.argtypes = [ctypes.POINTER(_Config), u8p, sz, ctypes.POINTER(sz)]
        lib.baml_lib_init.restype = ctypes.c_int32
        lib.baml_lib_describe.argtypes = [u8p, sz]
        lib.baml_lib_describe.restype = sz
        lib.baml_lib_call.argtypes = [ctypes.c_uint32, ctypes.c_uint64, u8p, sz, ctypes.c_uint64]
        lib.baml_lib_call.restype = ctypes.c_uint64
        lib.baml_lib_call_sync.argtypes = [
            ctypes.c_uint32,
            ctypes.c_uint64,
            u8p,
            sz,
            ctypes.c_uint64,
            u8p,
            sz,
            ctypes.POINTER(_Result),
        ]
        lib.baml_lib_call_sync.restype = ctypes.c_int32
        lib.baml_lib_take.argtypes = [ctypes.c_uint64, u8p, sz, ctypes.POINTER(sz)]
        lib.baml_lib_take.restype = ctypes.c_int32
        lib.baml_lib_cancel.argtypes = [ctypes.c_uint64]
        lib.baml_lib_cancel.restype = ctypes.c_int32
        lib.baml_lib_wake_fd.argtypes = []
        lib.baml_lib_wake_fd.restype = ctypes.c_int32
        lib.baml_lib_next_event.argtypes = [ctypes.POINTER(_Event), u8p, sz]
        lib.baml_lib_next_event.restype = ctypes.c_int32
        lib.baml_lib_reply_sync.argtypes = [
            ctypes.c_uint64,
            ctypes.c_uint32,
            u8p,
            sz,
            u8p,
            sz,
            ctypes.POINTER(_Result),
        ]
        lib.baml_lib_reply_sync.restype = ctypes.c_int32
        lib.baml_lib_host_reply.argtypes = [ctypes.c_uint64, ctypes.c_uint32, u8p, sz]
        lib.baml_lib_host_reply.restype = ctypes.c_int32
        lib.baml_lib_release.argtypes = [ctypes.c_uint64]
        lib.baml_lib_release.restype = ctypes.c_int32
        sysop_complete = getattr(lib, "baml_lib_sysop_complete", None)
        if sysop_complete is not None:
            sysop_complete.argtypes = [ctypes.c_uint32, ctypes.c_uint32, u8p, sz]
            sysop_complete.restype = ctypes.c_int32

        # Bridge3 v7 C ABI bindings (all release the GIL via ctypes.CDLL).
        u8, u32, u64, i32 = ctypes.c_uint8, ctypes.c_uint32, ctypes.c_uint64, ctypes.c_int32
        pu8, pu32, pu64, psz = ctypes.POINTER(u8), ctypes.POINTER(u32), ctypes.POINTER(u64), ctypes.POINTER(sz)
        self._bind_opt_sym(lib, "baml_lib_interface_digest", [u8p, sz], sz)
        self._bind_opt_sym(lib, "baml_lib_stats", [u8p, sz], sz)
        self._bind_opt_sym(lib, "baml_lib_last_error", [u8p, sz], sz)
        self._bind_opt_sym(lib, "baml_lib_alloc", [u32, u8p, sz, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_alloc_typed", [u8p, sz, u8p, sz, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_repr", [u64, u8p, sz, psz, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_field_get", [u64, u32, u32, u8p, sz, psz, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_field_set", [u64, u32, u32, u8p, sz], i32)
        self._bind_opt_sym(lib, "baml_lib_list_len", [u64, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_list_get", [u64, u64, u8p, sz, psz, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_list_set", [u64, u64, u8p, sz], i32)
        self._bind_opt_sym(lib, "baml_lib_list_push", [u64, u8p, sz], i32)
        self._bind_opt_sym(lib, "baml_lib_list_pop", [u64, u8p, sz, psz, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_list_insert", [u64, u64, u8p, sz], i32)
        self._bind_opt_sym(lib, "baml_lib_list_remove", [u64, u64, u8p, sz, psz, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_list_slice", [u64, u64, u64, u8p, sz, psz, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_list_clear", [u64], i32)
        self._bind_opt_sym(lib, "baml_lib_map_len", [u64, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_map_has", [u64, u8p, sz, pu8], i32)
        self._bind_opt_sym(lib, "baml_lib_map_get", [u64, u8p, sz, pu8, u8p, sz, psz, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_map_set", [u64, u8p, sz, u8p, sz], i32)
        self._bind_opt_sym(lib, "baml_lib_map_delete", [u64, u8p, sz, pu8, u8p, sz, psz, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_map_keys", [u64, u8p, sz, psz, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_map_entries", [u64, u8p, sz, psz, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_map_clear", [u64], i32)
        self._bind_opt_sym(lib, "baml_lib_tuple_len", [u64, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_tuple_get", [u64, u64, u8p, sz, psz, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_future_await", [u64, u32, u64, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_future_cancel", [u64, pu8], i32)
        self._bind_opt_sym(lib, "baml_lib_handle_same", [u64, u64, pu8], i32)
        self._bind_opt_sym(lib, "baml_lib_handle_type_id", [u64, pu32], i32)
        self._bind_opt_sym(lib, "baml_lib_handle_type", [u64, u8p, sz, psz, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_handle_is_type", [u64, u8p, sz, pu8], i32)
        self._bind_opt_sym(lib, "baml_lib_realized_type", [u32, u8p, sz, psz, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_handle_kind", [u64, pu8], i32)
        self._bind_opt_sym(lib, "baml_lib_handle_retain", [u64], i32)
        self._bind_opt_sym(lib, "baml_lib_handle_downgrade", [u64, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_handle_upgrade", [u64, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_handle_weak_release", [u64], i32)

        cfg = _Config(
            ctypes.sizeof(_Config),
            workers,
            max_calls,
            sysop_flags,
            sysop_policy_mask,
            env_json,
            len(env_json) if env_json is not None else 0,
        )
        err, n = ctypes.create_string_buffer(4096), sz()
        rc = lib.baml_lib_init(ctypes.byref(cfg), err, 4096, ctypes.byref(n))
        if rc == _ALREADY:
            # Another SDK in this process loaded the same library file (dlopen
            # hands back the same instance). Two event pumps on one wake
            # descriptor would take each other's events, so refuse.
            raise RuntimeError(
                f"the BAML library {path} is already initialized in this process: by another "
                "generated package, by this package imported under another name or reloaded, or "
                "by another host; load each library file once, from one package"
            )
        if rc != _OK:
            msg = err.raw[: min(n.value, 4096)].decode(errors="replace")
            raise RuntimeError(f"BAML library {path} failed to start ({rc}): {msg}")
        size = lib.baml_lib_describe(None, 0)
        doc = ctypes.create_string_buffer(size)
        lib.baml_lib_describe(doc, size)
        self.describe = json.loads(doc.raw[:size])
        if self.describe.get("format") != _FORMAT:
            raise RuntimeError(
                f"the BAML library {path} uses byte format {self.describe.get('format')}; "
                f"this SDK reads format {_FORMAT}: regenerate the SDK with the matching BAML"
            )

        self.lib = lib
        self.path = path
        self._call_sync = lib.baml_lib_call_sync
        self._cffi = _load_cffi(path)
        self._call = lib.baml_lib_call
        self._cancel = lib.baml_lib_cancel
        self._take = lib.baml_lib_take
        self._next_event = lib.baml_lib_next_event
        self.fd = lib.baml_lib_wake_fd()
        self.slots = [_Slot() for _ in range(4)]
        self.pending = {}  # call id -> Future
        self.early = {}  # call id -> (status, bytes), finished before it was registered
        self.lock = threading.RLock()
        self.drain_lock = threading.Lock()
        self.ev = _Event()
        self.pev = ctypes.pointer(self.ev)
        self.evbuf = ctypes.create_string_buffer(4096)
        self.loops = weakref.WeakSet()
        # call id -> (result decoder, pinned handles) of calls whose waiter
        # gave up: the result is decoded and dropped when it arrives.
        self.abandoned = {}
        self.decoders = {}  # call id -> result decoder, while it runs
        # The order of decoding (see `_open`).
        self.dseq = 0
        self.open_seqs = {}
        self.deferred_drops = []
        # Daemon threads for host calls of calls that returned (`_submit`).
        self.pool = None
        self.pool_threads = 0
        self.pool_idle = 0
        self.pool_queued = 0
        self.call_task_adds = 0
        self._reply_sync = lib.baml_lib_reply_sync
        self._host_reply = lib.baml_lib_host_reply
        self._sysop_complete = sysop_complete
        self._sysop_handlers = sysop_handlers
        self._http_lock = threading.Lock()
        self._http_ops = {}
        self.release = lib.baml_lib_release
        self.host_fns = {}  # host function id -> _HostFn
        # Host values (`baml.host.Value`): token -> [Python object, number of
        # times sent and not yet dropped by the library].
        self.host_values = {}
        # call id -> dict[id(task), task] of asyncio tasks running its host
        # calls, cancelled with it (and kept alive until they end). Keyed by
        # built-in identity so custom task `__hash__`/`__eq__` never runs under
        # `self.lock`.
        self.call_tasks = {}
        self._prune_event = threading.Event()
        self._prune_thread = None
        self.host_lock = threading.RLock()
        self.pump_thread = None
        # call id -> (event loop, context) of each async call in flight: a
        # host call runs on the loop, in a copy of the context, of the call
        # that is running it (not of the call that passed the function).
        self.running = {}
        # Host-call tasks this runtime cancelled (with their call).
        self._cancelled_tasks = weakref.WeakSet()
        if self._sysop_handlers:
            self._ensure_pump_thread()

        self.codecs = codecs
        self.class_qn = {}  # host class/enum -> describe name
        self.types = self.describe["types"]
        self.enum_vals = {}  # type id -> tuple of host enum members
        self.names = {}  # describe name -> host class / enum (lazy)
        self.host_names = None  # host class / enum -> describe name (lazy)
        self.type_by_name = {}  # describe name -> describe type
        self.bad = {}  # describe name of a class or enum -> what differs
        self.fn_types = {}  # FnSpec -> describe function type
        self.fn_results = {}  # FnSpec -> _FnResult
        self.fn_specs_by_key = {}  # ckey -> FnSpec
        self.throws_by_fid = {f["id"]: f.get("throws") for f in self.describe["functions"]}
        # Per-SDK-instance Bridge3 state (never process-global).
        self._intern_lock = threading.RLock()
        self._intern = weakref.WeakValueDictionary()
        self._rt_lock = threading.RLock()
        self._realized_types = {}  # realized_type_id -> decoded RealizedTy dict
        self._realized_descs = {}  # realized_type_id -> translated describe codec dict
        self._is_type_cache = {}  # (rtid, type_json_bytes) -> bool
        self.ref_class_by_tid = {}
        self.ref_class_by_qn = {}
        self._iface_by_tid = {}
        self._iface_by_qn = {}
        self._impls = {}
        self._iface_requires = {}
        self.func_param_types = []
        self.func_ref_decoders = []
        self.func_desc_by_fi = []
        self.interface_digest = self._read_interface_digest()
        self._bind(codecs)

    @staticmethod
    def _bind_opt_sym(lib, name, argtypes, restype):
        fn = getattr(lib, name, None)
        if fn is not None:
            fn.argtypes = argtypes
            fn.restype = restype
        return fn

    def _read_interface_digest(self):
        fn = getattr(self.lib, "baml_lib_interface_digest", None)
        if fn is None:
            return ""
        n = fn(None, 0)
        if n <= 0:
            return ""
        buf = ctypes.create_string_buffer(n)
        fn(buf, n)
        return buf.raw[:n].hex()

    # -- binding the generated codecs to this build of the library -------------

    def _bind(self, c):
        """Binds generated program metadata to this build of the library. A
        class, enum or function whose shape differs from the SDK's is marked
        bad so functions reaching it fail cleanly while the rest works."""
        by_name = {t["qualified_name"]: t for t in self.types}
        funcs = {}
        for f in self.describe["functions"]:
            owner = f.get("method_of")
            if "interface" in f:
                funcs[f["name"]] = f
            elif owner is not None and owner < len(self.types):
                funcs[self.types[owner]["qualified_name"] + "." + f["name"].rpartition(".")[2]] = f
            else:
                funcs[f["name"]] = f
        self.fn_types, self.fn_results, self.fn_specs_by_key = {}, {}, {}
        self._realized_types.clear()
        self._realized_descs.clear()
        self._is_type_cache.clear()
        if c.FUNCS and not any(name in funcs for name in c.FUNCS):
            raise RuntimeError(
                f"the BAML library {self.path} was not built from this program: "
                "it exports none of the SDK's functions"
            )
        self.fids, self.why = [], []
        index = {}
        for i, (name, arity) in enumerate(zip(c.FUNCS, c.FUNC_ARITY)):
            index[name] = i
            f = funcs.get(name)
            if f is None:
                self.fids.append(-1)
                self.why.append(
                    f"the library {os.path.basename(self.path)} does not export it "
                    "(the pack left it out, or it did not compile natively)"
                )
            elif len(f["params"]) != arity:
                self.fids.append(-1)
                self.why.append(_STALE + f"it takes {len(f['params'])} parameters in the library, {arity} in the SDK")
            else:
                self.fids.append(f["id"])
                self.why.append("")
        shapes = json.loads(c.SHAPES)
        self.type_by_name = by_name
        self._load_interface_metadata(shapes)
        self.host_names = None
        self.bad = {}
        for qn, keys in shapes["classes"]:
            t = by_name.get(qn)
            if t is None:
                continue
            got = [self.ckey(f["type"]) for f in t.get("fields", ())]
            if t.get("kind") != "class" or got != keys:
                self.bad[qn] = f"class {qn} has fields {got} in the library and {keys} in the SDK"
        c._bind_classes(self, by_name)
        self._close_bad()
        for name, pnames, pkeys, rkey, reach in shapes["functions"]:
            f = funcs.get(name)
            i = index.get(name)
            if f is None or i is None or self.fids[i] < 0:
                continue
            got_names = [p["name"] for p in f["params"]]
            got_keys = [self.ckey(p["type"]) for p in f["params"]]
            got_ret = self.ckey(f["returns"])
            why = None
            if got_names != pnames:
                why = f"its parameters are {got_names} in the library and {pnames} in the SDK"
            elif got_keys != pkeys or got_ret != rkey:
                why = f"its signature is {got_keys} -> {got_ret} in the library and {pkeys} -> {rkey} in the SDK"
            else:
                why = next((self.bad[q] for q in reach if q in self.bad), None)
            if why is not None:
                self.fids[i] = -1
                self.why[i] = _STALE + why
        # Bind Bridge3 handle classes & interfaces and per-function flat slot decoders & param types.
        self.ref_class_by_tid = {}
        self.ref_class_by_qn = {}
        self._iface_by_tid = {}
        self._iface_by_qn = {}
        ref_map = dict(getattr(c, "REF_CLASSES", None) or {})
        iface_map = dict(getattr(c, "INTERFACE_CLASSES", None) or {})
        import importlib as _il
        for qn, (mod_path, attr_name, _fqn) in getattr(c, "NAMES", {}).items():
            t = by_name.get(qn)
            if t is None:
                continue
            tk = t.get("kind")
            if tk == "class" and qn not in ref_map:
                try:
                    mod = _il.import_module(mod_path)
                    rcls = getattr(mod, attr_name, None)
                    if isinstance(rcls, type) and issubclass(rcls, BamlRef) and not issubclass(rcls, BamlInterface):
                        ref_map[qn] = rcls
                except Exception:
                    pass
            elif tk == "interface" and qn not in iface_map:
                try:
                    mod = _il.import_module(mod_path)
                    icls = getattr(mod, attr_name, None)
                    if isinstance(icls, type) and issubclass(icls, BamlInterface):
                        iface_map[qn] = icls
                except Exception:
                    pass
        for qn, ref_cls in ref_map.items():
            t = by_name.get(qn)
            if t is not None and t.get("kind") == "class":
                tid = t["id"]
                self.ref_class_by_tid[tid] = ref_cls
                self.ref_class_by_qn[qn] = ref_cls
                self.class_qn.setdefault(ref_cls, qn)
                ref_cls._baml_type_id = tid
                ref_cls._baml_fields_desc = tuple(t.get("fields", ()))
                ref_cls._baml_field_index = {fd["name"]: idx for idx, fd in enumerate(ref_cls._baml_fields_desc)}
        for qn, iface_cls in iface_map.items():
            t = by_name.get(qn)
            if t is not None and t.get("kind") == "interface":
                tid = t["id"]
                self._iface_by_tid[tid] = iface_cls
                self._iface_by_qn[qn] = iface_cls
                self.class_qn.setdefault(iface_cls, qn)
                iface_cls._baml_type_id = tid
                iface_cls._baml_fields_desc = tuple(t.get("fields", ()))
                iface_cls._baml_field_index = {fd["name"]: idx for idx, fd in enumerate(iface_cls._baml_fields_desc)}
        self.func_desc_by_fi = [funcs.get(name) for name in c.FUNCS]
        self.func_param_types = [
            tuple(p["type"] for p in f["params"]) if f is not None else ()
            for f in self.func_desc_by_fi
        ]
        self.func_ref_decoders = [
            self.build_slot_decoder(f["returns"], f.get("throws"), c.FUNCS[i])
            if (f is not None and self.fids[i] >= 0)
            else None
            for i, f in enumerate(self.func_desc_by_fi)
        ]
        # Published last: a function is usable once every table is bound.
        for i, fid in enumerate(self.fids):
            c._OK[i] = fid >= 0

    def _close_bad(self):
        """A class is bad when anything its fields reach is bad."""

        def reach(t, out):
            k = t.get("kind")
            if k in ("class", "enum"):
                ref = self.types[t["id"]] if "id" in t else None
                qn = ref.get("qualified_name") if ref else t.get("name")
                if qn:
                    out.add(qn)
            elif k in ("optional", "list"):
                reach(t["of"], out)
            elif k == "map":
                reach(t["key"], out)
                reach(t["value"], out)
            elif k == "tuple":
                for x in t.get("items", ()):
                    reach(x, out)
            elif k == "union":
                for x in t.get("members", ()):
                    reach(x, out)

        direct = {}
        for t in self.types:
            if t.get("kind") == "class":
                out = set()
                for f in t.get("fields", ()):
                    reach(f["type"], out)
                direct[t["qualified_name"]] = out
        changed = True
        while changed:
            changed = False
            for qn, refs in direct.items():
                if qn in self.bad:
                    continue
                r = next((r for r in refs if r in self.bad), None)
                if r is not None:
                    self.bad[qn] = f"class {qn} reaches {r}, which differs: {self.bad[r]}"
                    changed = True

    def check_class(self, by_name, qn, fields):
        t = by_name.get(qn)
        if t is None:
            return None
        got = tuple(f["name"] for f in t.get("fields", ()))
        if t.get("kind") != "class" or got != fields:
            self.bad[qn] = f"class {qn} has fields {got} in the library and {fields} in the SDK"
        return None if qn in self.bad else t["id"]

    def check_enum(self, by_name, qn, variants):
        t = by_name.get(qn)
        if t is None:
            return None
        got = tuple(t.get("variants", ()))
        if t.get("kind") != "enum" or got != variants:
            self.bad[qn] = f"enum {qn} has variants {got} in the library and {variants} in the SDK"
            return None
        return t["id"]

    def ckey(self, t):
        """`NTy::key` from a describe type: full depth, literal values, a union
        as the sorted set of its (flat) member keys, `opt(...)` when it admits
        null."""
        k = t.get("kind")
        if k == "union":
            return "union(" + "|".join(sorted({self.ckey(m) for m in t["members"]})) + ")"
        if k == "optional":
            return f"opt({self.ckey(t['of'])})"
        if k == "list":
            return f"list({self.ckey(t['of'])})"
        if k == "map":
            return f"map({self.ckey(t['key'])},{self.ckey(t['value'])})"
        if k == "tuple":
            return "tuple(" + ",".join(self.ckey(x) for x in t["items"]) + ")"
        if k in ("class", "enum"):
            tid = t.get("id")
            qn = self.types[tid]["qualified_name"] if tid is not None else t.get("name", "")
            return f"{k}:{qn}"
        if k == "literal":
            v = t["value"]
            if t.get("bigint"):
                return f"lit:{v}n"
            if isinstance(v, float):
                if v.is_integer() and abs(v) < 2**53:
                    return f"lit:{int(v)}"
                return f"lit:{v!r}"
            return "lit:" + json.dumps(v, ensure_ascii=False)
        if k == "interface":
            tid = t.get("id")
            qn = self.types[tid]["qualified_name"] if tid is not None and tid < len(self.types) else t.get("qualified_name", t.get("name", ""))
            args = t.get("args") or ()
            assoc = t.get("associated_types") or ()
            if not args and not assoc:
                return f"interface:{qn}"
            parts = [self.ckey(a) for a in args]
            if isinstance(assoc, dict):
                for ak in sorted(assoc):
                    parts.append(f"{ak}={self.ckey(assoc[ak])}")
            elif isinstance(assoc, (list, tuple)):
                pairs = []
                for entry in assoc:
                    if isinstance(entry, (list, tuple)) and len(entry) >= 2:
                        pairs.append((str(entry[0]), entry[1]))
                    elif isinstance(entry, dict) and "name" in entry:
                        aty = entry.get("type", entry.get("ty"))
                        if aty is not None:
                            pairs.append((str(entry["name"]), aty))
                for ak, av in sorted(pairs, key=lambda kv: kv[0]):
                    parts.append(f"{ak}={self.ckey(av)}")
            return f"interface:{qn}<{','.join(parts)}>"
        if k == "never":
            return "null"
        if k == "future":
            return f"future({self.ckey(t['of'])})!{self.ckey(t['throws'])}"
        if k == "function" and "params" not in t and isinstance(t.get("signature"), dict):
            # Inside another value, the parts are under `signature`.
            t = {"kind": "function", **t["signature"]}
        if k == "function" and "params" in t:
            # A function type in full.
            ps = ",".join(self.ckey(x) for x in t["params"])
            return f"fn({ps})->{self.ckey(t['returns'])}!{self.ckey(t['throws'])}"
        return k

    # -- host classes for self-described values --------------------------------

    def host_type(self, qn):
        try:
            return self.names[qn]
        except KeyError:
            pass
        entry = self.codecs.NAMES.get(qn)
        cls = None
        if entry is not None:
            import importlib

            try:
                cls = getattr(importlib.import_module(entry[0]), entry[1])
            except Exception:
                cls = None
        self.names[qn] = cls
        if cls is not None:
            # So a thrown or panicked instance of it names its class.
            self.class_qn.setdefault(cls, qn)
        return cls

    def fqn(self, qn):
        entry = self.codecs.NAMES.get(qn)
        return entry[2] if entry is not None else qn

    def instance_by_name(self, qn, fields):
        cls = self.host_type(qn)
        if cls is not None and isinstance(cls, type) and issubclass(cls, BamlRef):
            try:
                return cls._alloc_from_mapping(fields)
            except Exception:
                pass
        return NativeObject(self.fqn(qn), fields)

    def name_of_host(self, cls):
        """The describe name of a generated class or enum, from its host type."""
        origin = typing.get_origin(cls)
        if origin is not None:
            cls = origin
        try:
            baml_qn = getattr(cls, "_baml_qn", None)
        except Exception:
            baml_qn = None
        if baml_qn is not None:
            return baml_qn
        qn = self.class_qn.get(cls)
        if qn is not None:
            return qn
        m = self.host_names
        if m is None:
            m = {}
            for t in self.types:
                tqn = t.get("qualified_name")
                if tqn in self.codecs.NAMES:
                    h = self.host_type(tqn)
                    if h is not None:
                        m.setdefault(h, tqn)
            self.host_names = m
        return m.get(cls)

    def enum_value(self, tid, idx):
        vals = self.enum_vals.get(tid)
        if vals is not None:
            return vals[idx]
        t = self.types[tid]
        return self.enum_by_name(t["qualified_name"], t["variants"][idx])

    def enum_by_name(self, qn, variant):
        cls = self.host_type(qn)
        if cls is not None:
            try:
                return cls[variant]
            except Exception:
                try:
                    return cls(variant)
                except Exception:
                    pass
        return variant

    def cancelled_value(self, message):
        """A `baml.panics.Cancelled` value, as today's SDK carries it."""
        return self.instance_by_name("baml.panics.Cancelled", {"message": message})

    # -- calls -------------------------------------------------------------------

    broken = None

    def fail_all(self, why):
        """The event pump cannot go on: fail every waiting call, and every
        later call at once, instead of letting them hang. Says why, once."""
        first = self.broken is None
        self.broken = why
        if first:
            try:
                print(f"baml: the BAML library cannot be used any more: {why}", file=sys.stderr)
            except Exception:  # noqa: BLE001
                pass
        with self.lock:
            pending, self.pending = self.pending, {}
        for target in pending.values():
            err = RuntimeError(f"the BAML library cannot be used: {why}")
            if isinstance(target, _SyncWaiter):
                target.set_exception(err)
                continue
            try:
                target.get_loop().call_soon_threadsafe(_set_exception, target, err)
            except RuntimeError:
                pass

    def unavailable(self, fi, fqn):
        raise NativeUnavailableError(f"`{fqn}` is not available on the native back end: {self.why[fi]}")

    # -- Bridge3 v6 handle runtime ------------------------------------------------

    def _last_error(self):
        fn = getattr(self.lib, "baml_lib_last_error", None)
        if fn is None:
            return ""
        n = fn(None, 0)
        if n <= 0:
            return ""
        buf = ctypes.create_string_buffer(n)
        got = fn(buf, n)
        if got <= 0:
            return ""
        raw = buf.raw[: min(got, n)].decode("utf-8", errors="replace")
        try:
            doc = json.loads(raw)
            return doc.get("message") or raw
        except Exception:
            return raw

    def _raise_rc(self, rc, hid=None):
        msg = self._last_error()
        if rc == _UNKNOWN_HANDLE:
            raise ReleasedHandleError(msg or f"handle {hid:#x} was released" if hid is not None else "handle was released")
        if rc == -1:
            raise ReleasedHandleError(msg or "the BAML library is not initialized or has shut down")
        if rc == _ERR_TYPE_MISMATCH:
            raise TypeMismatchError(msg or "type mismatch")
        if rc == _ERR_INDEX_OUT_OF_BOUNDS:
            raise IndexError(msg or "index out of bounds")
        if rc == _ERR_KEY_NOT_FOUND:
            raise KeyError(msg or "key not found")
        if rc == _ERR_FIELD_NOT_FOUND:
            raise FieldNotFoundError(msg or "field not found")
        if rc == _ERR_INVALID_OPERATION:
            raise BamlError(msg or "invalid handle operation")
        raise BamlError(msg or f"native handle operation failed ({rc})")

    def _run_staged(self, fn, hid=None):
        if self.broken:
            raise RuntimeError(f"the BAML library cannot be used: {self.broken}")
        buf = ctypes.create_string_buffer(4096)
        out_len = ctypes.c_size_t(0)
        take_id = ctypes.c_uint64(0)
        rc = fn(buf, 4096, ctypes.byref(out_len), ctypes.byref(take_id))
        if rc == _OK:
            return buf.raw[: out_len.value]
        if rc == _TOO_SMALL:
            n = out_len.value
            big = ctypes.create_string_buffer(n)
            got = ctypes.c_size_t(0)
            rc2 = self._take(take_id.value, big, n, ctypes.byref(got))
            if rc2 != _OK:
                self._raise_rc(rc2, hid)
            return big.raw[: got.value]
        self._raise_rc(rc, hid)

    def abi_info(self):
        caps = list(self.describe.get("capabilities", ()))
        return {
            "format": self.describe.get("format", _FORMAT),
            "capabilities": caps,
            "handles": "handles" in caps,
            "interface_digest": self.interface_digest,
        }

    def stats(self):
        fn = getattr(self.lib, "baml_lib_stats", None)
        if fn is None:
            return {}
        n = fn(None, 0)
        if n <= 0:
            return {}
        buf = ctypes.create_string_buffer(n)
        fn(buf, n)
        return json.loads(buf.raw[:n].decode("utf-8", errors="replace"))

    def handle_is_type(self, hid, rtid, desc_ty) -> bool:
        """Checks whether live handle `hid` satisfies describe type `desc_ty`
        (including interface conformance), session-cached by `(rtid, type_json)`."""
        fn = getattr(self.lib, "baml_lib_handle_is_type", None)
        if fn is None or hid == 0:
            return False
        tj = json.dumps(desc_ty, sort_keys=True).encode("utf-8")
        if rtid != 0xFFFFFFFF:
            key = (rtid, tj)
            hit = self._is_type_cache.get(key)
            if hit is not None:
                return hit
        out = ctypes.c_uint8(0)
        rc = fn(hid, tj, len(tj), ctypes.byref(out))
        if rc != _OK:
            return False
        matched = bool(out.value)
        if rtid != 0xFFFFFFFF:
            with self._rt_lock:
                self._is_type_cache[(rtid, tj)] = matched
        return matched

    def _fetch_realized_type(self, rtid):
        fn = getattr(self.lib, "baml_lib_realized_type", None)
        if fn is None or rtid == 0xFFFFFFFF:
            return None
        return self._run_staged(lambda b, cap, ln, tk: fn(rtid, b, cap, ln, tk))

    def _fetch_handle_type(self, hid):
        fn = getattr(self.lib, "baml_lib_handle_type", None)
        if fn is None:
            return None
        return self._run_staged(lambda b, cap, ln, tk: fn(hid, b, cap, ln, tk), hid)

    def _get_realized_type(self, rtid, hid=None):
        """Resolves a handle's canonical `RealizedTy` dict, cached O(1) by
        `rtid` (`realized_type_id`). Returns `None` if neither ABI symbol is
        available (e.g. legacy mock)."""
        if rtid != 0xFFFFFFFF:
            hit = self._realized_types.get(rtid)
            if hit is not None:
                return hit
        raw = None
        if rtid != 0xFFFFFFFF:
            try:
                raw = self._fetch_realized_type(rtid)
            except Exception:
                raw = None
        if raw is None and hid is not None:
            raw = self._fetch_handle_type(hid)
        if raw is None:
            return None
        rt = _decode_realized_ty(raw)
        if rtid != 0xFFFFFFFF:
            with self._rt_lock:
                self._realized_types.setdefault(rtid, rt)
                rt = self._realized_types[rtid]
        return rt

    def _get_realized_desc(self, rtid, actual):
        """Translates `actual` (`RealizedTy` dict) into the runtime's internal
        codec descriptor, cached O(1) by `rtid`."""
        if rtid != 0xFFFFFFFF:
            hit = self._realized_descs.get(rtid)
            if hit is not None:
                return hit
        desc = _realized_ty_to_desc(actual, self)
        if rtid != 0xFFFFFFFF:
            with self._rt_lock:
                self._realized_descs.setdefault(rtid, desc)
                desc = self._realized_descs[rtid]
        return desc

    def intern_proxy(self, hid, factory):
        """Per-`_State` true 1:1 proxy interning keyed strictly on `hid` alone.

        One live `bex2_heap` object maps to strictly one Python wrapper
        (`a is b`) regardless of static view (`Person`, `Named`, union, or
        `unknown`). On cache hit, immediately releases the duplicate C ABI
        refcount outside `_intern_lock`.
        """
        duplicate = False
        with self._intern_lock:
            existing = self._intern.get(hid)
            if existing is not None and not existing._baml_released:
                duplicate = True
                proxy = existing
            else:
                proxy = factory(self, hid)
                self._intern[hid] = proxy
        if duplicate and not _exiting and not self.broken:
            self.release(hid)
        return proxy

    def _fn_spec_for_desc(self, t, param_names=None, param_opt=None):
        if t is None:
            return _UNTYPED_FN
        ft = {"kind": "function", **t["signature"]} if ("params" not in t and isinstance(t.get("signature"), dict)) else t
        if "params" not in ft:
            return _UNTYPED_FN
        key = self.ckey(ft)
        if param_names is None:
            param_names = ft.get("_param_names")
        if param_opt is None:
            param_opt = ft.get("_param_optional")
        if param_names is None or all(n is None for n in param_names):
            fallback_names = getattr(self.codecs, "FN_PARAM_NAMES", {}).get(key)
            if fallback_names is not None:
                param_names = fallback_names
            elif param_names is None:
                param_names = tuple(None for _ in range(len(ft.get("params", ()))))
        if not param_opt:
            param_opt = getattr(self.codecs, "FN_PARAM_OPTIONAL", {}).get(key, ())
        cache_key = (key, param_names, param_opt)
        spec = self.fn_specs_by_key.get(cache_key)
        if spec is None:
            spec = FnSpec(param_names, key, optional=param_opt)
            self.fn_specs_by_key[cache_key] = spec
            self.fn_types[spec] = ft
        return spec

    def _fn_spec_for_realized_ty(self, actual, desc):
        param_names = tuple(p["name"] for p in actual["params"])
        param_opt = tuple(p["mode"] == "optional" for p in actual["params"])
        return self._fn_spec_for_desc(desc, param_names=param_names, param_opt=param_opt)

    def _unwrap_media(self, hid, tid, media_cls):
        try:
            fn = self.lib.baml_lib_field_get
            vals = []
            for idx in range(5):
                fdata = self._run_staged(
                    lambda b, cap, ln, tk, _i=idx: fn(hid, tid, _i, b, cap, ln, tk),
                    hid,
                )
                vals.append(self.decode_slot(fdata, 0, None)[0])
            return media_cls._make(
                url=vals[0],
                raw_bytes=vals[1],
                b64=vals[2],
                mime_type=vals[3],
                name=vals[4],
            )
        finally:
            self.lib.baml_lib_release(hid)

    def _resolve_iface_from_desc(self, t, proxy=None):
        """If describe type `t` (unwrapping `optional`, or matching an interface
        member of a `union`) names a generated `BamlInterface` class, returns
        `(icls, iargs)`; else `None`."""
        if not isinstance(t, dict):
            return None
        tt = t
        while isinstance(tt, dict) and tt.get("kind") == "optional":
            tt = tt.get("of")
        if not isinstance(tt, dict):
            return None
        chosen = None
        if tt.get("kind") == "interface":
            chosen = tt
        elif tt.get("kind") == "union":
            target = proxy._baml_target if isinstance(proxy, _InterfaceProxyMixin) else proxy
            if (
                target is not None
                and isinstance(target, BamlRef)
                and not target._baml_released
                and getattr(getattr(self, "lib", None), "baml_lib_handle_is_type", None) is not None
            ):
                rtid = target._baml_rtid
                if rtid == 0xFFFFFFFF and target._baml_inst_tid is not None and not target._baml_type_args:
                    rtid = target._baml_inst_tid
                for m in tt.get("members") or ():
                    while isinstance(m, dict) and m.get("kind") == "optional":
                        m = m.get("of")
                    if isinstance(m, dict) and m.get("kind") == "interface":
                        if self.handle_is_type(target._baml_hid, rtid, m):
                            chosen = m
                            break
        if chosen is None:
            return None
        itid = chosen.get("id")
        iqn = chosen.get("qualified_name") or (
            self.types[itid]["qualified_name"]
            if itid is not None and itid < len(self.types)
            else None
        )
        icls = self._iface_by_tid.get(itid) if itid is not None else None
        if icls is None and iqn:
            icls = self._iface_by_qn.get(iqn)
        if icls is None:
            return None
        return icls, tuple(chosen.get("args", ()))

    def _apply_iface_view(self, proxy, t):
        """When `t` requests an interface and `proxy` is a bare `BamlRef`
        (unlisted/private class without a registered concrete Python proxy),
        returns a lightweight non-owning interface view over the canonical
        owner so fields & virtual methods work regardless of crossing order."""
        if type(proxy) is not BamlRef and not isinstance(proxy, BamlInterface):
            return proxy
        resolved = self._resolve_iface_from_desc(t, proxy)
        if resolved is None:
            return proxy
        icls, iargs = resolved
        owner = proxy._baml_target if isinstance(proxy, _InterfaceProxyMixin) else proxy
        if type(proxy) is icls and proxy._baml_type_args == iargs:
            return proxy
        return _make_iface_proxy(icls, owner, iargs)

    def wrap_ref_handle(self, hid, kind, rtid, t=None):
        """Deterministically wraps a C ABI handle `(hid, kind, rtid)` purely
        from its concrete `RealizedTy` (cached O(1) by `rtid`), with true
        1:1 wrapper identity keyed on `hid` alone."""
        # Fast path: already interned live handle -> release duplicate refcount.
        with self._intern_lock:
            existing = self._intern.get(hid)
            if existing is not None and not existing._baml_released:
                hit = existing
            else:
                hit = None
        if hit is not None:
            if not _exiting and not self.broken:
                self.release(hid)
            return self._apply_iface_view(hit, t)

        actual = self._get_realized_type(rtid, hid)
        if actual is not None:
            ak = actual["kind"]
            if ak == "class":
                head = actual["head"]
                qn = head["qualified_name"]
                tid = head["describe_type_id"]
                if tid is None and qn:
                    td_by_qn = self.type_by_name.get(qn)
                    if td_by_qn is not None:
                        tid = td_by_qn["id"]
                media_cls = _MEDIA_BY_QN.get(qn)
                if media_cls is not None and tid is not None:
                    return self._unwrap_media(hid, tid, media_cls)
                td = self.types[tid] if (tid is not None and tid < len(self.types)) else None
                if kind == _HANDLE_KIND_OBJECT or (td is not None and td.get("kind") == "opaque"):
                    host_cls = self.host_type(qn) if qn else None
                    if host_cls is not None and issubclass(host_cls, BamlOpaque):
                        return handle_obj(host_cls, hid)
                    return NativeHandle(qn or "object", tid, hid, kind)
                desc = self._get_realized_desc(rtid, actual)
                type_args = tuple(desc.get("args", ())) if desc else ()
                ref_cls = self.ref_class_by_tid.get(tid) if tid is not None else None
                if ref_cls is None and qn:
                    ref_cls = self.ref_class_by_qn.get(qn)
                if ref_cls is not None:
                    return self.intern_proxy(
                        hid,
                        lambda st, h: ref_cls._from_handle(
                            st, h, realized_ty=actual, desc_ty=desc, type_args=type_args, rtid=rtid
                        ),
                    )
                # Unlisted/private class: intern a single canonical bare
                # `BamlRef` owner in `_intern[hid]`, and wrap it in a
                # lightweight non-owning interface view when returned in an
                # interface position.
                owner = self.intern_proxy(
                    hid,
                    lambda st, h: BamlRef._from_raw(
                        st, h, kind, tid, realized_ty=actual, desc_ty=desc, type_args=type_args, rtid=rtid
                    ),
                )
                return self._apply_iface_view(owner, t)
            if ak == "list":
                desc = self._get_realized_desc(rtid, actual)
                elem_t = desc["of"]
                return self.intern_proxy(
                    hid,
                    lambda st, h: ListRef._from_list_handle(
                        st, h, elem_t, realized_ty=actual, desc_ty=desc, rtid=rtid
                    ),
                )
            if ak == "map":
                desc = self._get_realized_desc(rtid, actual)
                return self.intern_proxy(
                    hid,
                    lambda st, h: MapRef._from_map_handle(
                        st, h, desc["key"], desc["value"], realized_ty=actual, desc_ty=desc, rtid=rtid
                    ),
                )
            if ak == "tuple":
                desc = self._get_realized_desc(rtid, actual)
                items_t = tuple(desc["items"])
                return self.intern_proxy(
                    hid,
                    lambda st, h: TupleRef._from_tuple_handle(
                        st, h, items_t, realized_ty=actual, desc_ty=desc, rtid=rtid
                    ),
                )
            if ak == "future":
                desc = self._get_realized_desc(rtid, actual)
                return self.intern_proxy(
                    hid,
                    lambda st, h: FutureRef._from_future_handle(
                        st, h, desc["of"], desc["throws"], realized_ty=actual, desc_ty=desc, rtid=rtid
                    ),
                )
            if ak == "function":
                desc = self._get_realized_desc(rtid, actual)
                spec = self._fn_spec_for_realized_ty(actual, desc)
                return self.intern_proxy(
                    hid,
                    lambda st, h: NativeClosure(spec, h, realized_ty=actual, rtid=rtid, state=st),
                )

        # Graceful fallback when `baml_lib_realized_type` / `baml_lib_handle_type`
        # are absent (e.g. testing against a minimal mock library).
        tid = rtid
        if t is not None and t.get("kind") == "optional":
            t = t["of"]
        if kind == _HANDLE_KIND_INSTANCE:
            if tid < len(self.types):
                td = self.types[tid]
                qn = td["qualified_name"]
                media_cls = _MEDIA_BY_QN.get(qn)
                if media_cls is not None:
                    return self._unwrap_media(hid, tid, media_cls)
            ref_cls = self.ref_class_by_tid.get(tid)
            if ref_cls is not None:
                return self.intern_proxy(hid, lambda st, h: ref_cls._from_handle(st, h, rtid=rtid))
            if tid < len(self.types):
                td = self.types[tid]
                if td.get("kind") == "opaque":
                    qn = td["qualified_name"]
                    host_cls = self.host_type(qn)
                    if host_cls is not None and issubclass(host_cls, BamlOpaque):
                        return handle_obj(host_cls, hid)
                    return NativeHandle(qn, tid, hid, kind)
                owner = self.intern_proxy(hid, lambda st, h: BamlRef._from_raw(st, h, kind, tid, rtid=rtid))
                return self._apply_iface_view(owner, t)
            return NativeHandle("object", None, hid, kind)
        if kind == _HANDLE_KIND_LIST:
            elem_t = t["of"] if (t is not None and t.get("kind") == "list") else None
            return self.intern_proxy(hid, lambda st, h: ListRef._from_list_handle(st, h, elem_t, rtid=rtid))
        if kind == _HANDLE_KIND_MAP:
            key_t = t["key"] if (t is not None and t.get("kind") == "map") else {"kind": "string"}
            val_t = t["value"] if (t is not None and t.get("kind") == "map") else None
            return self.intern_proxy(hid, lambda st, h: MapRef._from_map_handle(st, h, key_t, val_t, rtid=rtid))
        if kind == _HANDLE_KIND_TUPLE:
            items_t = tuple(t.get("items", ())) if (t is not None and t.get("kind") == "tuple") else None
            return self.intern_proxy(hid, lambda st, h: TupleRef._from_tuple_handle(st, h, items_t, rtid=rtid))
        if kind == _HANDLE_KIND_FUTURE:
            ok_t = t.get("of") if (t is not None and t.get("kind") == "future") else None
            err_t = t.get("throws") if (t is not None and t.get("kind") == "future") else None
            return self.intern_proxy(hid, lambda st, h: FutureRef._from_future_handle(st, h, ok_t, err_t, rtid=rtid))
        if kind == _HANDLE_KIND_FUNCTION:
            spec = self._fn_spec_for_desc(t if (t is not None and t.get("kind") == "function") else None)
            return self.intern_proxy(hid, lambda st, h: NativeClosure(spec, h, rtid=rtid, state=st))
        if kind == _HANDLE_KIND_OBJECT:
            if tid != 0xFFFFFFFF and tid < len(self.types):
                qn = self.types[tid]["qualified_name"]
                host_cls = self.host_type(qn)
                if host_cls is not None and issubclass(host_cls, BamlOpaque):
                    return handle_obj(host_cls, hid)
                return NativeHandle(qn, tid, hid, kind)
            return NativeHandle("object", None, hid, kind)
        return NativeHandle("object", None if tid == 0xFFFFFFFF else tid, hid, kind)

    # -- Format v7 flat slot encoder and decoder -------------------------------

    def decode_slot(self, b, p, t=None):
        """Reads ONE flat Format v7 wire slot at `(b, p)` guided by optional
        describe type `t`."""
        tag = b[p]
        p += 1
        if tag == _SLOT_NULL:
            return None, p
        if tag == _SLOT_OMITTED:
            return _OMITTED, p
        if tag == _SLOT_BOOL:
            return b[p] != 0, p + 1
        if tag == _SLOT_INT:
            return _I64u(b, p)[0], p + 8
        if tag == _SLOT_FLOAT:
            return _F64u(b, p)[0], p + 8
        if tag == _SLOT_STRING:
            return d_str(b, p)
        if tag == _SLOT_BYTES:
            return d_bytes(b, p)
        if tag == _SLOT_BIGINT:
            return d_bigint(b, p)
        if tag == _SLOT_ENUM:
            tid, idx = struct.unpack_from("<II", b, p)
            return self.enum_value(tid, idx), p + 8
        if tag == _SLOT_UNLISTED_ENUM:
            enum_name, p = d_str(b, p)
            var_name, p = d_str(b, p)
            return self.enum_by_name(enum_name, var_name), p
        if tag == _SLOT_REF_HANDLE:
            hid = _U64u(b, p)[0]
            kind = b[p + 8]
            rtid = _U32u(b, p + 9)[0]
            return self.wrap_ref_handle(hid, kind, rtid, t), p + 13
        if tag == _SLOT_HOST_VALUE:
            return host_value_of(_U64u(b, p)[0]), p + 8
        if tag == _SLOT_TYPE:
            desc_str, p = d_str(b, p)
            return json.loads(desc_str), p
        if tag == _SLOT_PANIC_RECORD:
            return self._decode_panic_record(b, p)
        raise ValueError(f"unknown Format v7 wire slot tag {tag}")

    def _decode_panic_record(self, b, p):
        class_name, p = d_str(b, p)
        count = _U32u(b, p)[0]
        p += 4
        fields = {}
        for _ in range(count):
            fname, p = d_str(b, p)
            fields[fname], p = self.decode_slot(b, p, None)
        return self.instance_by_name(class_name, fields), p

    def build_slot_decoder(self, ret_t, throws_t=None, fn_name=None):
        ret_pnames = (
            getattr(self.codecs, "FN_RETURN_PARAM_NAMES", {}).get(fn_name)
            if fn_name is not None
            else None
        )

        def _dec(data):
            val = self.decode_slot(data, 0, ret_t)[0]
            if ret_pnames is not None and type(val) is NativeClosure:
                old = val._spec
                old_names = old.names or ()
                if len(ret_pnames) == len(old_names):
                    merged = tuple(
                        r if r is not None else o for r, o in zip(ret_pnames, old_names)
                    )
                else:
                    merged = ret_pnames
                if old.names != merged:
                    new_spec = FnSpec(merged, old.key, optional=old.optional)
                    ft = self.fn_types.get(old)
                    if ft is not None:
                        self.fn_types[new_spec] = ft
                    val._spec = new_spec
            return val

        if throws_t is not None:
            setattr(_dec, "throws", throws_t)
        return _dec

    def _load_interface_metadata(self, shapes):
        """Loads class->interface impl tables and interface `requires` edges
        from `SHAPES`, supplemented by `describe["functions"]` `implements`
        entries for unlisted/dynamic classes."""
        impls = {}
        seen = {}
        for cls_qn, entries in (shapes.get("impls") or {}).items():
            bucket = impls.setdefault(cls_qn, [])
            sbucket = seen.setdefault(cls_qn, set())
            for iqn, for_args, iface_args in entries:
                f_hyd = [self._hydrate_desc(a) for a in for_args]
                i_hyd = [self._hydrate_desc(a) for a in iface_args]
                key = json.dumps(
                    [iqn, _norm_t(self, f_hyd), _norm_t(self, i_hyd)], sort_keys=True
                )
                if key not in sbucket:
                    sbucket.add(key)
                    bucket.append((iqn, f_hyd, i_hyd))
        for f in self.describe.get("functions") or ():
            iface_node = f.get("interface")
            cls_tid = f.get("class")
            if iface_node is None or cls_tid is None or cls_tid >= len(self.types):
                continue
            cls_qn = self.types[cls_tid]["qualified_name"]
            iqn = self._resolve_desc_qn(iface_node)
            if not iqn:
                continue
            iface_args = [self._hydrate_desc(a) for a in (iface_node.get("args") or ())]
            params = f.get("params") or ()
            if (
                params
                and params[0].get("name") == "self"
                and isinstance(params[0].get("type"), dict)
                and params[0]["type"].get("kind") == "class"
            ):
                for_args = [self._hydrate_desc(a) for a in (params[0]["type"].get("args") or ())]
            else:
                n_tp = self.types[cls_tid].get("type_params", 0)
                for_args = [{"kind": "erased", "type_param": i} for i in range(n_tp)]
            bucket = impls.setdefault(cls_qn, [])
            sbucket = seen.setdefault(cls_qn, set())
            key = json.dumps(
                [iqn, _norm_t(self, for_args), _norm_t(self, iface_args)], sort_keys=True
            )
            if key not in sbucket:
                sbucket.add(key)
                bucket.append((iqn, for_args, iface_args))
        iface_requires = {}
        for iqn, reqs in (shapes.get("iface_requires") or {}).items():
            iface_requires[iqn] = [
                (req_qn, [self._hydrate_desc(a) for a in req_args]) for req_qn, req_args in reqs
            ]
        self._impls = impls
        self._iface_requires = iface_requires

    def _resolve_desc_qn(self, node):
        if not isinstance(node, dict):
            return None
        qn = node.get("qualified_name")
        if qn is not None:
            return qn
        tid = node.get("id")
        if tid is not None and tid < len(self.types):
            return self.types[tid]["qualified_name"]
        return node.get("name")

    def _hydrate_desc(self, t):
        if isinstance(t, dict):
            out = {k: self._hydrate_desc(v) for k, v in t.items()}
            k = out.get("kind")
            if k in ("class", "enum", "interface"):
                if "id" not in out:
                    qn = out.get("qualified_name")
                    if qn is not None:
                        entry = self.type_by_name.get(qn)
                        if entry is not None:
                            out["id"] = entry["id"]
                elif "qualified_name" not in out and out["id"] < len(self.types):
                    out["qualified_name"] = self.types[out["id"]]["qualified_name"]
                if k == "enum" and isinstance(out.get("variant"), str) and "id" in out:
                    tid = out["id"]
                    if tid < len(self.types):
                        variants = self.types[tid].get("variants", ())
                        if out["variant"] in variants:
                            out["variant"] = variants.index(out["variant"])
            return _normalize_desc_t(out)
        if isinstance(t, list):
            return [self._hydrate_desc(x) for x in t]
        return t

    def _desc_eq_exact(self, a, b):
        """Exact invariant structural descriptor equality (no wildcarding for
        `interface`, `unknown`, `alias`, or `erased`). Used for generic class
        narrowing (`isinstance(obj, Box[T])`, `as_concrete(Box[T])`)."""
        if a is None or b is None:
            return a is b
        a = _normalize_desc_t(a)
        b = _normalize_desc_t(b)
        ak = a.get("kind")
        bk = b.get("kind")
        if ak != bk:
            return False
        if ak in ("class", "interface"):
            aid, bid = a.get("id"), b.get("id")
            if aid is not None and bid is not None:
                if aid != bid:
                    return False
            elif self._resolve_desc_qn(a) != self._resolve_desc_qn(b):
                return False
            a_args = a.get("args") or ()
            b_args = b.get("args") or ()
            if len(a_args) != len(b_args) or not all(
                self._desc_eq_exact(x, y) for x, y in zip(a_args, b_args, strict=True)
            ):
                return False
            if ak == "interface":
                a_assoc = dict(a.get("associated_types") or ())
                b_assoc = dict(b.get("associated_types") or ())
                if set(a_assoc) != set(b_assoc):
                    return False
                if not all(self._desc_eq_exact(a_assoc[k], b_assoc[k]) for k in a_assoc):
                    return False
            return True
        if ak == "enum":
            aid, bid = a.get("id"), b.get("id")
            if aid is not None and bid is not None:
                if aid != bid:
                    return False
            elif self._resolve_desc_qn(a) != self._resolve_desc_qn(b):
                return False
            return a.get("variant") == b.get("variant")
        if ak in ("list", "optional"):
            return self._desc_eq_exact(a.get("of"), b.get("of"))
        if ak == "map":
            return self._desc_eq_exact(a.get("key"), b.get("key")) and self._desc_eq_exact(
                a.get("value"), b.get("value")
            )
        if ak == "tuple":
            ai, bi = a.get("items") or (), b.get("items") or ()
            return len(ai) == len(bi) and all(
                self._desc_eq_exact(x, y) for x, y in zip(ai, bi, strict=True)
            )
        if ak == "future":
            return self._desc_eq_exact(a.get("of"), b.get("of")) and self._desc_eq_exact(
                a.get("throws") or {"kind": "never"}, b.get("throws") or {"kind": "never"}
            )
        if ak == "union":
            am, bm = a.get("members") or (), b.get("members") or ()
            if len(am) != len(bm):
                return False
            used = [False] * len(bm)
            for x in am:
                found = False
                for j, y in enumerate(bm):
                    if not used[j] and self._desc_eq_exact(x, y):
                        used[j] = True
                        found = True
                        break
                if not found:
                    return False
            return True
        if ak == "literal":
            if bool(a.get("bigint")) != bool(b.get("bigint")):
                return False
            av, bv = a.get("value"), b.get("value")
            return type(av) is type(bv) and av == bv
        if ak == "function":
            af = a["signature"] if ("params" not in a and isinstance(a.get("signature"), dict)) else a
            bf = b["signature"] if ("params" not in b and isinstance(b.get("signature"), dict)) else b
            ap, bp = af.get("params") or (), bf.get("params") or ()
            return (
                len(ap) == len(bp)
                and all(self._desc_eq_exact(x, y) for x, y in zip(ap, bp, strict=True))
                and self._desc_eq_exact(af.get("returns"), bf.get("returns"))
                and self._desc_eq_exact(
                    af.get("throws") or {"kind": "never"}, bf.get("throws") or {"kind": "never"}
                )
            )
        if ak == "alias":
            return self._resolve_desc_qn(a) == self._resolve_desc_qn(b)
        if ak == "erased":
            return a.get("type_param") == b.get("type_param") and bool(a.get("self")) == bool(b.get("self"))
        return True

    def _match_desc_pattern(self, pattern, actual, bindings):
        """Matches a `for_args` pattern (possibly containing `erased`
        `type_param` placeholders) against concrete descriptor `actual`,
        recording matched parameter bindings in `bindings`."""
        pattern = _normalize_desc_t(pattern)
        actual = _normalize_desc_t(actual)
        if not isinstance(pattern, dict) or not isinstance(actual, dict):
            return pattern == actual
        pk = pattern.get("kind")
        if pk == "erased" and "type_param" in pattern:
            idx = pattern["type_param"]
            if idx in bindings:
                return self._desc_eq_exact(bindings[idx], actual)
            bindings[idx] = actual
            return True
        ak = actual.get("kind")
        if pk != ak:
            return False
        if pk in ("class", "interface"):
            if self._resolve_desc_qn(pattern) != self._resolve_desc_qn(actual):
                return False
            p_args = pattern.get("args") or ()
            a_args = actual.get("args") or ()
            if len(p_args) != len(a_args):
                return False
            for pa, aa in zip(p_args, a_args, strict=True):
                if not self._match_desc_pattern(pa, aa, bindings):
                    return False
            return True
        if pk == "enum":
            return (
                self._resolve_desc_qn(pattern) == self._resolve_desc_qn(actual)
                and pattern.get("variant") == actual.get("variant")
            )
        if pk in ("list", "optional"):
            return self._match_desc_pattern(pattern.get("of"), actual.get("of"), bindings)
        if pk == "map":
            return self._match_desc_pattern(pattern.get("key"), actual.get("key"), bindings) and (
                self._match_desc_pattern(pattern.get("value"), actual.get("value"), bindings)
            )
        if pk == "tuple":
            pi, ai = pattern.get("items") or (), actual.get("items") or ()
            if len(pi) != len(ai):
                return False
            return all(self._match_desc_pattern(x, y, bindings) for x, y in zip(pi, ai, strict=True))
        if pk == "future":
            return self._match_desc_pattern(pattern.get("of"), actual.get("of"), bindings) and (
                self._match_desc_pattern(
                    pattern.get("throws") or {"kind": "never"},
                    actual.get("throws") or {"kind": "never"},
                    bindings,
                )
            )
        if pk == "union":
            pm, am = pattern.get("members") or (), actual.get("members") or ()
            if len(pm) != len(am):
                return False
            used = [False] * len(am)
            for px in pm:
                matched = False
                for j, ax in enumerate(am):
                    if not used[j]:
                        trial = dict(bindings)
                        if self._match_desc_pattern(px, ax, trial):
                            bindings.clear()
                            bindings.update(trial)
                            used[j] = True
                            matched = True
                            break
                if not matched:
                    return False
            return True
        if pk == "literal":
            if bool(pattern.get("bigint")) != bool(actual.get("bigint")):
                return False
            pv, av = pattern.get("value"), actual.get("value")
            return type(pv) is type(av) and pv == av
        if pk == "function":
            pf = pattern["signature"] if ("params" not in pattern and isinstance(pattern.get("signature"), dict)) else pattern
            af = actual["signature"] if ("params" not in actual and isinstance(actual.get("signature"), dict)) else actual
            pp, ap = pf.get("params") or (), af.get("params") or ()
            if len(pp) != len(ap):
                return False
            return (
                all(self._match_desc_pattern(x, y, bindings) for x, y in zip(pp, ap, strict=True))
                and self._match_desc_pattern(pf.get("returns"), af.get("returns"), bindings)
                and self._match_desc_pattern(
                    pf.get("throws") or {"kind": "never"},
                    af.get("throws") or {"kind": "never"},
                    bindings,
                )
            )
        if pk == "alias":
            return self._resolve_desc_qn(pattern) == self._resolve_desc_qn(actual)
        return True

    def _walk_requires(self, start_qn, start_args, target_qn, self_desc=None):
        """BFS over `self._iface_requires` from `(start_qn, start_args)` to
        `target_qn`, returning `(depth, resolved_args)` or `None`."""
        queue = collections.deque([(start_qn, list(start_args), 0)])
        visited = {start_qn}
        while queue:
            cur_qn, cur_args, depth = queue.popleft()
            if cur_qn == target_qn:
                return depth, [self._hydrate_desc(a) for a in cur_args]
            for req_qn, req_tmpls in self._iface_requires.get(cur_qn, ()):
                if req_qn in visited:
                    continue
                visited.add(req_qn)
                next_args = [
                    self._hydrate_desc(_subst_desc(tmpl, cur_args, self_desc))
                    for tmpl in req_tmpls
                ]
                queue.append((req_qn, next_args, depth + 1))
        return None

    def resolve_iface_args_for_desc(self, desc, iface_qn):
        """Resolves the realized `describe` type arguments of `iface_qn` for a
        concrete `class` or `interface` descriptor `desc`, returning
        `list[desc_ty]` or `None`."""
        if not isinstance(desc, dict) or not iface_qn:
            return None
        dk = desc.get("kind")
        if dk == "interface":
            start_qn = self._resolve_desc_qn(desc)
            if not start_qn:
                return None
            hit = self._walk_requires(start_qn, desc.get("args") or (), iface_qn)
            return hit[1] if hit is not None else None
        if dk != "class":
            return None
        class_qn = self._resolve_desc_qn(desc)
        if not class_qn:
            return None
        class_args = list(desc.get("args") or ())
        candidates = self._impls.get(class_qn)
        if not candidates:
            return None
        best = None  # (-specificity, depth, resolved_args)
        for impl_iface_qn, for_args, iface_arg_tmpls in candidates:
            if len(for_args) != len(class_args):
                continue
            bindings = {}
            if not all(
                self._match_desc_pattern(pat, act, bindings)
                for pat, act in zip(for_args, class_args, strict=True)
            ):
                continue
            specificity = sum(_pattern_specificity(p) for p in for_args)
            resolved_direct = [
                self._hydrate_desc(_subst_desc(tmpl, bindings, desc)) for tmpl in iface_arg_tmpls
            ]
            hit = self._walk_requires(impl_iface_qn, resolved_direct, iface_qn, desc)
            if hit is not None:
                depth, resolved = hit
                rank = (-specificity, depth)
                if best is None or rank < best[0]:
                    best = (rank, resolved)
        return best[1] if best is not None else None

    def resolve_iface_args(self, receiver, iface_qn):
        """Resolves the realized `describe` type arguments of `iface_qn` for a
        live receiver handle (`BamlRef`, `BamlInterface`, or `View`), returning
        `list[desc_ty]` or `None`."""
        if not iface_qn:
            return None
        iface_proxy = receiver if isinstance(receiver, _InterfaceProxyMixin) else None
        if isinstance(receiver, (View, _InterfaceProxyMixin)):
            receiver = receiver._baml_target
        if not isinstance(receiver, BamlRef):
            return None
        desc = receiver._baml_desc_ty
        if isinstance(desc, dict) and desc.get("kind") == "class":
            res = self.resolve_iface_args_for_desc(desc, iface_qn)
            if res is not None:
                return res
        elif not isinstance(receiver, BamlInterface):
            qn = receiver._baml_qn
            if qn is None and receiver._baml_inst_tid is not None and receiver._baml_inst_tid < len(self.types):
                qn = self.types[receiver._baml_inst_tid]["qualified_name"]
            if qn is not None:
                synth = {"kind": "class", "qualified_name": qn}
                if receiver._baml_type_args:
                    synth["args"] = list(receiver._baml_type_args)
                res = self.resolve_iface_args_for_desc(synth, iface_qn)
                if res is not None:
                    return res
        proxy = iface_proxy if iface_proxy is not None else (receiver if isinstance(receiver, BamlInterface) else None)
        if proxy is not None:
            proxy_qn = proxy._baml_qn
            if proxy_qn:
                self_desc = desc if isinstance(desc, dict) else None
                hit = self._walk_requires(
                    proxy_qn, proxy._baml_type_args or (), iface_qn, self_desc
                )
                if hit is not None:
                    return hit[1]
        return None

    def _desc_eq(self, a, b):
        """Structural descriptor equality (exact invariance for containers and
        generic class type arguments; wildcard for `alias` / `unknown` in `b`)."""
        if a is None or b is None:
            return True
        a = _normalize_desc_t(a)
        b = _normalize_desc_t(b)
        ak = a.get("kind")
        bk = b.get("kind")
        if ak == "alias" or bk in ("alias", "unknown", "interface", "erased"):
            return True
        if ak != bk:
            return False
        if ak == "class":
            aid, bid = a.get("id"), b.get("id")
            if aid is not None and bid is not None:
                if aid != bid:
                    return False
            else:
                aqn = a.get("qualified_name") or (
                    self.types[aid]["qualified_name"]
                    if aid is not None and aid < len(self.types)
                    else a.get("name")
                )
                bqn = b.get("qualified_name") or (
                    self.types[bid]["qualified_name"]
                    if bid is not None and bid < len(self.types)
                    else b.get("name")
                )
                if aqn != bqn:
                    return False
            a_args = a.get("args") or ()
            b_args = b.get("args") or ()
            return len(a_args) == len(b_args) and all(
                self._desc_eq(x, y) for x, y in zip(a_args, b_args)
            )
        if ak == "enum":
            aid, bid = a.get("id"), b.get("id")
            if aid is not None and bid is not None and aid != bid:
                return False
            return a.get("variant") == b.get("variant")
        if ak in ("list", "optional"):
            return self._desc_eq(a.get("of"), b.get("of"))
        if ak == "map":
            return self._desc_eq(a.get("key"), b.get("key")) and self._desc_eq(a.get("value"), b.get("value"))
        if ak == "tuple":
            ai, bi = a.get("items") or (), b.get("items") or ()
            return len(ai) == len(bi) and all(self._desc_eq(x, y) for x, y in zip(ai, bi))
        if ak == "future":
            return self._desc_eq(a.get("of"), b.get("of")) and self._desc_eq(a.get("throws"), b.get("throws"))
        if ak == "union":
            am, bm = a.get("members") or (), b.get("members") or ()
            if len(am) != len(bm):
                return False
            used = [False] * len(bm)
            for x in am:
                found = False
                for j, y in enumerate(bm):
                    if not used[j] and self._desc_eq(x, y):
                        used[j] = True
                        found = True
                        break
                if not found:
                    return False
            return True
        if ak == "literal":
            if bool(a.get("bigint")) != bool(b.get("bigint")):
                return False
            av, bv = a.get("value"), b.get("value")
            return type(av) is type(bv) and av == bv
        if ak == "function":
            af = a["signature"] if ("params" not in a and isinstance(a.get("signature"), dict)) else a
            bf = b["signature"] if ("params" not in b and isinstance(b.get("signature"), dict)) else b
            ap, bp = af.get("params") or (), bf.get("params") or ()
            return (
                len(ap) == len(bp)
                and all(self._desc_eq(x, y) for x, y in zip(ap, bp))
                and self._desc_eq(af.get("returns"), bf.get("returns"))
                and self._desc_eq(af.get("throws"), bf.get("throws"))
            )
        return True

    def _matches_ref_type(self, t, v):
        if isinstance(v, (View, _InterfaceProxyMixin)):
            v = v._baml_target
        if not isinstance(v, BamlRef):
            return False
        k = t.get("kind")
        if k == "alias":
            return True
        if k == "interface":
            hid = v._baml_hid
            rtid = v._baml_rtid
            if rtid == 0xFFFFFFFF and v._baml_inst_tid is not None and not v._baml_type_args:
                rtid = v._baml_inst_tid
            return self.handle_is_type(hid, rtid, t)
        kind = v._baml_inst_kind
        tid = v._baml_inst_tid
        if k == "class":
            if kind != _HANDLE_KIND_INSTANCE or tid != t.get("id"):
                return False
            want_args = t.get("args")
            if want_args:
                got_args = getattr(v, "_baml_type_args", None)
                if not got_args or len(got_args) != len(want_args):
                    return False
                return all(self._desc_eq(a, b) for a, b in zip(got_args, want_args))
            return True
        if k == "list":
            if kind != _HANDLE_KIND_LIST:
                return False
            return self._desc_eq(getattr(v, "_elem_t", None), t.get("of"))
        if k == "map":
            if kind != _HANDLE_KIND_MAP:
                return False
            return self._desc_eq(getattr(v, "_key_t", None), t.get("key")) and self._desc_eq(
                getattr(v, "_val_t", None), t.get("value")
            )
        if k == "tuple":
            if kind != _HANDLE_KIND_TUPLE:
                return False
            items_t = getattr(v, "_items_t", None)
            if items_t is None:
                return True
            want = t.get("items", ())
            return len(items_t) == len(want) and all(
                self._desc_eq(a, b) for a, b in zip(items_t, want)
            )
        if k == "future":
            if kind != _HANDLE_KIND_FUTURE:
                return False
            return self._desc_eq(getattr(v, "_ok_t", None), t.get("of")) and self._desc_eq(
                getattr(v, "_err_t", None), t.get("throws")
            )
        return False

    def encode_slot(self, v, t, w):
        """Encodes ONE Format v7 flat wire slot for `v` against describe type
        `t` (or untyped when `t` is None / `unknown` / `interface` / `erased`).

        Strict handle inputs: scalars/leaves (`None`, `bool`, `int`, `float`,
        `str`, `bytes`, `bigint`, `enum`, `HostValue`, `type`, host callables)
        cross inline; composite objects (`class`, `ListRef`, `MapRef`,
        `TupleRef`, `FutureRef`, `FnRef`) must already be live handles — no
        implicit allocation of plain Python lists, dicts, tuples, or models."""
        while t is not None and t.get("kind") == "optional":
            if v is None:
                w.append(_SLOT_NULL)
                return
            t = t["of"]

        k = t.get("kind") if t is not None else "unknown"

        # 1. Existing live handles (`BamlRef`, `View`, `NativeClosure`, `NativeHandle`, `BamlOpaque`).
        if isinstance(v, (View, _InterfaceProxyMixin)) and isinstance(v._baml_target, BamlRef):
            v = v._baml_target
        if isinstance(v, BamlRef):
            v._require_live()
            if k not in ("unknown", "erased", "alias"):
                if k == "union":
                    concrete = [m for m in t["members"] if m.get("kind") != "interface"]
                    ifaces = [m for m in t["members"] if m.get("kind") == "interface"]
                    if not (
                        any(self._matches_ref_type(m, v) for m in concrete)
                        or any(self._matches_ref_type(m, v) for m in ifaces)
                    ):
                        bad_value("a union member", v)
                elif not self._matches_ref_type(t, v):
                    bad_value(k, v)
            hid = v._live(type(v).__name__)
            w.append(_SLOT_HANDLE)
            w += _U64p(hid)
            return
        if type(v) is NativeClosure:
            if k not in ("function", "unknown", "interface", "erased", "union"):
                bad_value(k, v)
            if k == "union" and not any(m.get("kind") == "function" for m in t["members"]):
                bad_value("a union member", v)
            hid = v._ref.live("this BAML closure")
            w.append(_SLOT_HANDLE)
            w += _U64p(hid)
            return
        if type(v) is NativeHandle:
            hid = v._baml_handle.live(f"this {v.class_name}")
            w.append(_SLOT_HANDLE)
            w += _U64p(hid)
            return
        if isinstance(v, BamlOpaque):
            if k == "class":
                td = self.types[t["id"]]
                hid = any_handle(v, td["qualified_name"])
            else:
                ref = handle_ref(v)
                if ref is None:
                    raise ArgError(
                        f"{type(v).__name__} crosses as a handle: only a value the library returned can be sent back"
                    )
                hid = ref.live(f"this {type(v).__name__}")
            w.append(_SLOT_HANDLE)
            w += _U64p(hid)
            return

        if isinstance(v, _BamlMedia):
            qn = _MEDIA_QN_BY_CLS.get(type(v))
            tid = next((i for i, td in enumerate(self.types) if td["qualified_name"] == qn), None)
            if tid is None:
                raise ArgError(f"{type(v).__name__} is not listed by this native library")
            if k == "class" and t.get("id") != tid:
                bad_value(k, v)
            cw = bytearray()
            cw += _U32p(5)
            for fv in (v._url, v._bytes, v._base64, v._mime_type, v._name):
                self.encode_slot(fv, None, cw)
            raw = bytes(cw)
            out_hid = ctypes.c_uint64(0)
            rc = self.lib.baml_lib_alloc(tid, raw, len(raw), ctypes.byref(out_hid))
            if rc != _OK:
                self._raise_rc(rc, 0)
            ref = HandleRef(out_hid.value, self)
            hid = ref.live(type(v).__name__)
            w.append(_SLOT_HANDLE)
            w += _U64p(hid)
            return

        # 2. Typed positions.
        if k in ("null", "never"):
            if v is not None:
                bad_value("None", v)
            w.append(_SLOT_NULL)
            return
        if k == "bool":
            if type(v) is not bool:
                bad_value("bool", v)
            w.append(_SLOT_BOOL)
            w.append(1 if v else 0)
            return
        if k == "int":
            if type(v) is not int:
                v = as_int(v)
            if not _I64_MIN <= v <= _I64_MAX:
                bad_value("int", v)
            w.append(_SLOT_INT)
            w += _I64p(v)
            return
        if k == "float":
            f = v if type(v) is float else as_float(v)
            w.append(_SLOT_FLOAT)
            w += _F64p(f)
            return
        if k == "string":
            if type(v) is not str:
                v = as_str(v)
            s = v.encode()
            w.append(_SLOT_STRING)
            w += _U32p(len(s))
            w += s
            return
        if k == "bytes":
            if not isinstance(v, (bytes, bytearray)):
                bad_value("bytes", v)
            b = bytes(v)
            w.append(_SLOT_BYTES)
            w += _U32p(len(b))
            w += b
            return
        if k == "bigint":
            if type(v) is not int:
                v = as_int(v)
            w.append(_SLOT_BIGINT)
            e_bigint(v, w)
            return
        if k == "literal":
            if t.get("bigint"):
                if type(v) is not int:
                    v = as_int(v)
                if v != int(t["value"]):
                    bad_value(f"{t['value']}n", v)
                w.append(_SLOT_BIGINT)
                e_bigint(v, w)
                return
            want = t["value"]
            if isinstance(want, bool):
                if type(v) is not bool or v != want:
                    bad_value(repr(want), v)
                w.append(_SLOT_BOOL)
                w.append(1 if v else 0)
            elif isinstance(want, int):
                if (type(v) is not int and not is_int(v)) or int(v) != want:
                    bad_value(repr(want), v)
                w.append(_SLOT_INT)
                w += _I64p(int(v))
            elif isinstance(want, str):
                if (type(v) is not str and not is_str(v)) or str(v) != want:
                    bad_value(repr(want), v)
                s = str(v).encode()
                w.append(_SLOT_STRING)
                w += _U32p(len(s))
                w += s
            else:
                f = v if type(v) is float else as_float(v)
                if f != want:
                    bad_value(repr(want), v)
                w.append(_SLOT_FLOAT)
                w += _F64p(f)
            return
        if k == "enum":
            tid = t["id"]
            td = self.types[tid]
            variants = td.get("variants", ())
            qn = td["qualified_name"]
            if isinstance(v, enum.Enum):
                host_cls = self.host_type(qn)
                if host_cls is not None and not isinstance(v, host_cls):
                    bad_value(qn, v)
                name = v.name if v.name in variants else getattr(v, "value", v.name)
            elif type(v) is str or is_str(v):
                name = str(v)
            else:
                bad_value(qn, v)
            try:
                idx = variants.index(name)
            except ValueError:
                bad_value(qn, v)
            if "variant" in t and idx != t["variant"]:
                bad_value(f"{qn}.{variants[t['variant']]}", v)
            w.append(_SLOT_ENUM)
            w += _U32p(tid)
            w += _U32p(idx)
            return
        if k == "host_value":
            w += host_value_bytes(v)
            return
        if k == "function":
            if isinstance(v, type) or not callable(v):
                bad_value("a callable", v)
            spec = self._fn_spec_for_desc(t)
            with _host_lock:
                fn_id = next(_host_ids)
            self.host_fns[fn_id] = _HostFn(v, spec)
            _plist("ids").append(fn_id)
            w.append(_SLOT_HOST_FUNCTION)
            w += _U64p(fn_id)
            return
        if k == "future":
            bad_value("FutureRef", v)
        if k == "type":
            desc = v if isinstance(v, dict) else _desc_of_pytype(self, v)
            if desc is None:
                bad_value("a BAML type", v)
            b = json.dumps(desc).encode("utf-8")
            w.append(_SLOT_TYPE)
            w += _U32p(len(b))
            w += b
            return
        if k == "class":
            td = self.types[t["id"]]
            bad_value(td["qualified_name"], v)
        if k == "list":
            bad_value("ListRef", v)
        if k == "map":
            bad_value("MapRef", v)
        if k == "tuple":
            bad_value("TupleRef", v)
        if k == "union":
            members = t["members"]
            if v is None:
                if any(m.get("kind") == "null" for m in members):
                    w.append(_SLOT_NULL)
                    return
                bad_value("a union member", v)
            for exact_only in (True, False):
                for m in members:
                    if exact_only and not self._exact_native_match(m, v):
                        continue
                    mark = _mark()
                    w0 = len(w)
                    try:
                        self.encode_slot(v, m, w)
                        return
                    except (ArgError, TypeError):
                        del w[w0:]
                        _rollback(mark)
            bad_value("a union member", v)

        # 3. Untyped (`unknown`, `interface`, `erased`, `None`).
        if v is None:
            w.append(_SLOT_NULL)
            return
        tv = type(v)
        if tv is bool:
            w.append(_SLOT_BOOL)
            w.append(1 if v else 0)
            return
        if tv is int or is_int(v):
            iv = int(v)
            if _I64_MIN <= iv <= _I64_MAX:
                w.append(_SLOT_INT)
                w += _I64p(iv)
            else:
                w.append(_SLOT_BIGINT)
                e_bigint(iv, w)
            return
        if isinstance(v, float):
            w.append(_SLOT_FLOAT)
            w += _F64p(float(v))
            return
        if tv is str or is_str(v):
            s = str(v).encode()
            w.append(_SLOT_STRING)
            w += _U32p(len(s))
            w += s
            return
        if isinstance(v, (bytes, bytearray)):
            b = bytes(v)
            w.append(_SLOT_BYTES)
            w += _U32p(len(b))
            w += b
            return
        if tv is HostValue:
            w += host_value_bytes(v)
            return
        if isinstance(v, enum.Enum):
            qn = None
            for base in tv.__mro__:
                qn = self.name_of_host(base)
                if qn is not None:
                    break
            if qn is not None:
                td = self.type_by_name.get(qn)
                if td is not None and td.get("kind") == "enum":
                    variants = td.get("variants") or ()
                    vname = v.name if v.name in variants else getattr(v, "value", v.name)
                    if vname not in variants:
                        raise ArgError(f"{v!r}: the library's enum {qn} has no such variant")
                    w.append(_SLOT_ENUM)
                    w += _U32p(td["id"])
                    w += _U32p(variants.index(vname))
                    return
            raise ArgError(f"{tv.__name__} cannot cross as a value: the library lists no enum for it")
        raise ArgError(
            f"{tv.__name__} cannot cross as a value: pass a live BamlRef, ListRef, MapRef, or TupleRef handle"
        )

    def _exact_native_match(self, m, v):
        k = m.get("kind")
        if k == "null":
            return v is None
        if k == "bool":
            return type(v) is bool
        if k == "int":
            return (type(v) is int or is_int(v)) and _I64_MIN <= int(v) <= _I64_MAX
        if k == "bigint":
            return type(v) is int or is_int(v)
        if k == "float":
            return type(v) is float
        if k == "string":
            return type(v) is str or is_str(v)
        if k == "bytes":
            return isinstance(v, (bytes, bytearray))
        if k == "enum":
            td = self.types[m["id"]]
            host_cls = self.host_type(td["qualified_name"])
            return host_cls is not None and isinstance(v, host_cls)
        if k == "literal":
            want = m["value"]
            if m.get("bigint"):
                return (type(v) is int or is_int(v)) and int(v) == int(want)
            if type(v) is bool or type(want) is bool:
                return type(v) is type(want) and v == want
            return v == want
        if k == "host_value":
            return type(v) is HostValue
        if k == "function":
            return callable(v) and not isinstance(v, type)
        return False

    # -- calls -------------------------------------------------------------------

    def call_sync(self, fi, args, opts, fqn, dec=None):
        fid = self.fids[fi]
        if fid < 0:
            _drop_pending()
            self.unavailable(fi, fqn)
        return self.run_sync(0, fid, args, opts, fqn, dec)

    def call_async(self, fi, args, opts, fqn, dec=None):
        fid = self.fids[fi]
        if fid < 0:
            _drop_pending()
            self.unavailable(fi, fqn)
        return self.run_async(0, fid, args, opts, fqn, dec)

    def call_sync_ref(self, fi, args, opts, fqn):
        fid = self.fids[fi]
        if fid < 0:
            _drop_pending()
            self.unavailable(fi, fqn)
        dec = self.func_ref_decoders[fi]
        return self.run_sync(_TARGET_EXPORT, fid, args, opts, fqn, dec)

    def call_async_ref(self, fi, args, opts, fqn):
        fid = self.fids[fi]
        if fid < 0:
            _drop_pending()
            self.unavailable(fi, fqn)
        dec = self.func_ref_decoders[fi]
        return self.run_async(_TARGET_EXPORT, fid, args, opts, fqn, dec)

    def _start_future_await(self, hid, timeout_ms, waiter, where, dec):
        if self.broken:
            raise RuntimeError(f"the BAML library cannot be used: {self.broken}")
        fn = getattr(self.lib, "baml_lib_future_await", None)
        if fn is None:
            raise NativeUnavailableError("baml_lib_future_await is not available in this library")
        with self.lock:
            out_call = ctypes.c_uint64(0)
            rc = fn(hid, 0, timeout_ms, ctypes.byref(out_call))
            if rc != _OK:
                self._raise_rc(rc, hid)
            cid = out_call.value
            if cid == 0:
                rc_err = self._last_error()
                raise ReleasedHandleError(rc_err or f"future handle {hid:#x} could not be awaited")
            r = self.early.pop(cid, None)
            if r is None:
                self.pending[cid] = waiter
                self.running[cid] = where
                self.decoders[cid] = dec
        return cid, r

    async def await_future_async(self, fref, timeout_ms=0):
        loop = asyncio.get_running_loop()
        if loop not in self.loops:
            self.attach(loop)
        self._ensure_pump_thread()
        hid = fref._live("FutureRef")
        pins = [fref._baml_ref]
        # Remove from pending stack since we manage pin directly here.
        _take("refs")
        ok_t, err_t = fref._ok_t, fref._err_t
        _dec = self.build_slot_decoder(ok_t, err_t)
        fut = loop.create_future()
        try:
            cid, r = self._start_future_await(hid, timeout_ms, fut, (loop, contextvars.copy_context()), _dec)
        except BaseException:
            _unpin(pins)
            raise
        _unpin(pins)
        if r is not None:
            fut.set_result(r)
        try:
            status, data, seq = (await fut).take()
        except GeneratorExit:
            self._abandon(cid)
            raise
        except asyncio.CancelledError:
            if fut.done() and not fut.cancelled() and fut.exception() is None:
                st_, data_, seq_ = fut.result().take()
                self._discard(st_, data_, _dec, seq_)
                self._cancel_tasks(cid)
            else:
                self._abandon(cid)
            raise
        try:
            if status in (CANCELLED, TIMED_OUT):
                self._cancel_tasks(cid)
            if status:
                self.raise_call(status, data, "Future.await", cid, None, asynchronous=True, dec=_dec)
            return _dec(data)
        finally:
            self._close(seq)

    def await_future_sync(self, fref, timeout_ms=0):
        self._ensure_pump_thread()
        hid = fref._live("FutureRef")
        pins = [fref._baml_ref]
        _take("refs")
        ok_t, err_t = fref._ok_t, fref._err_t
        _dec = self.build_slot_decoder(ok_t, err_t)
        waiter = _SyncWaiter()
        try:
            cid, r = self._start_future_await(hid, timeout_ms, waiter, (None, contextvars.copy_context()), _dec)
        except BaseException:
            _unpin(pins)
            raise
        _unpin(pins)
        if r is not None:
            waiter.set_result(r)
        status, data, seq = waiter.wait().take()
        try:
            if status in (CANCELLED, TIMED_OUT):
                self._cancel_tasks(cid)
            if status:
                self.raise_call(status, data, "Future.await", cid, None, asynchronous=False, dec=_dec)
            return _dec(data)
        finally:
            self._close(seq)

    # -- the order of decoding ------------------------------------------------------
    #
    # A host value's object is forgotten when its last `HOST_VALUE_DROPPED`
    # arrives, but bytes received before that notice (a result, host-call
    # arguments) may still name the token and be decoded later, on another
    # thread. Each such payload holds an "open" sequence number from the
    # moment it is received (for a sync call: from the moment it starts)
    # until it is decoded; a drop notice that arrives while an older payload
    # is open waits for it (`_host_value_dropped`).

    def _open(self):
        with _host_lock:
            self.dseq += 1
            s = self.dseq
            self.open_seqs[s] = True
            return s

    def _close(self, s):
        if s is None:
            return
        dead = []
        with _host_lock:
            self.open_seqs.pop(s, None)
            if self.deferred_drops:
                # A drop waits only for payloads that were open when it was
                # read: those have smaller numbers than the drop's own.
                low = min(self.open_seqs) if self.open_seqs else None
                waiting, self.deferred_drops = self.deferred_drops, []
                for item in waiting:
                    if low is None or item[0] < low:
                        _forget_token(self, item[1], dead)
                    else:
                        self.deferred_drops.append(item)
        dead.clear()

    def _bind_host_fns(self, loop, ids):
        """Host functions the arguments just registered belong to this call:
        they run on its event loop (async) or its thread (sync), in the
        context it was made in (when the call that runs them has returned)."""
        if ids:
            ctx = contextvars.copy_context()
            for hid in ids:
                h = self.host_fns.get(hid)
                if h is not None:
                    h.loop = loop
                    h.ctx = ctx

    def run_sync(self, kind, target, args, opts, fqn, dec=None):
        """A call on this thread. Host calls the library hands back here (a
        Python function passed to this call, or to an earlier one, that the
        call's code calls) run on this thread before the call goes on. The
        result is decoded (`dec`) before this returns."""
        if self.broken:
            _drop_pending()
            raise RuntimeError(f"the BAML library cannot be used: {self.broken}")
        timeout = 0
        if opts is not None:
            try:
                opts = _as_opts(opts)
                timeout = _deadline(opts)
            except _ExpiredDeadline:
                _drop_pending()
                raise_status(TIMED_OUT, b"", fqn, timeout_ms=opts.timeout)
            except BaseException:
                _drop_pending()
                raise
            try:
                kind, args = _call_options(self, kind, args, opts)
            except BaseException:
                _drop_pending()
                raise
        if self.pump_thread is None:
            # Failures nobody awaited, late host calls and drop notices need
            # a reader also in a program with no event loop.
            self._ensure_pump_thread()
        ids, pins, tokens = _take_all()
        self._bind_host_fns(None, ids)
        if tokens:
            _commit_tokens(self, tokens)
        deadline = opts.t0 + opts.timeout / 1000.0 if (opts is not None and opts.timeout is not None) else None
        call = _SyncCall(self._open(), opts.get("cancel") if opts is not None else None, deadline)
        try:
            loop = self._cffi.loop if self._cffi is not None else self._ctypes_loop
            status, data, cid = loop(self, kind, target, args, timeout, call)
            if status:
                self.raise_call(status, data, fqn, cid, opts, dec=dec)
            return dec(data) if dec is not None else data
        except _NotAccepted:
            if tokens:
                _uncommit_tokens(self, tokens)
            raise RuntimeError("the BAML library refused the call (it is not initialized)") from None
        finally:
            self._close(call.seq)
            if pins:
                _unpin(pins)

    def _ctypes_loop(self, st, kind, target, args, timeout, call):
        try:
            slot = self.slots.pop()
        except IndexError:
            slot = _Slot()
        try:
            res = slot.res
            rc = self._call_sync(kind, target, args, len(args), timeout, slot.buf, _SLOT_CAP, slot.pres)
            if rc < 0:
                raise _NotAccepted()
            while True:
                if rc == _OK or rc == _HOST_CALL:
                    data = slot.buf[: res.len]
                elif rc == _TOO_SMALL:
                    n = res.len
                    big = ctypes.create_string_buffer(n)
                    key = res.reply if res.kind == _EVENT_HOST_CALL else res.call
                    rc2 = self._take(key, big, n, None)
                    if rc2 != _OK:
                        raise RuntimeError(f"baml_lib_take failed ({rc2})")
                    data = big.raw
                else:
                    raise RuntimeError(f"baml_lib_call_sync failed ({rc})")
                if res.kind != _EVENT_HOST_CALL:
                    return res.status, data, res.call
                status, answer, tokens, rpins = self.run_host_call_here(res.host_fn, res.call, data, call)
                if tokens:
                    _commit_tokens(self, tokens)
                # The library runs the call again: bytes it hands back from
                # here on are covered (see `run_host_call_here`).
                self._close(call.seq)
                call.seq = self._open()
                try:
                    rc = self._reply_sync(res.reply, status, answer, len(answer), slot.buf, _SLOT_CAP, slot.pres)
                finally:
                    if rpins:
                        _unpin(rpins)
                if rc in (_UNKNOWN_REPLY, _WRONG_REPLY) and tokens:
                    _uncommit_tokens(self, tokens)
                if rc < 0 or rc in (_UNKNOWN_REPLY, _WRONG_REPLY):
                    raise RuntimeError(f"baml_lib_reply_sync failed ({rc})")
        finally:
            self.slots.append(slot)

    def raise_call(self, status, data, fqn, cid, opts, asynchronous=False, dec=None):
        """Raises what a finished call's status means: a Python exception a
        host function raised and BAML code passed on comes back as itself."""
        if status == THREW:
            value, p = self.decode_slot(data, 0, getattr(dec, "throws", None))
            trace = _decode_trace(data, p)
            exc = _host_exception(value)
            if exc is not None:
                raise exc
            err = BamlError(value, baml_trace=trace, class_name=_class_name(value))
            tb = _baml_tb(trace)
            if tb is not None:
                raise err.with_traceback(tb)
            raise err
        timeout = opts.timeout if opts is not None else None
        raise_status(status, data, fqn, asynchronous=asynchronous, timeout_ms=timeout)

    def _start(self, kind, target, args, timeout, waiter, where, dec):
        """Starts an async call and registers who waits for it, where its
        host calls run, and how its result is decoded (also when nobody
        waits any more: what it holds is then released). The lock is held
        across `baml_lib_call`, so the event reader (which takes it) finds
        the call registered: a host call can come before the id is returned
        here. A result queued and read before that waits in `early`."""
        if self.broken:
            raise RuntimeError(f"the BAML library cannot be used: {self.broken}")
        with self.lock:
            cid = self._call(kind, target, args, len(args), timeout)
            if cid == 0:
                raise _NotAccepted()
            r = self.early.pop(cid, None)
            if r is None:
                self.pending[cid] = waiter
                self.running[cid] = where
                self.decoders[cid] = dec
        return cid, r

    def _abandon(self, cid, pins=()):
        """Forgets a call whose waiter gave up (a cancellation): its late
        result is decoded and dropped when it arrives (so the handles in it
        are released), and the host calls it is running are cancelled."""
        with self.lock:
            waiting = self.pending.pop(cid, None) is not None
            early = self.early.pop(cid, None)
            self.running.pop(cid, None)
            dec = self.decoders.pop(cid, None)
            if waiting and early is None:
                self.abandoned[cid] = (dec, pins)
                pins = ()
        if early is not None:
            status, data, seq = early.take()
            self._discard(status, data, dec, seq)
        if pins:
            _unpin(pins)
        self._cancel(cid)
        self._cancel_tasks(cid)

    def _cancel_tasks(self, cid):
        with self.lock:
            tasks = list((self.call_tasks.get(cid) or {}).values())
        closed = False
        for t in tasks:
            self._cancelled_tasks.add(t)
            try:
                t.get_loop().call_soon_threadsafe(t.cancel)
            except RuntimeError:
                closed = True
        if closed:
            self._schedule_prune_call_tasks()

    def _discard_with(self, dec, status, data, seq):
        self._discard(status, data, dec, seq)

    def _discard(self, status, data, dec, seq):
        """A result nobody will read: decoded and dropped, so what it holds
        (handles, host values) is released."""
        try:
            if status == RETURNED and dec is not None:
                dec(data)
            elif status == THREW:
                self.decode_slot(data, 0, getattr(dec, "throws", None))
            elif status == PANICKED:
                self.decode_slot(data, 0, None)
        except Exception:  # noqa: BLE001 - only releasing
            pass
        finally:
            self._close(seq)

    async def run_async(self, kind, target, args, opts, fqn, dec=None):
        """Every async call runs on a library worker and its result comes
        through the event pump, so the event loop never runs BAML code.
        Host calls come through the pump too and run on this loop."""
        if self.broken:
            _drop_pending()
            raise RuntimeError(f"the BAML library cannot be used: {self.broken}")
        timeout = 0
        if opts is not None:
            try:
                opts = _as_opts(opts)
                timeout = _deadline(opts)
            except _ExpiredDeadline:
                _drop_pending()
                raise_status(TIMED_OUT, b"", fqn, asynchronous=True, timeout_ms=opts.timeout)
            except BaseException:
                _drop_pending()
                raise
            try:
                kind, args = _call_options(self, kind, args, opts)
            except BaseException:
                _drop_pending()
                raise
        loop = asyncio.get_running_loop()
        if loop not in self.loops:
            self.attach(loop)
        ids, pins, tokens = _take_all()
        self._bind_host_fns(loop, ids)
        if tokens:
            _commit_tokens(self, tokens)
        if ids or tokens:
            self._ensure_pump_thread()
        fut = loop.create_future()
        try:
            cid, r = self._start(kind, target, args, timeout, fut, (loop, contextvars.copy_context()), dec)
        except BaseException as e:
            _unpin(pins)
            if tokens:
                _uncommit_tokens(self, tokens)
            if isinstance(e, _NotAccepted):
                raise RuntimeError("the BAML library is not initialized") from None
            raise
        # The call has an id: `baml_lib_call` synchronously pinned all handles
        # in `args`, so pins can be released immediately.
        if pins:
            _unpin(pins)
            pins = ()
        if r is not None:
            fut.set_result(r)
        try:
            status, data, seq = (await fut).take()
        except GeneratorExit:
            # The task was destroyed while it waited (its loop closed): the
            # call is abandoned, its pins let go; a result already set on the
            # future is released when the future is collected (`_Payload`).
            self._abandon(cid, pins)
            raise
        except asyncio.CancelledError:
            # Host cancellation (task.cancel, TaskGroup, asyncio.timeout): ask
            # the library to stop the call where it next waits. A result that
            # already arrived is decoded and dropped (releasing what it
            # holds); a later one is, when it comes. The call may still be
            # reading its arguments: its handles stay pinned until its end.
            if fut.done() and not fut.cancelled() and fut.exception() is None:
                st_, data_, seq_ = fut.result().take()
                self._discard(st_, data_, dec, seq_)
                _unpin(pins)
                self._cancel_tasks(cid)
            else:
                self._abandon(cid, pins)
            raise
        if pins:
            _unpin(pins)
        try:
            if status in (CANCELLED, TIMED_OUT):
                # The library ended the call: its running callbacks with it.
                self._cancel_tasks(cid)
            if status:
                self.raise_call(status, data, fqn, cid, opts, asynchronous=True, dec=dec)
            return dec(data) if dec is not None else data
        finally:
            self._close(seq)

    # -- host functions ------------------------------------------------------------

    def _host_args(self, data, spec):
        """A host call's arguments (`u32 count` + `count` flat Format v7 slots)."""
        ft = self.fn_types.get(spec)
        params = ft["params"] if ft is not None else ()
        n = _U32u(data, 0)[0]
        p = 4
        args = []
        for j in range(n):
            x, p = self.decode_slot(data, p, params[j] if j < len(params) else None)
            args.append(x)
        return args

    def fn_result(self, spec):
        r = self.fn_results.get(spec)
        if r is None:
            ft = self.fn_types.get(spec)
            r = _FnResult(self, ft["returns"] if ft else None, ft["throws"] if ft else None)
            self.fn_results[spec] = r
        return r

    def _answer(self, h, cid, value=_MISSING, exc=None):
        """The reply to a host call: `(status, bytes, tokens, pins)`."""
        _begin()
        try:
            status, data = self._reply(h, value, exc)
        except BaseException as e:  # noqa: BLE001 - a reply always goes out
            _unpin(_take_pins())
            _take("tokens")
            try:
                status, data = _REPLY_HOST_ERROR, _host_error_bytes(exc if exc is not None else e)
            except BaseException:  # noqa: BLE001 - the last resort
                _take("tokens")
                msg = b"a Python callback failed, and its error could not be described"
                status, data = _REPLY_THREW, bytes([_SLOT_STRING]) + _U32p(len(msg)) + msg
        pins, tokens = _take_reply()
        return status, data, tokens, pins

    def _reply(self, h, value, exc):
        ft = self.fn_types.get(h.spec)
        ret_t = ft["returns"] if ft is not None else None
        throws_t = ft["throws"] if ft is not None else None
        w = bytearray()
        m = _mark()
        if exc is None:
            try:
                self.encode_slot(value, ret_t, w)
                return _REPLY_RETURNED, bytes(w)
            except Exception as e:  # noqa: BLE001 - not of the declared type
                why = e
                w = bytearray()
                _rollback(m)
            try:
                self.encode_slot(value, None, w)
                return _REPLY_RETURNED, bytes(w)
            except Exception:  # noqa: BLE001 - no BAML value at all
                _rollback(m)
                message = f"the callable's return value does not inhabit its declared type: result: {why}"
                return _REPLY_PANIC, self._violation(message)
        if isinstance(exc, BamlPanic):
            raw = _panic_raw(exc)
            if raw is not None:
                return _REPLY_PANIC, raw
        if isinstance(exc, (BamlError, BamlPanic)) and exc.value is not None:
            if throws_t is None or throws_t.get("kind") != "never":
                for try_t in (throws_t, None):
                    try:
                        self.encode_slot(exc.value, try_t, w)
                        return _REPLY_THREW, bytes(w)
                    except Exception:  # noqa: BLE001
                        w = bytearray()
                        _rollback(m)
        return _REPLY_HOST_ERROR, _host_error_bytes(exc)

    def _violation(self, message):
        return self.panic_bytes(
            "baml.panics.HostContractViolation",
            {"message": message, "class_name": None, "language": "python"},
        )

    def panic_bytes(self, qn, fields):
        """A flat Format v7 `PANIC_RECORD` (no handles, non-recursive)."""
        w = bytearray()
        w.append(_SLOT_PANIC_RECORD)
        qb = qn.encode("utf-8")
        w += _U32p(len(qb))
        w += qb
        w += _U32p(len(fields))
        for fname, fval in fields.items():
            fb = fname.encode("utf-8")
            w += _U32p(len(fb))
            w += fb
            if fval is None:
                w.append(_SLOT_NULL)
            elif type(fval) is bool:
                w.append(_SLOT_BOOL)
                w.append(1 if fval else 0)
            elif type(fval) is int:
                w.append(_SLOT_INT)
                w += _I64p(fval)
            elif isinstance(fval, float):
                w.append(_SLOT_FLOAT)
                w += _F64p(fval)
            else:
                sb = str(fval).encode("utf-8", "backslashreplace")
                w.append(_SLOT_STRING)
                w += _U32p(len(sb))
                w += sb
        return bytes(w)

    def run_host_call_here(self, hid, cid, data, call=None):
        """A host call `baml_lib_call_sync` handed back to this thread: a
        plain function runs here; a coroutine function runs to completion on
        an event loop of its own, on another thread (this thread may be
        inside a running loop), in this thread's context. For a sync call
        (`call`), its window closes once the arguments are decoded: while
        the callback runs, the call waits for the reply and the library
        hands back no bytes of it, so host value drops need not wait."""
        h = self.host_fns.get(hid) or _HostFn(None, _NO_SPEC)
        try:
            if h.fn is None:
                raise RuntimeError(f"host function {hid} is not known (it was released)")
            try:
                args = self._host_args(data, h.spec)
            finally:
                if call is not None:
                    self._close(call.seq)
                    call.seq = None
            v = _call_host_fn(h, args)
            if asyncio.iscoroutine(v):
                v = _run_coroutine_elsewhere(
                    v,
                    contextvars.copy_context(),
                    call.cancel if call is not None else None,
                    call.deadline if call is not None else None,
                )
        except BaseException as e:  # noqa: BLE001 - every failure is the callback's
            return self._answer(h, cid, exc=e)
        return self._answer(h, cid, v)

    def _send_reply(self, reply, status, answer, tokens, pins=()):
        """Answers a host-call event. Releases pins once `baml_lib_host_reply`
        returns (it synchronously pins handles in accepted bytes)."""
        if tokens:
            _commit_tokens(self, tokens)
        try:
            rc = self._host_reply(reply, status, answer, len(answer))
        finally:
            if pins:
                _unpin(pins)
        if rc != _OK and tokens:
            _uncommit_tokens(self, tokens)

    def _on_host_call(self, ev, data):
        """A host-call event, read by the event reader in order: the call
        runs elsewhere (async), or has returned (a task it started calls
        back). Its arguments are decoded on the loop or thread that runs it,
        so they hold an open sequence number until then."""
        hid, reply, cid = ev.host_fn, ev.reply, ev.call
        h = self.host_fns.get(hid)
        with self.lock:
            where = self.running.get(cid)
        if where is None and h is not None and h.loop is not None:
            # The call has returned: the loop and context of the call that
            # passed the function.
            where = (h.loop, h.ctx)
        p = _Payload(self, 0, data, functools.partial(self._host_call_lost, h, hid, reply, cid))
        if h is not None and where is not None:
            # A loop object is user code: whatever it raises sends this host
            # call to a thread, never out of the event reader.
            try:
                if where[0].is_running():
                    where[0].call_soon_threadsafe(self._dispatch_on_loop, h, reply, cid, p, where[1])
                    return
            except Exception:  # noqa: BLE001 - closed meanwhile, or a loop that fails
                pass
        try:
            self._submit(self._dispatch_on_thread, h, hid, reply, cid, p)
        except BaseException as e:  # noqa: BLE001 - one host call, not the pump
            _, _, seq = p.take()
            try:
                self._send_reply(reply, *self._answer(h or _HostFn(None, _NO_SPEC), cid, exc=e))
            finally:
                self._close(seq)

    def _host_call_lost(self, h, hid, reply, cid, _status, data, seq):
        """A host call whose arguments were posted to an event loop that
        closed before running it: what the arguments name is released, and
        the call gets a host error instead of waiting for ever."""
        try:
            if h is not None:
                try:
                    self._host_args(data, h.spec)
                except Exception:  # noqa: BLE001 - only releasing
                    pass
        finally:
            self._close(seq)
        err = RuntimeError(f"host function {hid}: its event loop closed before it ran")
        self._send_reply(reply, *self._answer(h or _HostFn(None, _NO_SPEC), cid, exc=err))

    def _submit(self, fn, *args):
        """Runs `fn(*args)` on one of a bounded set of daemon threads (late
        host calls). The process does not wait for them at exit: a callback
        still running then is abandoned, as today's back end abandons it."""
        with self.host_lock:
            if self.pool is None:
                self.pool = queue.SimpleQueue()
            self.pool.put((fn, args))
            self.pool_queued += 1
            start = self.pool_queued > self.pool_idle and self.pool_threads < _POOL_MAX
            if start:
                self.pool_threads += 1
        if start:
            try:
                threading.Thread(target=self._pool_worker, name="baml-native-callback", daemon=True).start()
            except BaseException:
                with self.host_lock:
                    self.pool_threads -= 1
                raise

    def _pool_worker(self):
        q = self.pool
        while True:
            with self.host_lock:
                self.pool_idle += 1
            item = q.get()
            with self.host_lock:
                self.pool_idle -= 1
                self.pool_queued -= 1
            try:
                item[0](*item[1])
            except BaseException:  # noqa: BLE001 - the dispatchers answer their own failures
                traceback.print_exc()
            item = None

    def _dispatch_on_thread(self, h, hid, reply, cid, p):
        """A host call of a call that has returned (or whose loop is gone),
        on a pool thread: in the context of the call that passed it."""
        _, data, seq = p.take()
        try:
            if h is None:
                out = self._answer(
                    _HostFn(None, _NO_SPEC), cid, exc=RuntimeError(f"host function {hid} is not known (it was released)")
                )
            else:

                def run():
                    return self.run_host_call_here(hid, cid, data)

                out = h.ctx.copy().run(run) if h.ctx is not None else run()
        except BaseException as e:  # noqa: BLE001 - a reply always goes out
            out = self._answer(h or _HostFn(None, _NO_SPEC), cid, exc=e)
        finally:
            self._close(seq)
        self._send_reply(reply, *out)

    def _dispatch_on_loop(self, h, reply, cid, p, call_ctx):
        """On the event loop of the call that is running the function: a
        task named `_dispatch` runs it in a copy of that call's context, as
        today's back end does; the call's cancellation cancels it."""
        _, data, seq = p.take()
        try:
            args = self._host_args(data, h.spec)
        except BaseException as e:  # noqa: BLE001
            self._send_reply(reply, *self._answer(h, cid, exc=e))
            return
        finally:
            self._close(seq)
        replied = []

        async def _dispatch():
            out = None
            try:
                try:
                    v = _call_host_fn(h, args)
                    if asyncio.iscoroutine(v):
                        v = await v
                except asyncio.CancelledError as e:
                    me = asyncio.current_task()
                    cancelling = getattr(me, "cancelling", None)
                    if me in self._cancelled_tasks or (cancelling is not None and cancelling()):
                        # The task was cancelled (the call it serves, or this
                        # task): the call ends cancelled.
                        replied.append(True)
                        self._cancel(cid)
                        raise
                    # The callback raised CancelledError itself: a host error,
                    # which BAML code can catch, as today.
                    out = self._answer(h, cid, exc=e)
                except BaseException as e:  # noqa: BLE001 - every failure is the callback's
                    out = self._answer(h, cid, exc=e)
                else:
                    out = self._answer(h, cid, v)
            finally:
                if not replied:
                    if out is None:
                        out = self._answer(h, cid, exc=RuntimeError("the callback task ended without a result"))
                    replied.append(True)
                    self._send_reply(reply, *out)

        loop = asyncio.get_running_loop()
        ctx = call_ctx.copy() if call_ctx is not None else contextvars.copy_context()
        try:
            task = ctx.run(loop.create_task, _dispatch())
        except BaseException as e:  # noqa: BLE001 - a task factory that fails ends the call with it
            self._send_reply(reply, *self._answer(h, cid, exc=e))
            return
        task_key = id(task)
        with self.lock:
            tasks = self.call_tasks.setdefault(cid, {})
            tasks[task_key] = task
            self.call_task_adds += 1
            prune = self.call_task_adds % 256 == 0
        if prune:
            self._schedule_prune_call_tasks()

        def done(t, cid=cid):
            if not replied and t.cancelled():
                # Cancelled before it ran (a task factory can do that): no
                # reply will come, so the call ends cancelled.
                self._cancel(cid)
            key = id(t)
            with self.lock:
                s = self.call_tasks.get(cid)
                if s is not None and s.get(key) is t:
                    del s[key]
                    if not s:
                        self.call_tasks.pop(cid, None)

        task.add_done_callback(done)

    def _prune_call_tasks(self):
        """Drops entries of tasks that are done or whose loop closed before
        their done callback ran (that callback never runs then).

        Task status checks (`done()`, `get_loop().is_closed()`) and dropping the
        last reference to removed tasks both happen outside `self.lock` so a
        custom task/loop or coroutine `finally` block never runs under the
        runtime lock.
        """
        with self.lock:
            snapshot = [(cid, list(tasks.items())) for cid, tasks in self.call_tasks.items()]
        gone_by_cid = []
        for cid, tasks in snapshot:
            gone_tasks = []
            for key, t in tasks:
                try:
                    gone = t.done() or t.get_loop().is_closed()
                except Exception:  # noqa: BLE001
                    gone = True
                if gone:
                    gone_tasks.append((key, t))
            if gone_tasks:
                gone_by_cid.append((cid, gone_tasks))
        if not gone_by_cid:
            return
        removed = []
        with self.lock:
            for cid, gone_tasks in gone_by_cid:
                tasks = self.call_tasks.get(cid)
                if tasks is None:
                    continue
                for key, t in gone_tasks:
                    if tasks.get(key) is t:
                        del tasks[key]
                        removed.append(t)
                if not tasks:
                    self.call_tasks.pop(cid, None)
        removed.clear()

    def _schedule_prune_call_tasks(self):
        """Wakes a dedicated off-pump daemon thread to prune finished or
        closed-loop callback tasks without blocking the event reader,
        application callers, or callback pool workers, and without queuing
        unbounded work."""
        if not self.call_tasks:
            return
        self._prune_event.set()
        if self._prune_thread is None:
            with self.host_lock:
                if self._prune_thread is None:
                    t = threading.Thread(
                        target=self._prune_worker,
                        name="baml-native-prune",
                        daemon=True,
                    )
                    try:
                        t.start()
                    except RuntimeError:
                        return
                    self._prune_thread = t

    def _prune_worker(self):
        ev = self._prune_event
        while True:
            ev.wait()
            ev.clear()
            try:
                self._prune_call_tasks()
            except BaseException:  # noqa: BLE001
                traceback.print_exc()

    def _ensure_pump_thread(self):
        if self.pump_thread is None:
            with self.host_lock:
                if self.pump_thread is None:
                    self.pump_thread = threading.Thread(target=self._pump_thread, name="baml-native-events", daemon=True)
                    self.pump_thread.start()

    def attach(self, loop):
        try:
            loop.add_reader(self.fd, self.drain, loop)
        except NotImplementedError:
            # A loop without readers (Windows' proactor): the event thread
            # reads instead.
            self._ensure_pump_thread()
        self.loops.add(loop)
        # A new loop (each `asyncio.run` makes one): forget tasks of loops
        # that closed before their done callbacks ran.
        if self.call_tasks:
            self._schedule_prune_call_tasks()

    def _sysop_send(self, op_id, status, data=b""):
        fn = self._sysop_complete
        if fn is None:
            return
        if isinstance(data, str):
            data = data.encode("utf-8")
        elif not isinstance(data, bytes):
            data = bytes(data)
        fn(op_id, status, data, len(data))

    def _on_sysop(self, op_id, tag, data):
        kind = tag & 0xFFFFFFFF
        verb = (tag >> 32) & 0xFFFFFFFF
        handler = self._sysop_handlers.get(kind)
        if kind == _SYSOP_KIND_HTTP:
            if verb == 2:  # abort
                loop = task = close_fn = None
                with self._http_lock:
                    state = self._http_ops.get(op_id)
                    if state is not None:
                        state["aborted"] = True
                        state["cond"].notify_all()
                        loop = state["loop"]
                        task = state["task"]
                        close_fn = state["close"]
                if loop is not None and task is not None:
                    try:
                        loop.call_soon_threadsafe(task.cancel)
                    except RuntimeError:
                        pass
                if close_fn is not None:
                    try:
                        close_fn()
                    except BaseException:
                        pass
                return
            if verb == 1:  # pull
                credits = int.from_bytes(data[:4], "little") if len(data) >= 4 else 1
                with self._http_lock:
                    state = self._http_ops.get(op_id)
                    if state is not None:
                        state["credits"] = min(0xFFFFFFFF, state["credits"] + credits)
                        state["cond"].notify_all()
                return
            if verb == 0:  # start
                if handler is None:
                    self._sysop_send(op_id, _SYSOP_STATUS_ERROR, b"no Python HTTP sysop handler registered")
                    return
                state = {
                    "aborted": False,
                    "credits": 0,
                    "cond": threading.Condition(self._http_lock),
                    "loop": None,
                    "task": None,
                    "close": None,
                }
                with self._http_lock:
                    self._http_ops[op_id] = state
                threading.Thread(
                    target=self._run_http_sysop,
                    args=(op_id, state, handler, data),
                    daemon=True,
                ).start()
                return
        if kind == _SYSOP_KIND_ENV:
            if verb == 1:  # ENV_CANCEL
                return
            if verb == 0:
                if handler is None:
                    self._sysop_send(op_id, _SYSOP_STATUS_END, b"")
                    return
                threading.Thread(
                    target=self._run_env_sysop,
                    args=(op_id, handler, data),
                    daemon=True,
                ).start()
                return
        if handler is not None:
            threading.Thread(
                target=handler,
                args=(verb, op_id, data, self._sysop_send),
                daemon=True,
            ).start()
        elif op_id:
            self._sysop_send(op_id, _SYSOP_STATUS_ERROR, f"no Python sysop handler for kind {kind}".encode("utf-8"))

    def _run_env_sysop(self, op_id, handler, data):
        try:
            key = data.decode("utf-8", errors="replace")
            val = handler(key)
            if val is None:
                self._sysop_send(op_id, _SYSOP_STATUS_END, b"")
            else:
                self._sysop_send(op_id, _SYSOP_STATUS_DATA, str(val).encode("utf-8"))
        except BaseException as e:  # noqa: BLE001
            self._sysop_send(op_id, _SYSOP_STATUS_ERROR, str(e).encode("utf-8"))

    def _wait_http_credit(self, state):
        with self._http_lock:
            while not state["aborted"] and state["credits"] == 0:
                state["cond"].wait()
            if state["aborted"]:
                return False
            if state["credits"] < 0xFFFFFFFF:
                state["credits"] -= 1
            return True

    def _run_http_awaitable(self, state, awaitable):
        loop = asyncio.new_event_loop()
        try:
            async def _runner():
                task = asyncio.ensure_future(awaitable, loop=loop)
                with self._http_lock:
                    if state["aborted"]:
                        task.cancel()
                    else:
                        state["loop"] = loop
                        state["task"] = task
                try:
                    return await task
                finally:
                    with self._http_lock:
                        state["loop"] = None
                        state["task"] = None

            return loop.run_until_complete(_runner())
        finally:
            loop.close()

    def _run_http_sysop(self, op_id, state, handler, data):
        try:
            if len(data) < 4:
                self._sysop_send(op_id, _SYSOP_STATUS_ERROR, b"malformed HTTP sysop request")
                return
            json_len = int.from_bytes(data[:4], "little")
            meta = json.loads(data[4 : 4 + json_len].decode("utf-8"))
            req = {
                "method": meta.get("method", "GET"),
                "url": meta.get("url", ""),
                "headers": [tuple(pair) for pair in meta.get("headers", [])],
                "body": data[4 + json_len :],
                "timeout_ms": meta.get("timeout_ms"),
                "connect_timeout_ms": meta.get("connect_timeout_ms"),
            }
            resp = handler(req)
            if inspect.isawaitable(resp):
                try:
                    resp = self._run_http_awaitable(state, resp)
                except asyncio.CancelledError:
                    return
            with self._http_lock:
                if state["aborted"]:
                    return
                if hasattr(resp, "close") and callable(resp.close):
                    state["close"] = resp.close
            # Normalize dict, tuple, or requests/httpx Response object.
            url = req["url"]
            headers = []
            body = b""
            if isinstance(resp, dict):
                status = int(resp.get("status", 200))
                url = str(resp.get("url", url))
                raw_h = resp.get("headers", [])
                headers = list(raw_h.items()) if isinstance(raw_h, dict) else list(raw_h)
                body = resp.get("body", b"")
            elif isinstance(resp, tuple):
                if len(resp) == 2:
                    status, body = int(resp[0]), resp[1]
                else:
                    status, raw_h, body = int(resp[0]), resp[1], resp[2]
                    headers = list(raw_h.items()) if isinstance(raw_h, dict) else list(raw_h)
            else:
                status = int(getattr(resp, "status_code", getattr(resp, "status", 200)))
                url = str(getattr(resp, "url", url))
                raw_h = getattr(resp, "headers", ())
                headers = list(raw_h.items()) if hasattr(raw_h, "items") else list(raw_h)
                if hasattr(resp, "iter_content"):
                    body = resp.iter_content(chunk_size=16384)
                elif hasattr(resp, "iter_bytes"):
                    body = resp.iter_bytes()
                elif hasattr(resp, "aiter_bytes"):
                    body = resp.aiter_bytes()
                elif hasattr(resp, "content"):
                    body = resp.content
                elif hasattr(resp, "text"):
                    body = resp.text
            head_json = json.dumps({
                "status": status,
                "url": url,
                "headers": [[str(k), str(v)] for k, v in headers],
            }).encode("utf-8")
            self._sysop_send(op_id, _SYSOP_STATUS_DATA, head_json)
            if isinstance(body, (bytes, bytearray)):
                if not self._wait_http_credit(state):
                    return
                self._sysop_send(op_id, _SYSOP_STATUS_END, bytes(body))
            elif isinstance(body, str):
                if not self._wait_http_credit(state):
                    return
                self._sysop_send(op_id, _SYSOP_STATUS_END, body.encode("utf-8"))
            elif body is None:
                if not self._wait_http_credit(state):
                    return
                self._sysop_send(op_id, _SYSOP_STATUS_END, b"")
            elif hasattr(body, "__aiter__"):
                async def _drain_async():
                    ait = body.__aiter__()
                    try:
                        while True:
                            if not await asyncio.to_thread(self._wait_http_credit, state):
                                return
                            while True:
                                try:
                                    chunk = await ait.__anext__()
                                except StopAsyncIteration:
                                    if not state["aborted"]:
                                        self._sysop_send(op_id, _SYSOP_STATUS_END, b"")
                                    return
                                if state["aborted"]:
                                    return
                                if chunk:
                                    self._sysop_send(op_id, _SYSOP_STATUS_DATA, chunk)
                                    break
                    finally:
                        aclose = getattr(ait, "aclose", None)
                        if callable(aclose):
                            try:
                                await aclose()
                            except BaseException:
                                pass

                try:
                    self._run_http_awaitable(state, _drain_async())
                except asyncio.CancelledError:
                    return
            else:
                it = iter(body)
                try:
                    while True:
                        if not self._wait_http_credit(state):
                            return
                        while True:
                            try:
                                chunk = next(it)
                            except StopIteration:
                                if not state["aborted"]:
                                    self._sysop_send(op_id, _SYSOP_STATUS_END, b"")
                                return
                            if state["aborted"]:
                                return
                            if chunk:
                                self._sysop_send(op_id, _SYSOP_STATUS_DATA, chunk)
                                break
                finally:
                    close_it = getattr(it, "close", None)
                    if callable(close_it):
                        try:
                            close_it()
                        except BaseException:
                            pass
        except TimeoutError:
            if not state["aborted"]:
                self._sysop_send(op_id, _SYSOP_STATUS_TIMEOUT, b"timeout")
        except BaseException as e:  # noqa: BLE001
            if not state["aborted"]:
                self._sysop_send(op_id, _SYSOP_STATUS_ERROR, str(e).encode("utf-8"))
        finally:
            close_fn = None
            with self._http_lock:
                self._http_ops.pop(op_id, None)
                close_fn = state["close"]
                state["close"] = None
            if close_fn is not None:
                try:
                    close_fn()
                except BaseException:
                    pass

    def _pump_thread(self):
        """The event reader of a program with no event loop (and for late
        host calls). Waits with `selectors` (any descriptor number); if it
        stops for any reason, the library is marked unusable, loudly."""
        import selectors

        try:
            sel = selectors.DefaultSelector()
            sel.register(self.fd, selectors.EVENT_READ)
            while not self.broken:
                sel.select(1.0)
                self.drain(None, block=True)
        except BaseException as e:  # noqa: BLE001 - never die silently
            if not self.broken:
                self.fail_all(f"the event thread stopped: {e!r}")
                traceback.print_exc()

    def drain(self, loop, block=False):
        """Pops every queued event and hands each to whom it is for. Runs
        in a loop's reader callback (`loop` set) or the event thread."""
        if not self.drain_lock.acquire(blocking=block):
            return
        drained = False
        try:
            drained = self._drain(loop)
        except Exception as e:  # noqa: BLE001 - a pump that stops must not strand its calls
            self.fail_all(f"the event pump stopped: {e!r}")
            traceback.print_exc()
            if loop is not None:
                try:
                    loop.remove_reader(self.fd)
                except Exception:
                    pass
        finally:
            self.drain_lock.release()
        if drained and self.call_tasks:
            self._schedule_prune_call_tasks()

    def _drain(self, loop):
        ev, pev = self.ev, self.pev
        while True:
            buf = self.evbuf
            rc = self._next_event(pev, buf, len(buf))
            if rc == _EMPTY:
                if len(buf) > 65536:
                    self.evbuf = ctypes.create_string_buffer(4096)
                return True
            if rc == _TOO_SMALL:
                self.evbuf = ctypes.create_string_buffer(max(ev.len, 2 * len(buf)))
                continue
            if rc != _OK:
                self.fail_all(f"the event pump stopped: baml_lib_next_event returned {rc}")
                return False
            kind = ev.kind
            if kind == _EVENT_HOST_CALL:
                self._on_host_call(ev, buf[: ev.len])
                continue
            if kind == _EVENT_HOST_VALUE_DROPPED:
                _host_value_dropped(self, ev.host_fn)
                continue
            if kind == _EVENT_HOST_FN_DROPPED:
                # The library let go of the closure: the Python function is
                # released once no host call to it is still running (those
                # hold it themselves), with the handles its replies pinned.
                self.host_fns.pop(ev.host_fn, None)
                continue
            if kind == _EVENT_UNHANDLED:
                _report_unhandled(ev.status, buf[: ev.len])
                continue
            if kind == _EVENT_SYSOP:
                self._on_sysop(ev.reply, ev.host_fn, bytes(buf[: ev.len]))
                continue
            if kind != _EVENT_FINISHED:
                continue  # a kind this runtime does not know
            cid = ev.call
            status, data = ev.status, buf[: ev.len]
            gone = None
            early = False
            with self.lock:
                self.running.pop(cid, None)
                target = self.pending.pop(cid, None)
                dec = self.decoders.pop(cid, None)
                if target is None:
                    gone = self.abandoned.pop(cid, None)
                    if gone is None:
                        self.early[cid] = _Payload(self, status, data, functools.partial(self._discard_with, None))
                        early = True
            if early:
                continue
            if gone is not None:
                # Nobody waits: decode and drop, releasing what it holds.
                dec, pins = gone
                self._discard(status, data, dec, None)
                if pins:
                    _unpin(pins)
                continue
            r = _Payload(self, status, data, functools.partial(self._discard_with, dec))
            if isinstance(target, _SyncWaiter):
                target.set_result(r)
                continue
            if target.get_loop() is loop:
                _set_result_or_discard(self, target, r, dec)
            else:
                try:
                    target.get_loop().call_soon_threadsafe(_set_result_or_discard, self, target, r, dec)
                except Exception:  # noqa: BLE001 - its loop is closed (or fails): one result, not the reader
                    _set_result_or_discard(self, None, r, dec)


class _NotAccepted(Exception):
    """The library did not take the call (not initialized)."""


_POOL_MAX = min(32, (os.cpu_count() or 4) * 2)


class _SyncCall:
    """A sync call in flight: its open sequence number while the library
    runs it (None while one of its callbacks runs)."""

    __slots__ = ("seq", "cancel", "deadline")

    def __init__(self, seq, cancel=None, deadline=None):
        self.seq = seq
        # The call's cancel token and monotonic deadline: a coroutine callback
        # the call waits on is cancelled when either fires.
        self.cancel = cancel
        self.deadline = deadline


class _Payload:
    """Bytes the library handed over that are not decoded yet: a result or a
    host call's arguments. It holds an open sequence number (host value drop
    notices read after it wait for it) and owns the handles and host values
    the bytes name. `take()` hands them to the code that decodes them, which
    closes the number. A payload collected without being taken (the event
    loop it was posted to closed before running it, a task destroyed while
    its result waited, a queue dropped at exit) runs `lost` then, which
    decodes and drops it (releasing what it names) and closes the number."""

    __slots__ = ("status", "data", "seq", "lost")

    def __init__(self, st, status, data, lost):
        self.status = status
        self.data = data
        self.lost = lost
        self.seq = st._open()

    def take(self):
        self.lost = None
        return self.status, self.data, self.seq

    def __del__(self):
        lost, self.lost = self.lost, None
        if lost is not None and not _exiting:
            try:
                lost(self.status, self.data, self.seq)
            except BaseException:  # noqa: BLE001 - a finalizer must not raise
                pass


def _set_result_or_discard(st, fut, r, dec):
    """Hands a result (a `_Payload`) to its waiter; one nobody waits for any
    more (the awaiting task was cancelled, which cancels the future) is
    decoded and dropped, releasing what it holds."""
    if fut is None or fut.done():
        status, data, seq = r.take()
        st._discard(status, data, dec, seq)
    else:
        fut.set_result(r)


def _run_coroutine_elsewhere(coro, ctx, cancel=None, deadline=None):
    """Runs a coroutine a host function returned during a sync call to
    completion on an event loop of its own, on a thread of its own, in a
    copy of the call's context (as today's back end does). When the call
    has a cancel token or deadline, the coroutine is cancelled once either
    fires (the library does not tell a thread that waits in a callback that
    its call ended), as today's back end cancels it."""
    out = []
    started = []

    async def guarded():
        started.append((asyncio.get_running_loop(), asyncio.current_task()))
        return await coro

    def main():
        try:
            run = (ctx.copy() if ctx is not None else contextvars.copy_context()).run
            out.append((True, run(asyncio.run, guarded())))
        except BaseException as e:  # noqa: BLE001
            out.append((False, e))

    t = threading.Thread(target=main, name="baml-native-callback", daemon=True)
    t.start()
    if cancel is None and deadline is None:
        t.join()
    else:
        fired = False
        while True:
            if not fired and deadline is not None:
                left = deadline - time.monotonic()
                wait = 0.005 if left <= 0 else min(0.01, left)
            else:
                wait = 0.01
            t.join(wait)
            if not t.is_alive():
                break
            if not fired and started:
                should_cancel = deadline is not None and time.monotonic() >= deadline
                if not should_cancel and cancel is not None:
                    try:
                        should_cancel = bool(cancel.is_cancelled_sync())
                    except BaseException:  # noqa: BLE001 - a released token cannot fire
                        should_cancel = False
                if should_cancel:
                    fired = True
                    loop, task = started[0]
                    try:
                        loop.call_soon_threadsafe(task.cancel)
                    except RuntimeError:
                        pass
    ok, v = out[0]
    if not ok:
        raise v
    return v


_NO_SPEC = FnSpec((), "")
_UNTYPED_FN = FnSpec(None, "function")


_STALE = "the library was built from another version of the program (regenerate the SDK or repack the library): "
_CANCELLED = "baml.panics.Cancelled"
_OPTIONS = frozenset(("trace", "cancel", "timeout_ms"))


class _Opts:
    """`_baml`, checked and taken when the call starts, before its arguments
    are encoded (as today): the deadline's clock starts then too."""

    __slots__ = ("opts", "t0", "timeout")

    def __init__(self, opts, timeout):
        self.opts = opts
        self.timeout = timeout
        self.t0 = time.monotonic()

    def get(self, key, default=None):
        return self.opts.get(key, default)


def start(opts):
    """Called once per call, before its arguments are encoded: checks the
    options and opens the call's pending frame (`_begin`)."""
    if opts is not None and type(opts) is not _Opts:
        opts = _as_opts(opts)
    st = getattr(_pending, "s", None)
    if st is None:
        st = _pending.s = []
    st.append(None)  # the call's frame (`_begin`)
    return opts


def _as_opts(opts):
    if opts is None or type(opts) is _Opts:
        return opts
    _check_options(opts)
    t = opts.get("timeout_ms")
    if t is not None:
        _check_timeout(t)
    return _Opts(opts, t)


def _deadline(opts):
    """The call's deadline for the library, in ms (0: none), from what is
    left of `timeout_ms` since the call started. A deadline that has
    already passed (`timeout_ms=0`, or encoding took longer) fails the call
    before it runs, as today (`_ExpiredDeadline`)."""
    if opts.timeout is None:
        return 0
    left = opts.timeout - (time.monotonic() - opts.t0) * 1000.0
    if opts.timeout == 0 or left <= 0:
        raise _ExpiredDeadline()
    return max(1, int(left))


class _ExpiredDeadline(Exception):
    pass


def _check_options(opts):
    """`_baml` options, checked as today's SDK checks them. `timeout_ms` is
    the call's deadline in the library: the call ends TimedOut where it
    next waits (sleep, I/O, await, a host call); code that only computes
    runs on. `trace` is accepted and ignored (tracing is not wired to the
    native library). `cancel` is a `baml.spawn.CancelToken` the library
    returned: it goes with the call as its options block, and the call ends
    Cancelled when the token fires."""
    if not isinstance(opts, dict):
        raise TypeError("_baml must be a dictionary or None")
    unknown = opts.keys() - _OPTIONS
    if unknown:
        raise TypeError(f"unknown _baml controls: {sorted(unknown, key=str)!r}")
    trace = opts.get("trace")
    if trace is not None and not isinstance(trace, BamlRef):
        raise TypeError("_baml['trace'] must be trace.Options, trace.ReservedSpan or None")
    cancel = opts.get("cancel")
    if cancel is not None:
        cls = _cancel_token_class()
        if cls is None or not isinstance(cancel, cls):
            raise TypeError("cancel must be a generated baml.spawn.CancelToken")


def _cancel_token_class():
    """The SDK's `baml.spawn.CancelToken` (None when it has none)."""
    try:
        import importlib

        return importlib.import_module((__package__ or "") + ".baml.spawn").CancelToken
    except (ImportError, AttributeError):
        return None


_TARGET_OPTIONS = 0x100


def _call_options(st, kind, args, opts):
    """`kind` and `args` with the call's options block in front (today: the
    `cancel` token, option bit 0), or unchanged when it has none. The
    token's handle is pinned with the call's arguments."""
    token = opts.get("cancel") if opts is not None else None
    if token is None:
        return kind, args
    if "call_options" not in (st.describe.get("capabilities") or ()):
        raise NativeUnavailableError(
            f"`_baml={{'cancel': ...}}` is not available with the BAML library {st.path}: it takes no call "
            "options (no `call_options` in its capabilities); repack it with this BAML"
        )
    try:
        h = handle_of(token, _cancel_token_class())
    except ArgError as e:
        raise TypeError(f"_baml['cancel']: {e}") from None
    return kind | _TARGET_OPTIONS, _U32p(1) + _U32p(1) + _U64p(h) + bytes(args)


def unknown_arguments(fqn, extra):
    """An argument the function does not declare: a BAML `InvalidArgument`,
    as today's SDK raises it."""
    message = f"{fqn}: unknown argument(s) {', '.join(sorted(extra))}"
    st = _state
    value = st.instance_by_name("baml.errors.InvalidArgument", {"message": message}) if st else message
    raise BamlError(value, class_name="baml.errors.InvalidArgument")


def missing_argument(fqn, name):
    """A required argument not given: a BAML `InvalidArgument`, as today."""
    message = f"{fqn}: missing required argument `{name}`"
    st = _state
    value = st.instance_by_name("baml.errors.InvalidArgument", {"message": message}) if st else message
    raise BamlError(value, class_name="baml.errors.InvalidArgument")


class ArgError(TypeError):
    """A value the SDK refuses while it encodes arguments (a wrong type, a
    member that does not fit). A union tries the next member only on this,
    and only this is reported as an invalid argument: an exception raised by
    user code (a property, a nested BAML call) passes through unchanged.

    `where` is the path to the refused value inside the argument (`.tags`,
    `[1]`), outermost first. Each container adds its part as the error
    leaves it, in an `except` clause: nothing on the success path. `param`
    is the parameter, where the encoder of several sets it."""

    where = ()
    param = None


def at_field(e, name):
    """`e` left the field `name` of a class value."""
    e.where = ("." + name,) + e.where


def at_index(e, j):
    """`e` left item `j` of a tuple."""
    e.where = (f"[{j}]",) + e.where


def at_item(e, xs, x):
    """`e` left the item `x` of the list `xs`: its index is found now, the
    first item that is `x` (an earlier one that is the same object would
    have failed first)."""
    for j, y in enumerate(xs):
        if y is x:
            at_index(e, j)
            return
    e.where = ("[?]",) + e.where


def at_entry(e, k, key_ok):
    """`e` left the entry of key `k` of a map: its value, else (`key_ok`
    false) the key itself."""
    text = repr(k)
    if len(text) > 40:
        text = text[:37] + "..."
    e.where = ((f"[{text}]" if key_ok else f" (key {text})"),) + e.where


def where_text(e):
    """`e` with the path to the refused value: `.tags[1]: expected str, got
    int 7`."""
    if not e.where:
        return str(e)
    return f"{''.join(e.where)}: {e}"


# What a union member that does not fit the value raises while it is written:
# the next member is tried.
MISMATCH = (ArgError,)


def bad_value(want, x) -> typing.NoReturn:
    """A value of the wrong type for its position, named as today does."""
    text = repr(x)
    if len(text) > 60:
        text = text[:57] + "..."
    raise ArgError(f"expected {want}, got {type(x).__name__} {text}")


def is_int(x):
    """An int subclass that today's back end takes as an int: not a bool, not
    an enum member (an IntEnum)."""
    return isinstance(x, int) and not isinstance(x, (bool, enum.Enum))


def is_str(x):
    """A str subclass that today's back end takes as a str: not an enum member."""
    return isinstance(x, str) and not isinstance(x, enum.Enum)


def as_int(x):
    if is_int(x):
        return int(x)
    bad_value("int", x)


def as_str(x):
    if is_str(x):
        return str(x)
    bad_value("str", x)


def as_float(x):
    """A float position, as today's back end checks it: a float (or a float
    subclass), or an int a double holds exactly (2**70 is, 2**60 + 1 is not);
    never a bool, Decimal, Fraction or IntEnum."""
    if isinstance(x, float):
        return float(x)
    if type(x) is int:
        try:
            f = float(x)
        except OverflowError:
            f = None
        if f is not None and int(f) == x:
            return f
    bad_value("float", x)


def check_json(v):
    """A `baml.json.json` position: the value must be json, as today's back
    end checks it (`None`, `bool`, `int`, a finite `float`, `str`, lists of
    json and dicts with `str` keys, at most 256 levels deep). Raises ArgError
    naming the first place that is not json."""
    stack = [(v, "$", 0)]
    while stack:
        x, at, depth = stack.pop()
        if depth > 256:
            raise ArgError(f"a json value is nested too deeply (at {at})")
        t = type(x)
        if x is None or t is bool or t is str or isinstance(x, (bool, str)):
            continue
        if isinstance(x, int):
            continue
        if isinstance(x, float):
            if x != x or x in (float("inf"), float("-inf")):
                raise ArgError(f"a json value cannot hold {x!r} (at {at}): NaN and infinities are not json")
            continue
        if isinstance(x, list):
            for k in range(len(x) - 1, -1, -1):
                stack.append((x[k], f"{at}[{k}]", depth + 1))
            continue
        if isinstance(x, Mapping):
            for k, y in x.items():
                if not isinstance(k, str):
                    raise ArgError(f"a json object key must be a str, not {type(k).__name__} (at {at})")
                stack.append((y, f"{at}[{k!r}]", depth + 1))
            continue
        raise ArgError(f"{t.__name__} is not a json value (at {at})")


NOFIELD = object()


def missing_field(name) -> typing.NoReturn:
    raise ArgError(f"requires field `{name}`")


def is_mapping(v):
    return isinstance(v, Mapping)


class _Cffi:
    """The hot `baml_lib_call_sync` through cffi (ABI mode, no compiler),
    used when cffi is installed: about 2x cheaper per call than ctypes
    (measured: 0.42 against 0.80 µs for the raw call). Everything else
    stays on ctypes."""

    def __init__(self, ffi, lib):
        self.ffi = ffi
        self.call = lib.baml_lib_call_sync
        self.reply = lib.baml_lib_reply_sync
        self.take = lib.baml_lib_take
        self.slots = []

    def loop(self, st, kind, target, args, timeout, call):
        """`baml_lib_call_sync` and its host calls: (status, bytes, call id)."""
        ffi = self.ffi
        try:
            out, res = self.slots.pop()
        except IndexError:
            out, res = ffi.new("uint8_t[]", _SLOT_CAP), ffi.new("baml_lib_result *")
        try:
            rc = self.call(kind, target, args, len(args), timeout, out, _SLOT_CAP, res)
            if rc < 0:
                raise _NotAccepted()
            while True:
                n = res.len
                if rc == _OK or rc == _HOST_CALL:
                    data = ffi.buffer(out, n)[:]
                elif rc == _TOO_SMALL:
                    big = ffi.new("uint8_t[]", n)
                    key = res.reply if res.kind == _EVENT_HOST_CALL else res.call
                    rc2 = self.take(key, big, n, ffi.NULL)
                    if rc2 != _OK:
                        raise RuntimeError(f"baml_lib_take failed ({rc2})")
                    data = ffi.buffer(big, n)[:]
                else:
                    raise RuntimeError(f"baml_lib_call_sync failed ({rc})")
                if res.kind != _EVENT_HOST_CALL:
                    return res.status, data, res.call
                status, answer, tokens, rpins = st.run_host_call_here(res.host_fn, res.call, data, call)
                if tokens:
                    _commit_tokens(st, tokens)
                st._close(call.seq)
                call.seq = st._open()
                try:
                    rc = self.reply(res.reply, status, answer, len(answer), out, _SLOT_CAP, res)
                finally:
                    if rpins:
                        _unpin(rpins)
                if rc in (_UNKNOWN_REPLY, _WRONG_REPLY) and tokens:
                    _uncommit_tokens(st, tokens)
                if rc < 0 or rc in (_UNKNOWN_REPLY, _WRONG_REPLY):
                    raise RuntimeError(f"baml_lib_reply_sync failed ({rc})")
        finally:
            self.slots.append((out, res))


def _load_cffi(path):
    if os.environ.get("BAML_NATIVE_NO_CFFI"):
        return None
    try:
        import cffi
    except ImportError:
        return None
    ffi = cffi.FFI()
    ffi.cdef(
        "typedef struct { uint64_t call; uint32_t status; uint32_t kind; uint64_t len; uint64_t reply;"
        " uint64_t host_fn; } baml_lib_result;"
        "int32_t baml_lib_call_sync(uint32_t, uint64_t, const uint8_t *, size_t, uint64_t, uint8_t *, size_t,"
        " baml_lib_result *);"
        "int32_t baml_lib_reply_sync(uint64_t, uint32_t, const uint8_t *, size_t, uint8_t *, size_t,"
        " baml_lib_result *);"
        "int32_t baml_lib_take(uint64_t, uint8_t *, size_t, size_t *);"
    )
    return _Cffi(ffi, ffi.dlopen(path, getattr(ffi, "RTLD_LOCAL", 0)))


def _check_timeout(timeout_ms):
    if isinstance(timeout_ms, bool) or not isinstance(timeout_ms, int) or not 0 <= timeout_ms <= 2_147_483_647:
        raise ValueError("timeout_ms must be an integer in 0…2147483647 or None")


_TRACE_LINE_RE = re.compile(r'^File "(?P<file>[^"]*)", line (?P<line>\d+), in (?P<func>.+)$')


def _decode_trace(data, p):
    """Reads an optional trailing stack-trace block appended after a thrown
    or panicked value (`u32` count, then length-prefixed UTF-8 trace lines)."""
    if p + 4 > len(data):
        return []
    try:
        n = _U32u(data, p)[0]
        p += 4
        out = []
        for _ in range(n):
            s, p = d_str(data, p)
            out.append(s)
        return out
    except Exception:  # noqa: BLE001 - malformed trailer ignored
        return []


def _baml_tb(trace):
    """Synthesizes a Python traceback chain for BAML stack frames so
    `traceback.format_exception` renders `.baml` source locations inline."""
    tb = None
    for entry in reversed(trace):
        m = _TRACE_LINE_RE.match(entry)
        if m is None:
            continue
        filename = m.group("file")
        lineno = max(int(m.group("line")), 1)
        func = m.group("func")
        code = compile("raise RuntimeError()", filename, "exec").replace(
            co_name=func, co_firstlineno=lineno
        )
        try:
            exec(code, {})
        except RuntimeError as err:
            frame_tb = err.__traceback__.tb_next if err.__traceback__ is not None else None
            if frame_tb is not None:
                tb = types.TracebackType(tb, frame_tb.tb_frame, frame_tb.tb_lasti, lineno)
    return tb


def _call_host_fn(h, args):
    """Invokes a host callback, forwarding optional parameters by keyword and
    omitting any argument whose BAML caller left it unset (`_OMITTED`)."""
    opt = h.spec.optional
    if not opt or not any(opt):
        return h.fn(*args)
    pos = []
    kw = {}
    names = h.spec.names or ()
    for i, v in enumerate(args):
        if i < len(opt) and opt[i]:
            if v is not _OMITTED:
                name = names[i] if i < len(names) and names[i] is not None else f"arg{i}"
                kw[name] = v
        else:
            pos.append(v)
    return h.fn(*pos, **kw)


def raise_status(status, data, fqn, asynchronous=False, timeout_ms=None, fid=None):
    """Turns a finished call's status into the exception today's SDK raises."""
    if status == THREW:
        t = _state.throws_by_fid.get(fid) if _state is not None and fid is not None else None
        value, p = _state.decode_slot(data, 0, t)
        trace = _decode_trace(data, p)
        err = BamlError(value, baml_trace=trace, class_name=_class_name(value))
        tb = _baml_tb(trace)
        if tb is not None:
            raise err.with_traceback(tb)
        raise err
    if status == PANICKED:
        value, p = _state.decode_slot(data, 0, None)
        trace = _decode_trace(data, p)
        cname = _class_name(value)
        # A cancellation a nested call let through (a callback that did not
        # catch it) is the Cancelled panic: raised as a cancellation, as today.
        cls = BamlCancelledError if cname == _CANCELLED else BamlPanic
        panic = cls(value, baml_trace=trace, class_name=cname)
        # The bytes it came in (value only, without any trailing trace): a
        # callback it passes through sends them back unchanged (a PANIC reply).
        _mark_panic(panic, bytes(data[:p]))
        if cls is BamlCancelledError and asynchronous:
            err = asyncio.CancelledError(str(panic))
            err.reason = panic
            raise err
        tb = _baml_tb(trace)
        if tb is not None:
            raise panic.with_traceback(tb)
        raise panic
    if status in (CANCELLED, TIMED_OUT):
        cls = BamlCancelledError if status == CANCELLED else BamlTimeoutError
        what = "cancelled" if status == CANCELLED else (
            "timed out" if timeout_ms is None else f"timed out after {timeout_ms} ms"
        )
        message = f"{fqn}: {what}"
        value = _state.cancelled_value(message) if _state else what
        reason = cls(value, class_name=_CANCELLED)
        # A callback that lets it through ends the outer call with the
        # Cancelled panic, as today's back end does (a PANIC reply).
        raw = _state.panic_bytes(_CANCELLED, {"message": message}) if _state else None
        if raw is not None:
            _mark_panic(reason, raw)
        if asynchronous:
            err = asyncio.CancelledError(str(reason))
            err.reason = reason
            raise err
        raise reason
    if status == EXITED:
        sys.stdout.flush()
        sys.stderr.flush()
        code = _I64u(data, 0)[0]
        # As the default back end: a code that does not fit an i32 exits 1.
        os._exit(code if -(1 << 31) <= code < (1 << 31) else 1)
    if status == REFUSED:
        msg = bytes(data).decode(errors="replace")
        raise BamlRefusedError(f"{fqn}: {msg}")
    raise RuntimeError(f"{fqn}: unknown call status {status}")


def _mark_panic(panic, raw):
    """`raw`: the bytes of the panic, sent back as they are when a callback
    lets it through; only while the user has not changed it (its value or
    its args), else today's back end sends the changed value."""
    panic._baml_bytes = raw
    panic._baml_seen = (panic._value, panic.args)


def _panic_raw(exc):
    raw = getattr(exc, "_baml_bytes", None)
    if raw is None:
        return None
    seen = getattr(exc, "_baml_seen", None)
    if seen is None or seen[0] is not getattr(exc, "_value", None) or seen[1] != exc.args:
        return None
    return raw


def _class_name(value):
    if isinstance(value, (View, _InterfaceProxyMixin)):
        value = value._baml_target
    if isinstance(value, BamlRef):
        qn = getattr(value, "_baml_qn", None)
        if qn:
            return _state.fqn(qn) if _state is not None else qn
        rt = getattr(value, "_baml_realized_ty", None)
        if rt is not None and rt.get("kind") == "class":
            rqn = rt["head"].get("qualified_name")
            if rqn:
                return _state.fqn(rqn) if _state is not None else rqn
        tid = getattr(value, "_baml_inst_tid", None)
        if _state is not None and tid is not None and tid < len(_state.types):
            return _state.fqn(_state.types[tid]["qualified_name"])
        return type(value).__name__
    if isinstance(value, NativeObject):
        return value.class_name
    if _state is None:
        return None
    # A class decoded by type, or an enum value (thrown enums name their enum).
    qn = _state.class_qn.get(type(value)) or _state.name_of_host(type(value))
    return _state.fqn(qn) if qn else None


def bad_argument(fqn, err, param=None):
    """An argument the encoder could not write (wrong type, out of range),
    with where: `p.tags[1]: expected str, got int 7`."""
    if param is None:
        return TypeError(f"{fqn}: invalid argument: {where_text(err)}")
    return TypeError(f"{fqn}: invalid argument: {param}{''.join(err.where)}: {err}")


# ----------------------------------------------------------------------------
# Loading
# ----------------------------------------------------------------------------

_state: typing.Optional[_State] = None
_load_error: typing.Optional[BaseException] = None
# Re-entrant: loading allocates, and a collection there can run a finalizer
# that makes the first BAML call on this thread (`_loading` refuses it).
_init_lock = threading.RLock()
_loading = threading.local()


def _after_fork_in_child():
    # The child has none of the library's worker threads, so a call that
    # waits would never end there (`baml_lib.h`, "fork").
    if _state is not None:
        _state.broken = (
            "this process was forked after the library was loaded; a forked child cannot use it "
            "(with multiprocessing, use the 'spawn' start method)"
        )


if hasattr(os, "register_at_fork"):
    os.register_at_fork(after_in_child=_after_fork_in_child)


def init(path=None, *, workers=0, max_calls=0, sysops=None):
    """Loads the program's library. Optional: the first call loads it with
    the defaults. `path` defaults to `$BAML_NATIVE_LIBRARY`, else
    `baml_program.<so|dylib|dll>` next to the generated package. `workers`
    (0: one per core) and `max_calls` (0: 16384) go to `baml_lib_init`.
    `sysops` optionally overrides host capabilities (e.g. `{"http": fn,
    "env": {"KEY": "VAL"}, "fs": "denied"}`)."""
    with _init_lock:
        if _state is not None:
            raise RuntimeError(f"the BAML library is already loaded from {_state.path}")
        return _load(path, workers, max_calls, sysops)


def _load(path, workers, max_calls, sysops=None):
    """Under `_init_lock` (re-entrant: a collection while this thread loads
    can run a finalizer that makes a BAML call on it). The guard is set
    before anything that can allocate, so such a call is refused with a
    clear error (the finalizer's call fails; the load goes on and loads the
    library once), never a second load."""
    global _state, _load_error
    if getattr(_loading, "on", False):
        # A finalizer the collector ran while this thread loads the library.
        raise RuntimeError("a BAML call was made while this thread loads the BAML library (from a finalizer)")
    if _load_error is not None:
        raise RuntimeError(f"the BAML library failed to load earlier: {_load_error}") from _load_error
    _loading.on = True
    try:
        from . import _baml_codecs

        path = path or os.environ.get("BAML_NATIVE_LIBRARY") or _default_library_path()
        if _state is not None:
            return _state
        try:
            _state = _State(path, workers, max_calls, _baml_codecs, sysops=sysops)
        except _OpenFailed:
            raise
        except BaseException as e:
            # Anything after the open is repeated as the cause of later calls.
            _load_error = e
            raise
    finally:
        _loading.on = False
    return _state


def ensure():
    if _state is not None:
        return _state
    with _init_lock:
        if _state is not None:
            return _state
        return _load(None, 0, 0)


def prepare(fi, fqn):
    """Called by a function's argument encoder until the function is known
    to be usable: loads the library, binds the tables, and says a function
    is not available before its arguments are read."""
    try:
        st = ensure()
        if st.fids[fi] < 0:
            st.unavailable(fi, fqn)
    except BaseException:
        _drop_pending()  # the frame `start` opened
        raise


def call_sync(fi, args, opts, fqn, dec=None):
    return (_state or ensure()).call_sync(fi, args, opts, fqn, dec)


def method(fi, mode, fqn, names, npos, instance, py_name, pnames=(), defaults=()):
    """The binding of a method the library runs (`Class.method`, `self`
    first for an instance method): the same argument rules as a free
    function's generated body."""

    def bind(args, kwargs):
        opts = kwargs.pop("_baml", None)
        if len(args) > npos:
            raise TypeError(f"{py_name}() takes {npos} positional argument(s) but {len(args)} were given")
        values = list(args) + [UNSET] * (len(names) - len(args))
        extra = {}
        for k, v in kwargs.items():
            try:
                i = names.index(k)
            except ValueError:
                extra[k] = v
                continue
            if i < len(args):
                raise TypeError(f"{py_name}() got multiple values for argument {k!r}")
            values[i] = v
        if extra:
            unknown_arguments(fqn, extra)
        return values, opts

    spec = function_spec(fi, fqn, pnames, defaults, mode)
    if mode == "async":
        if instance:

            async def bound(self, *args, **kwargs):
                values, opts = bind(args, kwargs)
                return await spec((self, *values), opts)

        else:

            async def bound(*args, **kwargs):
                values, opts = bind(args, kwargs)
                return await spec(tuple(values), opts)

    elif instance:

        def bound(self, *args, **kwargs):
            values, opts = bind(args, kwargs)
            return spec((self, *values), opts)

    else:

        def bound(*args, **kwargs):
            values, opts = bind(args, kwargs)
            return spec(tuple(values), opts)

    bound.__name__ = py_name
    bound.__qualname__ = py_name
    return bound


class View:
    """An object seen through one interface its class implements, as
    `obj.upcast(Interface)` returns it (BAML's `obj.upcast<Interface>()`):
    each method of that implementation, called on the object."""

    __slots__ = ("_baml_target",)

    def __init__(self, target):
        object.__setattr__(self, "_baml_target", target)

    def as_concrete(self, cls=None):
        """Returns the concrete underlying `BamlRef` (or narrows to `cls` / `None`)."""
        if cls is None:
            return self._baml_target
        return self._baml_target if isinstance(self._baml_target, cls) else None

    def realized_type(self):
        """Returns the concrete object's decoded `RealizedTy` dict."""
        fn = getattr(self._baml_target, "realized_type", None)
        return fn() if fn is not None else None

    def _iface_field_get(self, iface_qn: str, field_name: str):
        return self._baml_target._iface_field_get(iface_qn, field_name)

    def _iface_field_set(self, iface_qn: str, field_name: str, value) -> None:
        self._baml_target._iface_field_set(iface_qn, field_name, value)

    def __repr__(self):
        return f"<{type(self).__doc__ or 'view'} of {self._baml_target!r}>"

    def __eq__(self, other):
        return type(self) is type(other) and self._baml_target is other._baml_target

    def __hash__(self):
        return hash((type(self), id(self._baml_target)))


class _BoundViewMethod:
    """Binds a view method to `view._baml_target` while preserving `__getitem__`
    for generic methods on views."""

    __slots__ = ("_bound", "_target", "__name__", "__qualname__")

    def __init__(self, bound, target=None):
        self._bound = bound
        self._target = target
        self.__name__ = getattr(bound, "__name__", "")
        self.__qualname__ = getattr(bound, "__qualname__", self.__name__)

    def __get__(self, view, objtype=None):
        if view is None:
            return self
        return _BoundViewMethod(self._bound, view._baml_target)

    def __getitem__(self, key):
        spec = self._bound[key]
        if self._target is None:
            return spec
        if inspect.iscoroutinefunction(spec):

            async def _call(*args, **kwargs):
                return await spec(self._target, *args, **kwargs)

            return _call
        return lambda *args, **kwargs: spec(self._target, *args, **kwargs)

    def __call__(self, *args, **kwargs):
        if self._target is None:
            return self._bound(*args, **kwargs)
        return self._bound(self._target, *args, **kwargs)


def on_target(bound):
    """A view's method: `bound` (a method binding taking the instance
    first) called with the instance the view holds."""
    if isinstance(bound, _GenericBinding):
        return _BoundViewMethod(bound)
    if inspect.iscoroutinefunction(bound):

        async def method(view, *args, **kwargs):
            return await bound(view._baml_target, *args, **kwargs)

    else:

        def method(view, *args, **kwargs):
            return bound(view._baml_target, *args, **kwargs)

    method.__name__ = bound.__name__
    method.__qualname__ = bound.__qualname__
    return method


# A Python type as BAML writes it, for a generic interface's arguments
# given as types (`Into[str]`) rather than as BAML text (`Into["string"]`).
_UPCAST_TYPE_TEXT = {str: "string", int: "int", float: "float", bool: "bool", bytes: "uint8array", type(None): "null"}


def _upcast_arg_text(a):
    if isinstance(a, str):
        return a
    if a in _UPCAST_TYPE_TEXT:
        return _UPCAST_TYPE_TEXT[a]
    origin = typing.get_origin(a)
    if origin is not None:
        sub = typing.get_args(a)
        if origin in (list, typing.List, ListRef) and len(sub) == 1:
            return f"{_upcast_arg_text(sub[0])}[]"
        if origin in (dict, typing.Dict, MapRef) and len(sub) == 2:
            return f"map<{_upcast_arg_text(sub[0])}, {_upcast_arg_text(sub[1])}>"
        base = getattr(origin, "_baml_qn", None) or getattr(origin, "__name__", repr(origin))
        return f"{base}<{', '.join(_upcast_arg_text(x) for x in sub)}>"
    return getattr(a, "_baml_qn", None) or getattr(a, "__name__", repr(a))


def upcast(obj, interface, views):
    """`obj` through `interface` (a BAML interface token, a generic one
    subscripted with its arguments: `Into["string"]` or `Into[str]`):
    `views` maps (token FQN, argument texts) to the view class."""
    origin = typing.get_origin(interface) or interface
    fqn = getattr(origin, "__baml_interface_fqn__", None)
    if fqn is None:
        raise TypeError(f"upcast() takes a BAML interface, not {interface!r}")
    args = typing.get_args(interface)
    texts = tuple(_upcast_arg_text(a) for a in args)
    view = views.get((fqn, texts))
    if view is None:
        given = fqn + (f"<{', '.join(texts)}>" if texts else "")
        offered = ", ".join(f + (f"<{', '.join(a)}>" if a else "") for f, a in views)
        raise TypeError(f"{type(obj).__name__} does not implement {given} (it implements {offered})")
    return view(obj)


def _codecs():
    from . import _baml_codecs

    return _baml_codecs


def call_async(fi, args, opts, fqn, dec=None):
    return (_state or ensure()).call_async(fi, args, opts, fqn, dec)


# -- Format v7 export function bindings ----------------------------------------


def function_spec(fi, fqn, names, defaults, mode="sync") -> typing.Any:
    """The body of generated function `fi`: `call(args, opts)`, `args` a
    tuple in parameter order (UNSET where omitted). Format v7 flat wire slots:
    `u32 count` + `count` flat slots (`_SLOT_OMITTED` for defaulted params)."""
    ok = _codecs()._OK
    params = tuple(zip(names, defaults))
    n = len(params)

    if n == 0:
        _ZERO_ARGS = b"\x00\x00\x00\x00"

        def encode(args):
            if not ok[fi]:
                prepare(fi, fqn)
            return _ZERO_ARGS
    else:
        _COUNT_HDR = _U32p(n)

        def encode(args):
            if not ok[fi]:
                prepare(fi, fqn)
            st_cur = _state or ensure()
            ptys = st_cur.func_param_types[fi] if fi < len(st_cur.func_param_types) else ()
            w = bytearray(_COUNT_HDR)
            cur_name = params[0][0]
            try:
                for idx, ((name, dflt), x) in enumerate(zip(params, args)):
                    cur_name = name
                    if x is UNSET:
                        if dflt:
                            w.append(_SLOT_OMITTED)
                        else:
                            missing_argument(fqn, name)
                    else:
                        pty = ptys[idx] if idx < len(ptys) else None
                        st_cur.encode_slot(x, pty, w)
            except ReleasedHandleError:
                _drop_pending()
                raise
            except ArgError as e:
                _drop_pending()
                raise bad_argument(fqn, e, e.param or cur_name) from None
            except BaseException:
                _drop_pending()
                raise
            return bytes(w)

    if mode == "async":
        async def call(args, opts):
            opts = start(opts)
            return await (_state or ensure()).call_async_ref(fi, encode(args), opts, fqn)
    else:
        def call(args, opts):
            opts = start(opts)
            return (_state or ensure()).call_sync_ref(fi, encode(args), opts, fqn)
    return call


# ----------------------------------------------------------------------------
# Bridge3 v7 live handle proxies & helpers
# ----------------------------------------------------------------------------


class _SyncWaiter:
    """Thread-safe waiter used by `FutureRef.await_sync()` with `_State._drain`."""

    __slots__ = ("_ev", "_res", "_exc")

    def __init__(self):
        self._ev = threading.Event()
        self._res = None
        self._exc = None

    def set_result(self, r):
        self._res = r
        self._ev.set()

    def set_exception(self, exc):
        self._exc = exc
        self._ev.set()

    def wait(self):
        self._ev.wait()
        if self._exc is not None:
            raise self._exc
        return self._res


class _EncodeFrame:
    """Context manager for encoding arguments to synchronous handle C ABI ops.

    Ensures handle pins, host functions, and host-value tokens are always
    released / rolled back on error and unpinned right after the C ABI op completes.
    """

    __slots__ = ("st", "ids", "pins", "tokens", "_committed", "_taken")

    def __init__(self, st):
        self.st = st
        self.ids = ()
        self.pins = ()
        self.tokens = ()
        self._committed = False
        self._taken = False

    def __enter__(self):
        _begin()
        return self

    def take(self):
        self._taken = True
        self.ids, self.pins, self.tokens = _take_all()
        if self.ids:
            self.st._bind_host_fns(None, self.ids)
            self.st._ensure_pump_thread()
        if self.tokens:
            self.st._ensure_pump_thread()
            _commit_tokens(self.st, self.tokens)
            self._committed = True

    def rollback(self):
        if self._committed and self.tokens:
            _uncommit_tokens(self.st, self.tokens)
            self._committed = False
        if self.ids:
            for hid in self.ids:
                self.st.host_fns.pop(hid, None)
            self.ids = ()

    def __exit__(self, exc_type, exc_val, exc_tb):
        if exc_type is not None:
            if not self._taken:
                _drop_pending()
            else:
                self.rollback()
        if self.pins:
            _unpin(self.pins)
            self.pins = ()
        return False


def _finalize_baml_ref(ref):
    try:
        ref.close()
    except Exception:  # noqa: BLE001
        pass


def _finalize_weak_handle(st, weak_id):
    if _exiting or st.broken:
        return
    fn = getattr(st.lib, "baml_lib_handle_weak_release", None)
    if fn is not None:
        try:
            fn(weak_id)
        except Exception:  # noqa: BLE001
            pass


_T = typing.TypeVar("_T")
_K = typing.TypeVar("_K")
_V = typing.TypeVar("_V")


class _RefClassAlias(types.GenericAlias):
    """Returned by `GenericClass[T, ...]` for generic `BamlRef` subclasses.

    Works as a Python type annotation, as an explicit BAML heap constructor
    allocating via `baml_lib_alloc_typed`, and with `isinstance(obj, Box[int])`
    (zero-FFI via cached `RealizedTy` / `_baml_type_args`)."""

    def __call__(self, *args, **kwargs):
        prev = getattr(_pending, "alloc_targs", None)
        _pending.alloc_targs = self.__args__
        try:
            return self.__origin__(*args, **kwargs)
        finally:
            _pending.alloc_targs = prev

    def __instancecheck__(self, instance):
        if isinstance(instance, (View, _InterfaceProxyMixin)):
            instance = instance._baml_target
        if not isinstance(instance, self.__origin__):
            return False
        if not isinstance(instance, BamlRef) or instance._baml_released:
            return False
        st = instance._baml_state
        want = []
        for a in self.__args__:
            dt = _desc_of_pytype(st, a)
            if dt is None:
                return False
            want.append(dt)
        got = instance._baml_type_args
        if len(got) != len(want):
            return False
        return all(st._desc_eq_exact(g, w) for g, w in zip(got, want, strict=True))


class _InterfaceAlias(types.GenericAlias):
    """Returned by `GenericInterface[T, ...]` for generic `BamlInterface` subclasses.

    Works as a Python type annotation (including `ListRef[Container[int]]`) and
    supports `isinstance(obj, Container[int])` via session-cached
    `baml_lib_handle_is_type`."""

    def __call__(self, *args, **kwargs):
        raise TypeError(f"BAML interface `{self.__origin__.__name__}` cannot be instantiated directly")

    def __instancecheck__(self, instance):
        if isinstance(instance, (View, _InterfaceProxyMixin)):
            instance = instance._baml_target
        if not isinstance(instance, BamlRef) or instance._baml_released:
            return False
        st = instance._baml_state
        desc = _desc_of_pytype(st, self)
        if desc is None:
            return False
        rtid = instance._baml_rtid
        if rtid == 0xFFFFFFFF and instance._baml_inst_tid is not None and not instance._baml_type_args:
            rtid = instance._baml_inst_tid
        return st.handle_is_type(instance._baml_hid, rtid, desc)

    def __getattribute__(self, name):
        val = super().__getattribute__(name)
        if isinstance(val, _VirtualGenericMethod):
            return val._bind_iface_args(super().__getattribute__("__args__"))
        return val


class _BamlInterfaceMeta(type):
    """Metaclass for generated `BamlInterface` classes enabling `isinstance(obj, Named)`
    via session-cached `baml_lib_handle_is_type` and `Container[int]` subscripting."""

    def __instancecheck__(cls, instance):
        if cls is BamlInterface:
            return isinstance(instance, BamlRef) and type.__instancecheck__(cls, instance)
        raw_instance = instance
        if isinstance(instance, (View, _InterfaceProxyMixin)):
            instance = instance._baml_target
        if not isinstance(instance, BamlRef) or instance._baml_released:
            return False
        st = instance._baml_state
        desc = _desc_of_pytype(st, cls)
        if desc is None:
            return False
        rtid = instance._baml_rtid
        if rtid == 0xFFFFFFFF and instance._baml_inst_tid is not None and not instance._baml_type_args:
            rtid = instance._baml_inst_tid
        if getattr(getattr(st, "lib", None), "baml_lib_handle_is_type", None) is None and isinstance(
            raw_instance, BamlInterface
        ):
            return type.__instancecheck__(cls, raw_instance)
        return st.handle_is_type(instance._baml_hid, rtid, desc)


class _VirtualGenericMethod:
    """Descriptor for a virtual method on a generic `BamlInterface` (`<dyn Iface>.method`).
    Supports `Iface.method(obj, ...)`, `Iface[T].method(obj, ...)`, and `proxy.method(...)`."""

    __slots__ = ("_call", "_owner", "_iface_args", "__name__")

    def __init__(self, call, owner=None, iface_args=None):
        self._call = call
        self._owner = owner
        self._iface_args = iface_args
        self.__name__ = call.name

    def __get__(self, obj, objtype=None):
        if obj is None:
            return self
        return _VirtualGenericMethod(self._call, obj, self._iface_args)

    def _bind_iface_args(self, iface_args):
        return _VirtualGenericMethod(self._call, self._owner, iface_args)

    def __getitem__(self, key):
        types = key if isinstance(key, tuple) else (key,)
        return _VirtualGenericMethod(self._call, self._owner, types)

    def __call__(self, *args, **kwargs):
        if self._owner is not None:
            args = (self._owner,) + args
        if self._iface_args is not None and "_types" not in kwargs:
            expected = self._call.owner_type_params
            if len(self._iface_args) != len(expected):
                raise TypeError(
                    f"expected {len(expected)} type argument(s) "
                    f"for {expected!r}, got {len(self._iface_args)}"
                )
        return self._call.call(args, kwargs, iface_args=self._iface_args)


def virtual_method(
    dname,
    mode,
    required,
    optional,
    iface_type_params,
    py_name,
    owner_type_params=None,
    def_arg_tmpls=None,
    owner_qn=None,
):
    """Dynamic virtual method descriptor on a `BamlInterface` (`<dyn Iface>.method`)."""
    if iface_type_params:
        call = _GenericCall(
            dname,
            mode,
            required,
            optional,
            [],
            iface_type_params,
            {},
            py_name,
            owner_type_params=owner_type_params,
            def_arg_tmpls=def_arg_tmpls,
            owner_qn=owner_qn,
        )
        return _VirtualGenericMethod(call)

    call = _DescribedCall(dname, mode, required, optional, {}, py_name)
    if mode == "async":

        async def _vmethod(*args, **kwargs):
            return await call.call(args, kwargs)

    else:

        def _vmethod(*args, **kwargs):
            return call.call(args, kwargs)

    _vmethod.__name__ = py_name
    return _vmethod


class BamlRef:
    """Base class for all Bridge3 live handles to objects on `bex2_heap`."""

    _baml_qn: typing.Optional[str] = None
    _baml_kind: int = _HANDLE_KIND_INSTANCE
    _baml_type_id: typing.Optional[int] = None
    _baml_fields_desc: tuple = ()
    _baml_field_index: dict = {}

    __slots__ = (
        "_baml_state",
        "_baml_hid",
        "_baml_ref",
        "_baml_fin",
        "_baml_released",
        "_baml_realized_ty",
        "_baml_type_args",
        "_baml_rtid",
        "_baml_desc_ty",
        "_baml_inst_kind",
        "_baml_inst_tid",
        "__weakref__",
    )

    def __class_getitem__(cls, item) -> types.GenericAlias:
        args = item if isinstance(item, tuple) else (item,)
        return _RefClassAlias(cls, args)

    def _init_handle(
        self,
        st,
        hid,
        kind,
        tid,
        desc_ty=None,
        realized_ty=None,
        type_args=(),
        rtid=0xFFFFFFFF,
    ):
        object.__setattr__(self, "_baml_state", st)
        object.__setattr__(self, "_baml_hid", hid)
        ref = HandleRef(hid, st)
        object.__setattr__(self, "_baml_ref", ref)
        object.__setattr__(self, "_baml_fin", weakref.finalize(self, _finalize_baml_ref, ref))
        object.__setattr__(self, "_baml_released", False)
        object.__setattr__(self, "_baml_realized_ty", realized_ty)
        object.__setattr__(self, "_baml_type_args", tuple(type_args) if type_args else ())
        object.__setattr__(self, "_baml_rtid", rtid)
        object.__setattr__(self, "_baml_desc_ty", desc_ty)
        object.__setattr__(self, "_baml_inst_kind", kind)
        object.__setattr__(self, "_baml_inst_tid", tid)

    @classmethod
    def _from_handle(cls, st, hid, realized_ty=None, desc_ty=None, type_args=(), rtid=0xFFFFFFFF):
        obj = object.__new__(cls)
        obj._init_handle(
            st,
            hid,
            cls._baml_kind,
            cls._baml_type_id,
            desc_ty=desc_ty,
            realized_ty=realized_ty,
            type_args=type_args,
            rtid=rtid,
        )
        return obj

    @classmethod
    def _from_raw(cls, st, hid, kind, tid, realized_ty=None, desc_ty=None, type_args=(), rtid=0xFFFFFFFF):
        obj = object.__new__(cls)
        obj._init_handle(
            st,
            hid,
            kind,
            tid,
            desc_ty=desc_ty,
            realized_ty=realized_ty,
            type_args=type_args,
            rtid=rtid,
        )
        return obj

    def _require_live(self):
        if self._baml_released or self._baml_ref.closed:
            raise ReleasedHandleError(f"{type(self).__name__} handle {self._baml_hid:#x} was released")
        return self._baml_state, self._baml_hid

    def _live(self, what):
        if self._baml_released or self._baml_ref.closed:
            raise ReleasedHandleError(f"{what} handle {self._baml_hid:#x} was released")
        return self._baml_ref.live(what)

    def as_concrete(self, cls=None):
        """Returns this concrete `BamlRef` (or narrows to `cls` / `None` zero-FFI
        for classes/generic classes, or via cached `handle_is_type` for interfaces)."""
        if cls is None:
            return self
        return self if isinstance(self, cls) else None

    def realized_type(self):
        """Returns the decoded `RealizedTy` dict for this handle (cached O(1),
        zero FFI when already known from `wrap_ref_handle`)."""
        rt = self._baml_realized_ty
        if rt is None and not self._baml_released:
            st, hid = self._require_live()
            rtid = self._baml_rtid
            if rtid == 0xFFFFFFFF and self._baml_inst_tid is not None and not self._baml_type_args:
                rtid = self._baml_inst_tid
            rt = st._get_realized_type(rtid, hid)
            object.__setattr__(self, "_baml_realized_ty", rt)
        return rt

    def release(self) -> None:
        """Eagerly releases this handle, evicts it from the intern table, and
        disarms its finalizer. Equality and hash remain immutable (H1)."""
        if isinstance(self, _InterfaceProxyMixin):
            self._baml_target.release()
            return
        st = self._baml_state
        with st._intern_lock:
            if self._baml_released:
                return
            object.__setattr__(self, "_baml_released", True)
            if st._intern.get(self._baml_hid) is self:
                st._intern.pop(self._baml_hid, None)
            fin = self._baml_fin
            if fin is not None:
                fin.detach()
        self._baml_ref.close()

    def __eq__(self, other):
        if not isinstance(other, BamlRef):
            return NotImplemented
        return self._baml_hid == other._baml_hid and self._baml_state is other._baml_state

    def __hash__(self):
        return hash((self._baml_hid, id(self._baml_state)))

    def __repr__(self) -> str:
        if self._baml_released or self._baml_ref.closed:
            return f"<{type(self).__name__} released {self._baml_hid:#x}>"
        st, hid = self._baml_state, self._baml_hid
        fn = getattr(st.lib, "baml_lib_repr", None)
        if fn is None:
            return f"<{type(self).__name__} {hid:#x}>"
        try:
            raw = st._run_staged(lambda b, cap, ln, tk: fn(hid, b, cap, ln, tk), hid)
            return raw.decode("utf-8", errors="replace")
        except Exception:
            return f"<{type(self).__name__} {hid:#x}>"

    def downgrade(self) -> WeakRef:
        """Creates a non-rooting weak handle to this live object."""
        st, hid = self._require_live()
        out_weak = ctypes.c_uint64(0)
        rc = st.lib.baml_lib_handle_downgrade(hid, ctypes.byref(out_weak))
        if rc != _OK:
            st._raise_rc(rc, hid)
        kind = self._baml_inst_kind
        rtid = self._baml_rtid
        if rtid == 0xFFFFFFFF and self._baml_inst_tid is not None and not self._baml_type_args:
            rtid = self._baml_inst_tid
        desc_ty = self._baml_desc_ty
        return WeakRef(st, out_weak.value, lambda strong_hid: st.wrap_ref_handle(strong_hid, kind, rtid, desc_ty))

    def _field_desc(self, field_name: str):
        idx = self._baml_field_index[field_name]
        fdesc = self._baml_fields_desc[idx]["type"]
        targs = self._baml_type_args
        if targs:
            return idx, _subst_t(fdesc, targs)
        return idx, fdesc

    def _field_get(self, field_name: str):
        st, hid = self._require_live()
        tid = self._baml_type_id
        idx, fdesc = self._field_desc(field_name)
        fn = st.lib.baml_lib_field_get
        data = st._run_staged(lambda b, cap, ln, tk: fn(hid, tid, idx, b, cap, ln, tk), hid)
        return st.decode_slot(data, 0, fdesc)[0]

    def _field_set(self, field_name: str, value) -> None:
        st, hid = self._require_live()
        tid = self._baml_type_id
        idx, fdesc = self._field_desc(field_name)
        with _EncodeFrame(st) as frame:
            w = bytearray()
            st.encode_slot(value, fdesc, w)
            frame.take()
            raw = bytes(w)
            rc = st.lib.baml_lib_field_set(hid, tid, idx, raw, len(raw))
            if rc != _OK:
                frame.rollback()
                st._raise_rc(rc, hid)

    def _iface_field_desc(self, iface_qn: str, field_name: str):
        st = self._baml_state
        td = st.type_by_name.get(iface_qn)
        if td is None:
            raise FieldNotFoundError(f"interface `{iface_qn}` not found in native library")
        tid = td["id"]
        fields = td.get("fields") or ()
        for idx, fd in enumerate(fields):
            if fd["name"] == field_name:
                fdesc = fd["type"]
                targs = st.resolve_iface_args(self, iface_qn)
                if targs:
                    fdesc = _subst_t(fdesc, targs)
                return tid, idx, fdesc
        raise FieldNotFoundError(f"interface `{iface_qn}` has no field `{field_name}`")

    def _iface_field_get(self, iface_qn: str, field_name: str):
        st, hid = self._require_live()
        tid, idx, fdesc = self._iface_field_desc(iface_qn, field_name)
        fn = st.lib.baml_lib_field_get
        data = st._run_staged(lambda b, cap, ln, tk: fn(hid, tid, idx, b, cap, ln, tk), hid)
        return st.decode_slot(data, 0, fdesc)[0]

    def _iface_field_set(self, iface_qn: str, field_name: str, value) -> None:
        st, hid = self._require_live()
        tid, idx, fdesc = self._iface_field_desc(iface_qn, field_name)
        with _EncodeFrame(st) as frame:
            w = bytearray()
            st.encode_slot(value, fdesc, w)
            frame.take()
            raw = bytes(w)
            rc = st.lib.baml_lib_field_set(hid, tid, idx, raw, len(raw))
            if rc != _OK:
                frame.rollback()
                st._raise_rc(rc, hid)

    @classmethod
    def _alloc_from_mapping(cls, field_values: Mapping):
        st = _state or ensure()
        tid = cls._baml_type_id
        if tid is None:
            raise NativeUnavailableError(f"`{cls.__name__}` is not bound in this native library")
        td = st.types[tid]
        qn = td["qualified_name"]
        n_tparams = td.get("type_params", 0)
        py_targs = getattr(_pending, "alloc_targs", None)
        _pending.alloc_targs = None
        targs = ()
        if n_tparams > 0:
            if not py_targs or len(py_targs) != n_tparams:
                raise TypeError(
                    f"`{cls.__name__}` is generic and requires {n_tparams} type argument(s), "
                    f"e.g. `{cls.__name__}[int](...)`"
                )
            converted = []
            for a in py_targs:
                dt = _desc_of_pytype(st, a)
                if dt is None:
                    raise TypeError(f"{cls.__name__}: unsupported type argument {a!r}")
                converted.append(dt)
            targs = tuple(converted)
        fields = td.get("fields", ())
        lib_names = {fd["name"] for fd in fields}
        for k in field_values:
            if k not in lib_names:
                raise TypeError(f"{qn} has no field {k!r}")
        with _EncodeFrame(st) as frame:
            cw = bytearray()
            cw += _U32p(len(fields))
            for fd in fields:
                fname = fd["name"]
                fty = _subst_t(fd["type"], targs) if targs else fd["type"]
                if fname not in field_values:
                    if fty.get("kind") in ("optional", "null"):
                        fval = None
                    else:
                        raise TypeError(f"{qn}() missing required field {fname!r}")
                else:
                    fval = field_values[fname]
                try:
                    st.encode_slot(fval, fty, cw)
                except ArgError as e:
                    at_field(e, fname)
                    raise bad_argument(qn, e) from None
            frame.take()
            raw = bytes(cw)
            out_hid = ctypes.c_uint64(0)
            if targs:
                desc = {"kind": "class", "id": tid, "qualified_name": qn, "args": list(targs)}
                tj = json.dumps(desc).encode("utf-8")
                rc = st.lib.baml_lib_alloc_typed(tj, len(tj), raw, len(raw), ctypes.byref(out_hid))
            else:
                desc = {"kind": "class", "id": tid, "qualified_name": qn}
                rc = st.lib.baml_lib_alloc(tid, raw, len(raw), ctypes.byref(out_hid))
            if rc != _OK:
                frame.rollback()
                st._raise_rc(rc)
        rtid = 0xFFFFFFFF if targs else tid
        actual = st._get_realized_type(rtid, out_hid.value)
        return st.intern_proxy(
            out_hid.value,
            lambda s, h: cls._from_handle(
                s, h, realized_ty=actual, desc_ty=desc, type_args=targs, rtid=rtid
            ),
        )


class BamlInterface(BamlRef, metaclass=_BamlInterfaceMeta):
    """Base class for generated Bridge3 BAML interfaces.

    Supports `isinstance(x, Named)`, `isinstance(x, Container[int])`,
    `ListRef[Named]`, `Box[Named]`, `obj.upcast(Named)`, and dynamic proxy
    field/method access when an unlisted class arrives in an interface position."""

    __baml_interface_fqn__: str = ""
    __slots__ = ()

    def __class_getitem__(cls, item):
        args = item if isinstance(item, tuple) else (item,)
        return _InterfaceAlias(cls, args)

    def __new__(cls, *args, **kwargs):
        raise TypeError(f"BAML interface `{cls.__name__}` cannot be instantiated directly")


class _InterfaceProxyMixin:
    """Non-owning interface view over a canonical `BamlRef` handle.

    Keeps single handle ownership and finalization on `_baml_target` (interned
    in `_State._intern`) while exposing the requested `BamlInterface`'s fields
    and virtual methods regardless of crossing order."""

    __slots__ = ()

    @property
    def _baml_released(self):
        return self._baml_target._baml_released


def _iface_proxy_release(self) -> None:
    self._baml_target.release()


def _iface_proxy_realized_type(self):
    return self._baml_target.realized_type()


def _iface_proxy_as_concrete(self, cls=None):
    return self._baml_target.as_concrete(cls)


def _iface_proxy_downgrade(self) -> WeakRef:
    target = self._baml_target
    st, hid = target._require_live()
    out_weak = ctypes.c_uint64(0)
    rc = st.lib.baml_lib_handle_downgrade(hid, ctypes.byref(out_weak))
    if rc != _OK:
        st._raise_rc(rc, hid)
    kind = target._baml_inst_kind
    rtid = target._baml_rtid
    if rtid == 0xFFFFFFFF and target._baml_inst_tid is not None and not target._baml_type_args:
        rtid = target._baml_inst_tid
    iface_desc = {"kind": "interface", "qualified_name": self._baml_qn}
    if self._baml_type_args:
        iface_desc["args"] = list(self._baml_type_args)
    return WeakRef(st, out_weak.value, lambda strong_hid: st.wrap_ref_handle(strong_hid, kind, rtid, iface_desc))


_IFACE_PROXY_CLASSES = weakref.WeakKeyDictionary()
_IFACE_PROXY_CACHE = weakref.WeakKeyDictionary()


def _iface_proxy_args_key(iargs):
    if not iargs:
        return ()
    return json.dumps(iargs, sort_keys=True, separators=(",", ":"))


def _iface_proxy_class(icls):
    proxy_cls = _IFACE_PROXY_CLASSES.get(icls)
    if proxy_cls is None:
        ns = {"__slots__": ("_baml_target",)}
        if getattr(icls, "release", None) is BamlRef.release:
            ns["release"] = _iface_proxy_release
        if getattr(icls, "realized_type", None) is BamlRef.realized_type:
            ns["realized_type"] = _iface_proxy_realized_type
        if getattr(icls, "as_concrete", None) is BamlRef.as_concrete:
            ns["as_concrete"] = _iface_proxy_as_concrete
        if getattr(icls, "downgrade", None) is BamlRef.downgrade:
            ns["downgrade"] = _iface_proxy_downgrade
        proxy_cls = type(icls)(icls.__name__, (_InterfaceProxyMixin, icls), ns)
        _IFACE_PROXY_CLASSES[icls] = proxy_cls
    return proxy_cls


def _make_iface_proxy(icls, owner, iargs=()):
    key = (icls, _iface_proxy_args_key(iargs))
    per_owner = _IFACE_PROXY_CACHE.get(owner)
    if per_owner is not None:
        cached = per_owner.get(key)
        if cached is not None:
            return cached
    else:
        per_owner = weakref.WeakValueDictionary()
        _IFACE_PROXY_CACHE[owner] = per_owner
    proxy_cls = _iface_proxy_class(icls)
    obj = object.__new__(proxy_cls)
    object.__setattr__(obj, "_baml_target", owner)
    object.__setattr__(obj, "_baml_state", owner._baml_state)
    object.__setattr__(obj, "_baml_hid", owner._baml_hid)
    object.__setattr__(obj, "_baml_ref", owner._baml_ref)
    object.__setattr__(obj, "_baml_fin", None)
    object.__setattr__(obj, "_baml_realized_ty", owner._baml_realized_ty)
    object.__setattr__(obj, "_baml_type_args", tuple(iargs) if iargs else ())
    object.__setattr__(obj, "_baml_rtid", owner._baml_rtid)
    object.__setattr__(obj, "_baml_desc_ty", owner._baml_desc_ty)
    object.__setattr__(obj, "_baml_inst_kind", owner._baml_inst_kind)
    object.__setattr__(obj, "_baml_inst_tid", owner._baml_inst_tid)
    per_owner[key] = obj
    return obj


class WeakRef(typing.Generic[_T]):
    """Non-rooting weak handle to a live BAML object on `bex2_heap`."""

    __slots__ = ("_st", "_weak_id", "_wrap", "_fin", "_released", "__weakref__")

    def __init__(self, st, weak_id, wrap):
        self._st = st
        self._weak_id = weak_id
        self._wrap = wrap
        self._released = False
        self._fin = weakref.finalize(self, _finalize_weak_handle, st, weak_id)

    def upgrade(self) -> typing.Optional[_T]:
        if self._released:
            raise ReleasedHandleError(f"WeakRef {self._weak_id:#x} was released")
        out_hid = ctypes.c_uint64(0)
        rc = self._st.lib.baml_lib_handle_upgrade(self._weak_id, ctypes.byref(out_hid))
        if rc == _EMPTY or (rc == _OK and out_hid.value == 0):
            return None
        if rc != _OK:
            self._st._raise_rc(rc, self._weak_id)
        return self._wrap(out_hid.value)

    def release(self) -> None:
        if self._released:
            return
        self._released = True
        if self._fin is not None:
            self._fin.detach()
        _finalize_weak_handle(self._st, self._weak_id)

    def __repr__(self) -> str:
        return f"<WeakRef {self._weak_id:#x}>"


class _ContainerAlias(types.GenericAlias):
    """Returned by `ListRef[T]`, `MapRef[K, V]`, `TupleRef[T1, T2]`.

    Works both as a Python type annotation (including `|` unions and
    `typing.get_origin`/`typing.get_args`) and as an explicit BAML heap
    constructor."""

    def __call__(self, *args, **kwargs):
        return self.__origin__._alloc_typed(self.__args__, *args, **kwargs)


class ListRef(BamlRef, typing.Generic[_T]):
    """Live handle to a mutable BAML list on `bex2_heap`.

    Construct via `ListRef[T](items)` or `ListRef[T]()`, e.g.
    `ListRef[str](["py"])`, `ListRef[Team]([core])`, `ListRef[str]()`."""

    _baml_kind = _HANDLE_KIND_LIST
    __slots__ = ("_elem_t",)

    def __new__(cls, *args, **kwargs):
        raise TypeError("ListRef requires an element type parameter, e.g. ListRef[str](['a', 'b']) or ListRef[str]()")

    def __class_getitem__(cls, item) -> types.GenericAlias:
        args = item if isinstance(item, tuple) else (item,)
        return _ContainerAlias(cls, args)

    @classmethod
    def _alloc_typed(cls, type_args, items=()):
        if len(type_args) != 1:
            raise TypeError(f"ListRef[...] expects 1 type argument, got {len(type_args)}")
        st = _state or ensure()
        elem_t = _desc_of_pytype(st, type_args[0])
        if elem_t is None:
            raise TypeError(f"ListRef: unsupported element type {type_args[0]!r}")
        if items is None or isinstance(items, (str, bytes, bytearray)):
            raise TypeError(f"ListRef expected a sequence of elements, got {type(items).__name__}")
        seq = list(items)
        desc = {"kind": "list", "of": elem_t}
        tj = json.dumps(desc).encode("utf-8")
        with _EncodeFrame(st) as frame:
            cw = bytearray()
            cw += _U32p(len(seq))
            for idx, item in enumerate(seq):
                try:
                    st.encode_slot(item, elem_t, cw)
                except ArgError as e:
                    at_index(e, idx)
                    raise bad_argument("ListRef", e) from None
            frame.take()
            raw = bytes(cw)
            out_hid = ctypes.c_uint64(0)
            rc = st.lib.baml_lib_alloc_typed(tj, len(tj), raw, len(raw), ctypes.byref(out_hid))
            if rc != _OK:
                frame.rollback()
                st._raise_rc(rc)
        return st.intern_proxy(out_hid.value, lambda s, h: cls._from_list_handle(s, h, elem_t, desc_ty=desc))

    @classmethod
    def _from_list_handle(cls, st, hid, elem_t=None, realized_ty=None, desc_ty=None, rtid=0xFFFFFFFF):
        obj = object.__new__(cls)
        if desc_ty is None:
            desc_ty = {"kind": "list", "of": elem_t} if elem_t else {"kind": "list"}
        obj._init_handle(
            st,
            hid,
            _HANDLE_KIND_LIST,
            None,
            desc_ty=desc_ty,
            realized_ty=realized_ty,
            rtid=rtid,
        )
        object.__setattr__(obj, "_elem_t", elem_t)
        return obj

    def __len__(self) -> int:
        st, hid = self._require_live()
        out = ctypes.c_uint64(0)
        rc = st.lib.baml_lib_list_len(hid, ctypes.byref(out))
        if rc != _OK:
            st._raise_rc(rc, hid)
        return out.value

    def slice(self, start: int, end: int) -> list[_T]:
        st, hid = self._require_live()
        s = max(0, int(start))
        e = max(0, int(end))
        fn = st.lib.baml_lib_list_slice
        data = st._run_staged(lambda b, cap, ln, tk: fn(hid, s, e, b, cap, ln, tk), hid)
        n = _U32u(data, 0)[0]
        p = 4
        out = []
        elem_t = self._elem_t
        for _ in range(n):
            v, p = st.decode_slot(data, p, elem_t)
            out.append(v)
        return out

    def __getitem__(self, index):
        st, hid = self._require_live()
        if isinstance(index, slice):
            n = len(self)
            s, e, step = index.indices(n)
            if step == 1:
                return self.slice(s, max(s, e))
            full = self.slice(0, n)
            return full[index]
        if index < 0:
            index += len(self)
            if index < 0:
                raise IndexError("list index out of range")
        fn = st.lib.baml_lib_list_get
        data = st._run_staged(lambda b, cap, ln, tk: fn(hid, index, b, cap, ln, tk), hid)
        return st.decode_slot(data, 0, self._elem_t)[0]

    def __setitem__(self, index: int, value) -> None:
        st, hid = self._require_live()
        if index < 0:
            index += len(self)
            if index < 0:
                raise IndexError("list index out of range")
        elem_t = self._elem_t or {"kind": "unknown"}
        with _EncodeFrame(st) as frame:
            w = bytearray()
            st.encode_slot(value, elem_t, w)
            frame.take()
            raw = bytes(w)
            rc = st.lib.baml_lib_list_set(hid, index, raw, len(raw))
            if rc != _OK:
                frame.rollback()
                st._raise_rc(rc, hid)

    def append(self, value) -> None:
        st, hid = self._require_live()
        elem_t = self._elem_t or {"kind": "unknown"}
        with _EncodeFrame(st) as frame:
            w = bytearray()
            st.encode_slot(value, elem_t, w)
            frame.take()
            raw = bytes(w)
            rc = st.lib.baml_lib_list_push(hid, raw, len(raw))
            if rc != _OK:
                frame.rollback()
                st._raise_rc(rc, hid)

    def insert(self, index: int, value) -> None:
        st, hid = self._require_live()
        if index < 0:
            index = max(0, len(self) + index)
        elem_t = self._elem_t or {"kind": "unknown"}
        with _EncodeFrame(st) as frame:
            w = bytearray()
            st.encode_slot(value, elem_t, w)
            frame.take()
            raw = bytes(w)
            rc = st.lib.baml_lib_list_insert(hid, index, raw, len(raw))
            if rc != _OK:
                frame.rollback()
                st._raise_rc(rc, hid)

    def pop(self, index: int = -1) -> _T:
        st, hid = self._require_live()
        if index == -1:
            fn = st.lib.baml_lib_list_pop
            buf = ctypes.create_string_buffer(4096)
            out_len = ctypes.c_size_t(0)
            take_id = ctypes.c_uint64(0)
            rc = fn(hid, buf, 4096, ctypes.byref(out_len), ctypes.byref(take_id))
            if rc == _EMPTY:
                raise IndexError("pop from empty list")
            if rc == _OK:
                data = buf.raw[: out_len.value]
            elif rc == _TOO_SMALL:
                n = out_len.value
                big = ctypes.create_string_buffer(n)
                got = ctypes.c_size_t(0)
                rc2 = st._take(take_id.value, big, n, ctypes.byref(got))
                if rc2 != _OK:
                    st._raise_rc(rc2, hid)
                data = big.raw[: got.value]
            else:
                st._raise_rc(rc, hid)
            return st.decode_slot(data, 0, self._elem_t)[0]
        if index < 0:
            index += len(self)
            if index < 0:
                raise IndexError("pop index out of range")
        fn = st.lib.baml_lib_list_remove
        data = st._run_staged(lambda b, cap, ln, tk: fn(hid, index, b, cap, ln, tk), hid)
        return st.decode_slot(data, 0, self._elem_t)[0]

    def __delitem__(self, index: int) -> None:
        self.pop(index)

    def clear(self) -> None:
        st, hid = self._require_live()
        rc = st.lib.baml_lib_list_clear(hid)
        if rc != _OK:
            st._raise_rc(rc, hid)

    def __iter__(self) -> typing.Iterator[_T]:
        return iter(self.slice(0, 0xFFFFFFFFFFFFFFFF))


class MapRef(BamlRef, typing.Generic[_K, _V]):
    """Live handle to a mutable BAML map on `bex2_heap`.

    Construct via `MapRef[K, V](mapping)` or `MapRef[K, V]()`, e.g.
    `MapRef[str, Person | None]({"lead": ada})`, `MapRef[str, Person]()`."""

    _baml_kind = _HANDLE_KIND_MAP
    __slots__ = ("_key_t", "_val_t")

    def __new__(cls, *args, **kwargs):
        raise TypeError("MapRef requires key and value type parameters, e.g. MapRef[str, int]({'a': 1}) or MapRef[str, int]()")

    def __class_getitem__(cls, item) -> types.GenericAlias:
        args = item if isinstance(item, tuple) else (item,)
        return _ContainerAlias(cls, args)

    @classmethod
    def _alloc_typed(cls, type_args, items=None):
        if len(type_args) != 2:
            raise TypeError(f"MapRef[...] expects 2 type arguments, got {len(type_args)}")
        st = _state or ensure()
        key_t = _desc_of_pytype(st, type_args[0])
        val_t = _desc_of_pytype(st, type_args[1])
        if key_t is None:
            raise TypeError(f"MapRef: unsupported key type {type_args[0]!r}")
        if val_t is None:
            raise TypeError(f"MapRef: unsupported value type {type_args[1]!r}")
        if items is None:
            entries = ()
        elif isinstance(items, Mapping):
            entries = list(items.items())
        else:
            raise TypeError(f"MapRef expected a mapping, got {type(items).__name__}")
        desc = {"kind": "map", "key": key_t, "value": val_t}
        tj = json.dumps(desc).encode("utf-8")
        with _EncodeFrame(st) as frame:
            cw = bytearray()
            cw += _U32p(len(entries))
            for mk, mv in entries:
                try:
                    st.encode_slot(mk, key_t, cw)
                except ArgError as e:
                    at_entry(e, mk, False)
                    raise bad_argument("MapRef", e) from None
                try:
                    st.encode_slot(mv, val_t, cw)
                except ArgError as e:
                    at_entry(e, mk, True)
                    raise bad_argument("MapRef", e) from None
            frame.take()
            raw = bytes(cw)
            out_hid = ctypes.c_uint64(0)
            rc = st.lib.baml_lib_alloc_typed(tj, len(tj), raw, len(raw), ctypes.byref(out_hid))
            if rc != _OK:
                frame.rollback()
                st._raise_rc(rc)
        return st.intern_proxy(
            out_hid.value, lambda s, h: cls._from_map_handle(s, h, key_t, val_t, desc_ty=desc)
        )

    @classmethod
    def _from_map_handle(cls, st, hid, key_t=None, val_t=None, realized_ty=None, desc_ty=None, rtid=0xFFFFFFFF):
        obj = object.__new__(cls)
        if desc_ty is None:
            desc_ty = {"kind": "map", "key": key_t or {"kind": "string"}, "value": val_t or {"kind": "unknown"}}
        obj._init_handle(
            st,
            hid,
            _HANDLE_KIND_MAP,
            None,
            desc_ty=desc_ty,
            realized_ty=realized_ty,
            rtid=rtid,
        )
        object.__setattr__(obj, "_key_t", key_t or {"kind": "string"})
        object.__setattr__(obj, "_val_t", val_t)
        return obj

    def __len__(self) -> int:
        st, hid = self._require_live()
        out = ctypes.c_uint64(0)
        rc = st.lib.baml_lib_map_len(hid, ctypes.byref(out))
        if rc != _OK:
            st._raise_rc(rc, hid)
        return out.value

    def __contains__(self, key) -> bool:
        st, hid = self._require_live()
        with _EncodeFrame(st) as frame:
            w = bytearray()
            st.encode_slot(key, self._key_t, w)
            frame.take()
            raw = bytes(w)
            out = ctypes.c_uint8(0)
            rc = st.lib.baml_lib_map_has(hid, raw, len(raw), ctypes.byref(out))
            if rc != _OK:
                frame.rollback()
                st._raise_rc(rc, hid)
            return out.value != 0

    def __getitem__(self, key) -> _V:
        st, hid = self._require_live()
        with _EncodeFrame(st) as frame:
            w = bytearray()
            st.encode_slot(key, self._key_t, w)
            frame.take()
            raw = bytes(w)
            present = ctypes.c_uint8(0)
            fn = st.lib.baml_lib_map_get
            try:
                data = st._run_staged(
                    lambda b, cap, ln, tk: fn(hid, raw, len(raw), ctypes.byref(present), b, cap, ln, tk),
                    hid,
                )
            except KeyError:
                raise KeyError(key) from None
            except BaseException:
                frame.rollback()
                raise
        if present.value == 0:
            raise KeyError(key)
        return st.decode_slot(data, 0, self._val_t)[0]

    def get(self, key, default=None):
        try:
            return self[key]
        except KeyError:
            return default

    def __setitem__(self, key, value) -> None:
        st, hid = self._require_live()
        val_t = self._val_t or {"kind": "unknown"}
        with _EncodeFrame(st) as frame:
            kw = bytearray()
            st.encode_slot(key, self._key_t, kw)
            vw = bytearray()
            st.encode_slot(value, val_t, vw)
            frame.take()
            kraw, vraw = bytes(kw), bytes(vw)
            rc = st.lib.baml_lib_map_set(hid, kraw, len(kraw), vraw, len(vraw))
            if rc != _OK:
                frame.rollback()
                st._raise_rc(rc, hid)

    def __delitem__(self, key) -> None:
        self.pop(key)

    def pop(self, key, default=_MISSING):
        st, hid = self._require_live()
        with _EncodeFrame(st) as frame:
            kw = bytearray()
            st.encode_slot(key, self._key_t, kw)
            frame.take()
            kraw = bytes(kw)
            present = ctypes.c_uint8(0)
            fn = st.lib.baml_lib_map_delete
            try:
                data = st._run_staged(
                    lambda b, cap, ln, tk: fn(hid, kraw, len(kraw), ctypes.byref(present), b, cap, ln, tk),
                    hid,
                )
            except KeyError:
                if default is not _MISSING:
                    return default
                raise KeyError(key) from None
            except BaseException:
                frame.rollback()
                raise
        if present.value == 0:
            if default is not _MISSING:
                return default
            raise KeyError(key)
        return st.decode_slot(data, 0, self._val_t)[0]

    def keys(self) -> list[_K]:
        st, hid = self._require_live()
        fn = st.lib.baml_lib_map_keys
        data = st._run_staged(lambda b, cap, ln, tk: fn(hid, b, cap, ln, tk), hid)
        n = _U32u(data, 0)[0]
        p = 4
        out = []
        for _ in range(n):
            k, p = st.decode_slot(data, p, self._key_t)
            out.append(k)
        return out

    def items(self) -> list[tuple[_K, _V]]:
        st, hid = self._require_live()
        fn = st.lib.baml_lib_map_entries
        data = st._run_staged(lambda b, cap, ln, tk: fn(hid, b, cap, ln, tk), hid)
        n = _U32u(data, 0)[0]
        p = 4
        out = []
        for _ in range(n):
            k, p = st.decode_slot(data, p, self._key_t)
            v, p = st.decode_slot(data, p, self._val_t)
            out.append((k, v))
        return out

    def values(self) -> list[_V]:
        return [v for _, v in self.items()]

    def clear(self) -> None:
        st, hid = self._require_live()
        rc = st.lib.baml_lib_map_clear(hid)
        if rc != _OK:
            st._raise_rc(rc, hid)

    def __iter__(self) -> typing.Iterator[_K]:
        return iter(self.keys())


class TupleRef(BamlRef):
    """Live handle to an immutable BAML tuple on `bex2_heap`.

    Construct via `TupleRef[T1, T2]((v1, v2))`, e.g.
    `TupleRef[int, str]((42, "answer"))`."""

    _baml_kind = _HANDLE_KIND_TUPLE
    __slots__ = ("_items_t",)

    def __new__(cls, *args, **kwargs):
        raise TypeError("TupleRef requires element type parameters, e.g. TupleRef[int, str]((42, 'answer'))")

    def __class_getitem__(cls, item) -> types.GenericAlias:
        args = item if isinstance(item, tuple) else (item,)
        return _ContainerAlias(cls, args)

    @classmethod
    def _alloc_typed(cls, type_args, items=()):
        st = _state or ensure()
        items_t = []
        for a in type_args:
            dt = _desc_of_pytype(st, a)
            if dt is None:
                raise TypeError(f"TupleRef: unsupported element type {a!r}")
            items_t.append(dt)
        items_t = tuple(items_t)
        if not isinstance(items, (tuple, list)):
            raise TypeError(f"TupleRef expected a tuple, got {type(items).__name__}")
        if len(items) != len(items_t):
            raise TypeError(f"TupleRef expected {len(items_t)} element(s), got {len(items)}")
        desc = {"kind": "tuple", "items": list(items_t)}
        tj = json.dumps(desc).encode("utf-8")
        with _EncodeFrame(st) as frame:
            cw = bytearray()
            cw += _U32p(len(items_t))
            for idx, (it, iv) in enumerate(zip(items_t, items)):
                try:
                    st.encode_slot(iv, it, cw)
                except ArgError as e:
                    at_index(e, idx)
                    raise bad_argument("TupleRef", e) from None
            frame.take()
            raw = bytes(cw)
            out_hid = ctypes.c_uint64(0)
            rc = st.lib.baml_lib_alloc_typed(tj, len(tj), raw, len(raw), ctypes.byref(out_hid))
            if rc != _OK:
                frame.rollback()
                st._raise_rc(rc)
        return st.intern_proxy(out_hid.value, lambda s, h: cls._from_tuple_handle(s, h, items_t, desc_ty=desc))

    @classmethod
    def _from_tuple_handle(cls, st, hid, items_t=None, realized_ty=None, desc_ty=None, rtid=0xFFFFFFFF):
        obj = object.__new__(cls)
        if desc_ty is None:
            desc_ty = {"kind": "tuple", "items": list(items_t)} if items_t is not None else {"kind": "tuple"}
        obj._init_handle(
            st,
            hid,
            _HANDLE_KIND_TUPLE,
            None,
            desc_ty=desc_ty,
            realized_ty=realized_ty,
            rtid=rtid,
        )
        object.__setattr__(obj, "_items_t", items_t)
        return obj

    def __len__(self) -> int:
        st, hid = self._require_live()
        out = ctypes.c_uint64(0)
        rc = st.lib.baml_lib_tuple_len(hid, ctypes.byref(out))
        if rc != _OK:
            st._raise_rc(rc, hid)
        return out.value

    def __getitem__(self, index: int):
        st, hid = self._require_live()
        if index < 0:
            index += len(self)
            if index < 0:
                raise IndexError("tuple index out of range")
        fn = st.lib.baml_lib_tuple_get
        data = st._run_staged(lambda b, cap, ln, tk: fn(hid, index, b, cap, ln, tk), hid)
        item_t = self._items_t[index] if (self._items_t is not None and index < len(self._items_t)) else None
        return st.decode_slot(data, 0, item_t)[0]

    def __iter__(self):
        n = len(self)
        return iter([self[i] for i in range(n)])


class FutureRef(BamlRef, typing.Generic[_T]):
    """Live handle to an in-flight BAML `Future<T, E>` on `bex2_heap`."""

    _baml_kind = _HANDLE_KIND_FUTURE
    __slots__ = ("_ok_t", "_err_t")

    @classmethod
    def _from_future_handle(cls, st, hid, ok_t=None, err_t=None, realized_ty=None, desc_ty=None, rtid=0xFFFFFFFF):
        obj = object.__new__(cls)
        if desc_ty is None:
            desc_ty = {"kind": "future", "of": ok_t, "throws": err_t}
        obj._init_handle(
            st,
            hid,
            _HANDLE_KIND_FUTURE,
            None,
            desc_ty=desc_ty,
            realized_ty=realized_ty,
            rtid=rtid,
        )
        object.__setattr__(obj, "_ok_t", ok_t)
        object.__setattr__(obj, "_err_t", err_t)
        return obj

    def __await__(self):
        st, _ = self._require_live()
        return st.await_future_async(self).__await__()

    def await_sync(self, timeout_ms: int = 0) -> _T:
        st, _ = self._require_live()
        return st.await_future_sync(self, timeout_ms)

    def cancel(self) -> bool:
        st, hid = self._require_live()
        out = ctypes.c_uint8(0)
        rc = st.lib.baml_lib_future_cancel(hid, ctypes.byref(out))
        if rc != _OK:
            st._raise_rc(rc, hid)
        return out.value != 0


def abi_info() -> dict[str, typing.Any]:
    """Returns Bridge3 ABI capability metadata (`format`, `capabilities`, `handles`, `interface_digest`)."""
    return (_state or ensure()).abi_info()


def stats() -> dict[str, typing.Any]:
    """Returns live runtime counters from `baml_lib_stats` (including `handles` and `weak_handles`)."""
    return (_state or ensure()).stats()
