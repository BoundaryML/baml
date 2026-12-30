# pyright: reportOptionalCall=false, reportArgumentType=false, reportOptionalMemberAccess=false, reportAttributeAccessIssue=false, reportRedeclaration=false, reportGeneralTypeIssues=false, reportOptionalSubscript=false, reportCallIssue=false, reportIndexIssue=false, reportReturnType=false, reportAssignmentType=false, reportOperatorIssue=false, reportOptionalIterable=false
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
import contextvars
import ctypes
import enum
import functools
import inspect
import json
import logging
import os
import queue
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
    from typing_extensions import Sentinel as _Sentinel

    UNSET = _Sentinel("UNSET")
except ImportError:  # typing_extensions < 4.14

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


class BamlCycleError(BamlError):
    """Raised when `.snapshot()` encounters a cycle in the live BAML object graph."""

    @property
    def is_cycle_error(self) -> bool:
        return True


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


class BamlImage(_Placeholder):
    pass


class BamlAudio(_Placeholder):
    pass


class BamlPdf(_Placeholder):
    pass


class BamlVideo(_Placeholder):
    pass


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


def _qn_of_class(st, cls):
    """The `describe` name of a generated class or enum (unparametrized)."""
    meta = getattr(cls, "__pydantic_generic_metadata__", None)
    if meta and meta.get("origin") is not None:
        cls = meta["origin"]
    qn = st.class_qn.get(cls)
    if qn is not None:
        return qn
    for name in st.codecs.NAMES:
        if st.host_type(name) is cls:
            return name
    return None


def _desc_of_pytype(st, t):
    """A Python type (as written in `f[...]` or a pydantic parametrization)
    as a `describe` type, or None when it has no BAML form."""
    import typing as _ty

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
    if origin in (list, _ty.List):
        return {"kind": "list", "of": _desc_of_pytype(st, args[0]) if args else {"kind": "unknown"}}
    if origin in (dict, _ty.Dict):
        return {"kind": "map", "key": _desc_of_pytype(st, args[0]), "value": _desc_of_pytype(st, args[1])}
    if origin in (tuple, _ty.Tuple):
        return {"kind": "tuple", "items": [_desc_of_pytype(st, a) for a in args]}
    if origin is _ty.Union or (hasattr(__import__("types"), "UnionType") and isinstance(t, __import__("types").UnionType)):
        members = [a for a in args if a is not type(None)]
        core = _desc_of_pytype(st, members[0]) if len(members) == 1 else {"kind": "union", "members": [_desc_of_pytype(st, a) for a in members]}
        return {"kind": "optional", "of": core} if len(members) < len(args) else core
    if origin is _ty.Literal:
        if len(args) == 1:
            return {"kind": "literal", "value": args[0]}
        return {"kind": "union", "members": [{"kind": "literal", "value": a} for a in args]}
    if isinstance(t, type):
        meta = getattr(t, "__pydantic_generic_metadata__", None)
        qn = _qn_of_class(st, t)
        if qn is not None:
            entry = st.type_by_name.get(qn) if hasattr(st, "type_by_name") else None
            kind = (entry or {}).get("kind", "class")
            node = {"kind": "enum" if kind == "enum" else "class", "qualified_name": qn}
            if meta and meta.get("args"):
                node["args"] = [_desc_of_pytype(st, a) for a in meta["args"]]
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


def _field_attr_names(cls):
    """Maps each BAML field name of a generated Pydantic model to its Python
    attribute name (`Field(alias=baml_name)`)."""
    mf = getattr(cls, "model_fields", None)
    if not mf:
        return {}
    return {(info.alias or py_name): py_name for py_name, info in mf.items()}


def _desc_of_value(st, v):
    """The type a host value has, as a `describe` type (for inference), or
    None when the value says nothing (an empty container)."""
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
    if isinstance(v, list):
        el = _join([t for t in (_desc_of_value(st, x) for x in v) if t is not None])
        return None if el is None else {"kind": "list", "of": el}
    if isinstance(v, tuple):
        items = [_desc_of_value(st, x) for x in v]
        return None if any(i is None for i in items) else {"kind": "tuple", "items": items}
    if isinstance(v, Mapping):
        el = _join([t for t in (_desc_of_value(st, x) for x in v.values()) if t is not None])
        return None if el is None else {"kind": "map", "key": {"kind": "string"}, "value": el}
    node = _desc_of_pytype(st, type(v))
    if node is None and not callable(v) and not isinstance(v, (HostValue, NativeHandle)):
        # As today: a host object with no BAML form is refused before the
        # call, wherever it stands.
        raise _NoBamlType(type(v).__name__)
    if node is not None and node.get("kind") == "class" and "args" not in node:
        # An unparametrized instance of a generic class: its arguments from
        # its fields, as today's engine reads them.
        entry = st.type_by_name.get(node.get("qualified_name"), {})
        n = entry.get("type_params", 0) or 0
        if n:
            obs = [[] for _ in range(n)]
            py_names = _field_attr_names(type(v))
            for fd in entry.get("fields", ()):
                attr = py_names.get(fd["name"], fd["name"])
                _infer(st, fd["type"], getattr(v, attr, None), obs, False)
            args = []
            for o in obs:
                got = _resolve_obs(o, None)
                if got is None:
                    return node
                args.append(got)
            node = dict(node, args=args)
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
    if k == "list" and isinstance(v, (list, tuple)):
        el = _desc_of_value(st, v)
        if el is not None and tmpl["of"].get("kind") == "erased":
            _record(tmpl["of"], el["of"], obs, True)
        else:
            for x in v:
                _infer(st, tmpl["of"], x, obs, True)
    elif k == "map" and isinstance(v, Mapping):
        el = _desc_of_value(st, v)
        if el is not None and tmpl["value"].get("kind") == "erased":
            _record(tmpl["value"], el["value"], obs, True)
        else:
            for x in v.values():
                _infer(st, tmpl["value"], x, obs, True)
    elif k == "tuple" and isinstance(v, (list, tuple)):
        for t, x in zip(tmpl["items"], v):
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
                _record(t, a, obs, True)


def _record(tmpl, t, obs, invariant):
    """`t` (a `describe` type) seen where `tmpl` stands."""
    if tmpl.get("kind") == "erased" and "type_param" in tmpl:
        i = tmpl["type_param"]
        if i < len(obs):
            obs[i].append((t, invariant))
    elif tmpl.get("kind") == t.get("kind"):
        for key in ("of", "key", "value"):
            if key in tmpl and key in t:
                _record(tmpl[key], t[key], obs, True)
        for a, b in zip(tmpl.get("args") or (), t.get("args") or ()):
            _record(a, b, obs, True)
        for a, b in zip(tmpl.get("items") or (), t.get("items") or ()):
            _record(a, b, obs, invariant)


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
            else:
                key = json.dumps(m, sort_keys=True)
                if key not in seen:
                    seen.add(key)
                    flat.append(((_DESC_KIND_RANK.get(mk, 99), key), m))

        for m in t.get("members", ()):
            add(m)
        if not flat:
            return {"kind": "null"}
        flat.sort(key=lambda pair: pair[0])
        members = [m for _, m in flat]
        core = members[0] if len(members) == 1 else {"kind": "union", "members": members}
        return {"kind": "optional", "of": core} if nullable else core
    return t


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


def _pytype_of_desc(st, t):
    """The Python type a `describe` type stands for (to parametrize a
    generic class's instance as today's back end returns it)."""
    import typing as _ty

    k = t.get("kind")
    simple = {"int": int, "bigint": int, "float": float, "string": str, "bool": bool, "bytes": bytes, "null": type(None)}
    if k in simple:
        return simple[k]
    if k == "list":
        return list[_pytype_of_desc(st, t["of"])]
    if k == "map":
        return dict[_pytype_of_desc(st, t["key"]), _pytype_of_desc(st, t["value"])]
    if k == "optional":
        return _ty.Optional[_pytype_of_desc(st, t["of"])]
    if k == "tuple":
        return tuple[tuple(_pytype_of_desc(st, x) for x in t["items"])]
    if k == "union":
        return _ty.Union[tuple(_pytype_of_desc(st, x) for x in t["members"])]
    if k in ("class", "enum"):
        cls = st.host_type(st.types[t["id"]]["qualified_name"]) if "id" in t else None
        if cls is not None and t.get("args"):
            try:
                cls = cls[tuple(_pytype_of_desc(st, a) for a in t["args"])]
            except TypeError:
                pass
        return cls if cls is not None else _ty.Any
    return _ty.Any


def _codec(st, t):
    """`(enc, dec)` for `describe` type `t`, built once per type on the
    library state: the generated codec where the SDK has one (a class, the
    primitives), small combinators for shapes that exist only here (lists,
    maps, optionals, tuples, unions, enums, instances of generic classes).
    Every decision that depends on the type is taken here, once."""
    return _enc_of(st, t), _dec_of(st, t)


def _enc_of(st, t):
    cache = st.__dict__.setdefault("_encoders_by_type", {})
    key = json.dumps(t, sort_keys=True)
    hit = cache.get(key)
    if hit is None:
        hit = cache[key] = _build_enc(st, t)
    return hit


def _dec_of(st, t):
    cache = st.__dict__.setdefault("_decoders_by_type", {})
    key = json.dumps(t, sort_keys=True)
    hit = cache.get(key)
    if hit is None:
        hit = cache[key] = _build_dec(st, t)
    return hit


def _codec_enum(st, tid):
    """An enum's members in the library's order and the member -> index
    bytes table (what the generated binding builds)."""
    tabs = st.__dict__.setdefault("_codec_enums", {})
    hit = tabs.get(tid)
    if hit is None:
        entry = st.types[tid]
        vals = st.enum_vals.get(tid)
        if vals is None:
            cls = st.host_type(entry["qualified_name"])
            vals = tuple(cls) if cls is not None else ()
        hit = (vals, {v: _U32p(i) for i, v in enumerate(vals)}, entry["qualified_name"])
        tabs[tid] = hit
    return hit


def _described_fn_spec(st, t):
    """The function type `t` of a generic function's derived description
    (a host function or a function value in its arguments, a function value
    in its result), as a FnSpec: arguments and results self-describing,
    bound to `t` for what the library sends. None when `t` has no parts."""
    full = t if "params" in t else ({"kind": "function", **t["signature"]} if isinstance(t.get("signature"), dict) else None)
    if full is None:
        return None
    key = st.ckey(full)
    cache = st.__dict__.setdefault("_described_fn_specs", {})
    spec = cache.get(key)
    if spec is None:
        n = len(full.get("params", ()))

        def args(xs, w):
            w += _U32p(len(xs))
            for x in xs:
                e_any(x, w)

        thrown = (full.get("throws") or {}).get("kind")
        throws = None if thrown in (None, "unknown") else (False if thrown == "never" else e_any)
        spec = FnSpec(tuple(None for _ in range(n)), e_any, throws, args, key)
        st.fn_types[spec] = full
        cache[key] = spec
    return spec


def _unavailable_arg(k):
    def enc(v, w):
        raise NativeUnavailableError(f"a value of kind `{k}` is not available as a generic function's argument on the native back end")
    return enc


def _unavailable_result(k):
    def dec(b, p):
        raise NativeUnavailableError(f"a result of kind `{k}` is not available from a generic function on the native back end")
    return dec


def _build_enc(st, t):
    k = t.get("kind")
    simple = {"int": e_int, "float": e_float, "bool": e_bool, "string": e_str, "bytes": e_bytes}
    if k in simple:
        return simple[k]
    if k == "bigint" or (k == "literal" and t.get("bigint")):
        lit = t.get("value") if k == "literal" else None

        def enc(x, w):
            if type(x) is not int: x = as_int(x)
            if lit is not None and x != int(lit): bad_value(str(lit), x)
            e_bigint(x, w)
        return enc
    if k in ("null", "never"):
        def enc(x, w):
            if x is not None: raise ArgError(f"expected None, got {x!r}")
        return enc
    if k == "literal":
        lit = t.get("value")
        want = repr(lit).replace('"', "'")
        if isinstance(lit, bool):
            def enc(x, w):
                if x is not lit: raise ArgError(f"expected {want}, got {x!r}")
        elif isinstance(lit, int):
            def enc(x, w):
                if (type(x) is not int and not is_int(x)) or x != lit: raise ArgError(f"expected {want}, got {x!r}")
        elif isinstance(lit, str):
            def enc(x, w):
                if (type(x) is not str and not is_str(x)) or x != lit: raise ArgError(f"expected {want}, got {x!r}")
        else:
            def enc(x, w):
                if type(x) is not float or x != lit: raise ArgError(f"expected {want}, got {x!r}")
        return enc
    if k == "optional":
        inner = _enc_of(st, t["of"])

        def enc(x, w):
            if x is None:
                w.append(0)
            else:
                w.append(1)
                inner(x, w)
        return enc
    if k == "list":
        inner = _enc_of(st, t["of"])

        def enc(x, w):
            if not isinstance(x, (list, tuple)): bad_value("a list", x)
            w += _U32p(len(x))
            try:
                for e in x:
                    inner(e, w)
            except ArgError as err:
                at_item(err, x, e)
                raise
        return enc
    if k == "map":
        ke, ve = _enc_of(st, t["key"]), _enc_of(st, t["value"])

        def enc(x, w):
            if not isinstance(x, Mapping): bad_value("a dict", x)
            w += _U32p(len(x))
            for a, y in x.items():
                try:
                    ke(a, w)
                except ArgError as err:
                    at_entry(err, a, False)
                    raise
                try:
                    ve(y, w)
                except ArgError as err:
                    at_entry(err, a, True)
                    raise
        return enc
    if k == "tuple":
        items = tuple(_enc_of(st, it) for it in t["items"])
        n = len(items)
        what = f"a tuple of {n}"

        def enc(x, w):
            if not isinstance(x, (list, tuple)) or len(x) != n: bad_value(what, x)
            try:
                for f, y in zip(items, x):
                    f(y, w)
            except ArgError as err:
                # The first position with this encoder and this value: an
                # earlier one with both would have failed first.
                at_index(err, next(j for j in range(n) if items[j] is f and x[j] is y))
                raise
        return enc
    if k == "union":
        members = t["members"]
        generic = any(m.get("kind") == "class" and st.types[m["id"]].get("type_params") for m in members if m.get("id") is not None)
        if not generic:
            return e_any
        typed = tuple(_enc_of(st, m) for m in members)

        def enc(x, w):
            # An instance of a generic class names its member (tag 16): the
            # self-describing form has no place for its type arguments.
            i = _generic_member(st, members, x)
            if i is None:
                e_any(x, w)
            else:
                w.append(16)
                w += _U32p(i)
                typed[i](x, w)
        return enc
    if k in ("unknown", "interface"):
        return e_any
    if k == "enum":
        vals, by_member, qn = _codec_enum(st, t["id"])
        what = f"a member of {qn}"

        def enc(x, w):
            for i, m in enumerate(vals):
                if x is m or x == m or (isinstance(x, str) and getattr(m, "value", None) == x):
                    w += _U32p(i)
                    return
            bad_value(what, x)
        return enc
    if k == "class":
        entry = st.types[t["id"]]
        cls = st.host_type(entry["qualified_name"])
        if entry.get("kind") == "opaque":
            def enc(x, w):
                w += _U64p(handle_of(x, cls))
            return enc
        args = t.get("args") or ()
        if not args and cls is not None and cls in _state_sd_class:
            return _state_sd_class[cls][1]
        fields = []  # filled below: a class may name itself
        py_names = _field_attr_names(cls)

        def enc(v, w):
            if cls is not None and isinstance(v, Mapping):
                v = class_arg(cls, v)
            for baml_name, attr_name, fe in fields:
                x = getattr(v, attr_name, NOFIELD)
                if x is NOFIELD: missing_field(baml_name)
                try:
                    fe(x, w)
                except ArgError as err:
                    at_field(err, baml_name)
                    raise
        st.__dict__.setdefault("_encoders_by_type", {})[json.dumps(t, sort_keys=True)] = enc
        fields.extend((fd["name"], py_names.get(fd["name"], fd["name"]), _enc_of(st, _subst_t(fd["type"], args) if args else fd["type"])) for fd in entry.get("fields", ()))
        return enc
    if k == "host_value":
        return lambda x, w: w.__iadd__(host_value_bytes(x))
    if k == "function":
        spec = _described_fn_spec(st, t)
        if spec is not None:
            return lambda x, w: enc_fn(x, w, spec)
    return _unavailable_arg(k)


def _build_dec(st, t):
    k = t.get("kind")
    simple = {"int": d_int, "float": d_float, "bool": d_bool, "string": d_str, "bytes": d_bytes, "bigint": d_bigint}
    if k in simple or (k == "literal" and t.get("bigint")):
        return simple.get(k, d_bigint)
    if k == "literal":
        lit = t.get("value")
        return lambda b, p: (lit, p)
    if k in ("null", "never"):
        return d_null
    if k == "optional":
        inner = _dec_of(st, t["of"])

        def dec(b, p):
            if not b[p]:
                return None, p + 1
            return inner(b, p + 1)
        return dec
    if k == "list":
        inner = _dec_of(st, t["of"])

        def dec(b, p):
            n = _U32u(b, p)[0]; p += 4; out = []; ap = out.append
            for _ in range(n):
                x, p = inner(b, p)
                ap(x)
            return out, p
        return dec
    if k == "map":
        kd, vd = _dec_of(st, t["key"]), _dec_of(st, t["value"])

        def dec(b, p):
            n = _U32u(b, p)[0]; p += 4; out = {}
            for _ in range(n):
                a, p = kd(b, p)
                out[a], p = vd(b, p)
            return out, p
        return dec
    if k == "tuple":
        items = tuple(_dec_of(st, it) for it in t["items"])

        def dec(b, p):
            out = []
            for f in items:
                x, p = f(b, p)
                out.append(x)
            return tuple(out), p
        return dec
    if k == "union":
        subs = tuple(_dec_of(st, m) for m in t["members"])

        def dec(b, p):
            return subs[_U32u(b, p)[0]](b, p + 4)
        return dec
    if k in ("unknown", "interface"):
        return d_any
    if k == "enum":
        vals = _codec_enum(st, t["id"])[0]
        return lambda b, p: (vals[_U32u(b, p)[0]], p + 4)
    if k == "class":
        entry = st.types[t["id"]]
        if entry.get("kind") == "opaque":
            cls = st.host_type(entry["qualified_name"])
            return lambda b, p: (handle_obj(cls, _U64u(b, p)[0]), p + 8)
        args = t.get("args") or ()
        gen = st.class_dec.get(t["id"]) if not args else None
        if gen is not None:
            return gen
        fields = []
        holder = {}

        def dec(b, p):
            vals = {}
            for name, fd in fields:
                vals[name], p = fd(b, p)
            cls = holder["cls"]
            if not isinstance(cls, type):
                return vals, p
            py_names = holder["py_names"]
            if py_names:
                vals = {py_names.get(k, k): v for k, v in vals.items()}
            return cls.model_construct(**vals), p
        st.__dict__.setdefault("_decoders_by_type", {})[json.dumps(t, sort_keys=True)] = dec
        holder["cls"] = _pytype_of_desc(st, t)
        holder["py_names"] = _field_attr_names(holder["cls"])
        fields.extend((fd["name"], _dec_of(st, _subst_t(fd["type"], args) if args else fd["type"])) for fd in entry.get("fields", ()))
        return dec
    if k == "function":
        spec = _described_fn_spec(st, t)
        if spec is not None:
            return lambda b, p: (closure(spec, _U64u(b, p)[0]), p + 8)
    return _unavailable_result(k)


def _params_codecs(st, params):
    """`(name, encoder, has_default)` of each parameter of a `describe` entry."""
    return tuple((p["name"], _enc_of(st, p["type"]), bool(p.get("has_default"))) for p in params)


def _entry_codecs(st, entry, key=None, throws=True):
    """The parameter encoders and the result decoder of a `describe` entry
    (a function of another package, or a generic function's derived
    instance), built once and kept with it."""
    cache = st.__dict__.setdefault("_entry_codecs", {})
    k = key if key is not None else ("fid", entry["id"])
    hit = cache.get(k)
    if hit is None:
        params = _params_codecs(st, entry["params"])
        rdec = _dec_of(st, entry["returns"])

        def dec(data):
            return rdec(data, 0)[0]

        if throws:
            dec.throws = entry.get("throws")
        hit = cache[k] = (params, dec)
    return hit


def _encode_args(fqn, name, params, kw):
    """Argument bytes: a presence byte per parameter, then its value."""
    w = bytearray()
    for pname, enc, dflt in params:
        if pname in kw:
            w.append(1)
            try:
                enc(kw[pname], w)
            except ArgError as e:
                raise bad_argument(fqn, e, pname) from None
        elif dflt:
            w.append(0)
        else:
            raise TypeError(f"{name}() missing required argument {pname!r}")
    return bytes(w)


def _norm_t(st, t):
    """A `describe` type with classes and enums by qualified name (ids and
    display names dropped), for comparing types."""
    if isinstance(t, dict):
        out = {k: _norm_t(st, x) for k, x in t.items() if k not in ("id", "name")}
        if "id" in t and t.get("kind") in ("class", "enum") and t["id"] < len(st.types):
            out["qualified_name"] = st.types[t["id"]]["qualified_name"]
        return out
    if isinstance(t, list):
        return [_norm_t(st, x) for x in t]
    return t


def _generic_member(st, members, v):
    """The member index of a union that an instance of a generic class is,
    or None (anything else crosses self-describing)."""
    if v is None or isinstance(v, (int, float, str, bytes, list, dict, tuple)):
        return None
    try:
        got = _desc_of_value(st, v)
    except TypeError:
        return None
    if not got or got.get("kind") != "class":
        return None
    entry = st.type_by_name.get(got.get("qualified_name"), {})
    if not entry.get("type_params"):
        return None
    got = _norm_t(st, got)
    same = [i for i, m in enumerate(members) if m.get("kind") == "class" and _norm_t(st, m).get("qualified_name") == got["qualified_name"]]
    for i in same:
        if _norm_t(st, members[i]) == got:
            return i
    return same[0] if len(same) == 1 else None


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
    for f in st.describe["functions"]:
        mo = f.get("method_of")
        if mo is not None and mo < len(st.types) and "interface" not in f:
            if st.types[mo]["qualified_name"] == cls_qn and f["name"].rpartition(".")[2] == meth:
                e = f
                break
        elif f.get("qualified_name") == fqn or f["name"] == fqn:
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
        params, dec = _entry_codecs(st, entry)
        opts = start(opts)
        try:
            data = _encode_args(self.fqn, self.name, params, kw)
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
        mo = f.get("method_of")
        if mo is not None and mo < len(st.types) and "interface" not in f:
            if st.types[mo]["qualified_name"] == cls_qn and f["name"].rpartition(".")[2] == meth:
                e = f
                break
        elif f["name"] == dname or f.get("qualified_name") == dname:
            e = f
    if e is None:
        raise NativeUnavailableError(f"`{dname}` is not available on the native back end: the library does not export it")
    cache[dname] = e
    return e


class _GenericCall:
    """One generic function's binding: `f(...)` infers its type arguments
    from the values; `f[T, ...](...)` gives its own ones; a method's class
    arguments come from a parametrized receiver."""

    def __init__(self, fqn, mode, required, optional, type_params, class_type_params, aliases, name):
        self.fqn, self.mode = fqn, mode
        self.required, self.optional = list(required), list(optional or ())
        self.type_params = list(type_params or ())
        self.class_type_params = list(class_type_params or ())
        self.aliases = dict(aliases or {})
        self.name = name

    def _type_args(self, st, entry, kw, explicit, named):
        names = entry.get("type_param_names") or (self.class_type_params + self.type_params)
        bound = [None] * len(names)
        ncls = len(names) - len(self.type_params) if len(names) >= len(self.type_params) else 0
        instance = "self" in self.required[:1]
        recv = kw.get("self")
        if self.class_type_params and recv is not None:
            meta = getattr(type(recv), "__pydantic_generic_metadata__", None)
            margs = (meta or {}).get("args") or ()
            for i, a in enumerate(margs[:ncls]):
                bound[i] = _desc_of_pytype(st, a)
            if (explicit is not None or named) and ncls and not margs:
                raise TypeError(
                    "_types= on a generic method requires a receiver that carries its class "
                    "type args (a reference, or a parameterized Pydantic instance)"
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

    def _prepare(self, args, kwargs, explicit):
        from . import _baml_codecs

        opts = kwargs.pop("_baml", None)
        named = kwargs.pop("_types", None)
        if named is not None and not isinstance(named, Mapping):
            raise TypeError("_types= takes a dict of type parameter names to types")
        dname = _baml_codecs.GENERIC.get(self.fqn)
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
        targs = self._type_args(st, entry, kw, explicit, named)
        derived, desc = _instantiate(st, entry["id"], targs)
        params, dec = _entry_codecs(st, desc, key=("derived", derived))
        opts = start(opts)
        try:
            data = _encode_args(self.fqn, self.name, params, kw)
        except BaseException:
            _drop_pending()
            raise
        return st, derived, data, opts, dec

    def call(self, args, kwargs, explicit=None):
        if self.mode == "async":
            async def run():
                st, derived, data, opts, dec = self._prepare(args, dict(kwargs), explicit)
                return await st.run_async(0, derived, data, opts, self.fqn, dec)

            return run()
        st, derived, data, opts, dec = self._prepare(args, dict(kwargs), explicit)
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


def define_function(fqn, mode="sync", *args, **kwargs):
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

    if mode == "async":

        async def unavailable(*a, **k):
            raise why()

    else:

        def unavailable(*a, **k):
            raise why()

    unavailable.__name__ = kwargs.get("binding_name", fqn.rpartition(".")[2])
    params = kwargs.get("type_params")
    class_params = kwargs.get("class_type_params")
    if not fqn.startswith("user.") and not (params or class_params):
        # A function of another package: bound from the library's
        # `describe` when the library exports it (by default
        # `baml.spawn.CancelToken`), at its first call.
        required = args[0] if args and isinstance(args[0], list) else []
        optional = args[1] if len(args) > 1 and isinstance(args[1], list) else []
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
        required = args[0] if args and isinstance(args[0], list) else []
        optional = args[1] if len(args) > 1 and isinstance(args[1], list) else []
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
_ERR_CYCLE = -8
_ERR_INVALID_OPERATION = -9
_ERR_FIELD_NOT_FOUND = -10
_TARGET_EXPORT = 0
_TARGET_CALLABLE = 1
_TARGET_RETURN_HANDLE = 0x200
_ARG_ABSENT, _ARG_PRESENT, _ARG_HANDLE, _ARG_MIXED = 0, 1, 2, 3
_VALUE_INLINE, _VALUE_HANDLE = 0, 1
_TAG_TYPE = 18
_TAG_REF_HANDLE = 19
_HANDLE_KIND_FUNCTION = 0
_HANDLE_KIND_FUTURE = 1
_HANDLE_KIND_OBJECT = 2
_HANDLE_KIND_INSTANCE = 3
_HANDLE_KIND_LIST = 4
_HANDLE_KIND_MAP = 5
_HANDLE_KIND_BYTES = 6
_HANDLE_KIND_STRING = 7
_HANDLE_KIND_BIGINT = 8
_HANDLE_KIND_TUPLE = 9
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
_FORMAT = 6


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


def d_int(b, p):
    return _I64u(b, p)[0], p + 8


def d_float(b, p):
    return _F64u(b, p)[0], p + 8


def d_bool(b, p):
    return b[p] != 0, p + 1


def d_str(b, p):
    n = _U32u(b, p)[0]
    q = p + 4 + n
    return b[p + 4 : q].decode(), q


def d_bytes(b, p):
    n = _U32u(b, p)[0]
    q = p + 4 + n
    return b[p + 4 : q], q


def d_null(b, p):
    return None, p


def literal_decoder(value):
    return lambda b, p: (value, p)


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


def e_any(v, w):
    """Writes `v` in the self-describing form (static type `unknown`, an
    interface, a type parameter), accepting what today's back end accepts."""
    if isinstance(v, BamlRef):
        hid = v._live(type(v).__name__)
        w.append(_TAG_REF_HANDLE)
        w += _U64p(hid)
        w.append(v._baml_kind)
        tid = v._baml_type_id
        w += _U32p(tid if tid is not None else 0xFFFFFFFF)
        return
    if type(v) is NativeClosure:
        hid = v._ref.live("this BAML closure")
        w.append(_TAG_REF_HANDLE)
        w += _U64p(hid)
        w.append(_HANDLE_KIND_FUNCTION)
        w += _U32p(0xFFFFFFFF)
        return
    t = type(v)
    cls = _state_sd_class.get(t) if _state_sd_class else None
    if cls is None and _state_sd_class:
        # A parametrized pydantic generic (`Box[int]`) or a user subclass of a
        # generated class crosses as the generated class, as today.
        meta = getattr(t, "__pydantic_generic_metadata__", None)
        origin = meta.get("origin") if meta else None
        if origin is not None:
            cls = _state_sd_class.get(origin)
        if cls is None:
            for base in t.__mro__[1:]:
                cls = _state_sd_class.get(base)
                if cls is not None:
                    break
    if cls is not None:
        w += cls[0]
        cls[1](v, w)
        return
    if v is None:
        w.append(0)
    elif t is NativeHandle:
        if v.type_id is None:
            w.append(12)
            w += _U64p(v._baml_handle.live(f"this {v.class_name}"))
            w.append(v.kind)
        else:
            w.append(10)
            w += _U32p(v.type_id)
            w += _U64p(v._baml_handle.live(f"this {v.class_name}"))
    elif t is HostValue:
        w += host_value_bytes(v)
    elif t is bool:
        w.append(1)
        w.append(1 if v else 0)
    elif t is int or is_int(v):
        v = int(v)
        if _I64_MIN <= v <= _I64_MAX:
            w.append(2)
            w += _I64p(v)
        else:
            w.append(6)
            e_bigint(v, w)
    elif isinstance(v, float):
        w.append(3)
        w += _F64p(float(v))
    elif t in _state_sd_enum:
        prefix, index = _state_sd_enum[t]
        ix = index.get(v)
        if ix is None:
            raise ArgError(f"{v!r}: the library's enum {t.__name__} has no such variant")
        w += prefix
        w += ix
    elif t is str or is_str(v):
        s = str(v).encode()
        w.append(4)
        w += _U32p(len(s))
        w += s
    elif isinstance(v, (bytes, bytearray)):
        v = bytes(v)
        w.append(5)
        w += _U32p(len(v))
        w += v
    elif isinstance(v, list):
        w.append(7)
        w += _U32p(len(v))
        for x in v:
            e_any(x, w)
    elif isinstance(v, dict):
        w.append(8)
        w += _U32p(len(v))
        for k, x in v.items():
            if type(k) is not str:
                raise ArgError(f"a map key must be a str, got {type(k).__name__} {k!r}")
            e_any(k, w)
            e_any(x, w)
    elif isinstance(v, tuple):
        w.append(9)
        w += _U32p(len(v))
        for x in v:
            e_any(x, w)
    elif _state is not None and _state.encode_by_describe(v, w):
        pass
    else:
        raise ArgError(
            f"{t.__name__} cannot cross as a self-described value: the library lists no class for it"
        )


def d_any(b, p):
    """Reads one self-describing value."""
    tag = b[p]
    p += 1
    if tag == 4:
        n = _U32u(b, p)[0]
        q = p + 4 + n
        return b[p + 4 : q].decode(), q
    if tag == 2:
        return _I64u(b, p)[0], p + 8
    if tag == 0:
        return None, p
    if tag == 1:
        return b[p] != 0, p + 1
    if tag == 3:
        return _F64u(b, p)[0], p + 8
    if tag == 10:
        tid = _U32u(b, p)[0]
        return _state.decode_instance(tid, b, p + 4)
    if tag == 7:
        n = _U32u(b, p)[0]
        p += 4
        out = []
        for _ in range(n):
            x, p = d_any(b, p)
            out.append(x)
        return out, p
    if tag == 8:
        n = _U32u(b, p)[0]
        p += 4
        out = {}
        for _ in range(n):
            k, p = d_any(b, p)
            x, p = d_any(b, p)
            out[k] = x
        return out, p
    if tag == 9:
        n = _U32u(b, p)[0]
        p += 4
        out = []
        for _ in range(n):
            x, p = d_any(b, p)
            out.append(x)
        return tuple(out), p
    if tag == 5:
        return d_bytes(b, p)
    if tag == 6:
        return d_bigint(b, p)
    if tag == 11:
        tid, idx = struct.unpack_from("<II", b, p)
        return _state.enum_value(tid, idx), p + 8
    if tag == 13:
        name, p = d_str(b, p)
        n = _U32u(b, p)[0]
        p += 4
        fields = {}
        for _ in range(n):
            k, p = d_str(b, p)
            fields[k], p = d_any(b, p)
        return _state.instance_by_name(name, fields), p
    if tag == 14:
        name, p = d_str(b, p)
        variant, p = d_str(b, p)
        return _state.enum_by_name(name, variant), p
    if tag == 17:
        return host_value_of(_U64u(b, p)[0]), p + 8
    if tag == 12:
        # A handle with no listed class: a function value (kind 0), a future
        # (1) or an object (2). Owned, so it is released when collected.
        hid = _U64u(b, p)[0]
        kind = b[p + 8]
        if kind == 0:
            return NativeClosure(_UNTYPED_FN, hid), p + 9
        return NativeHandle("future" if kind == 1 else "object", None, hid, kind), p + 9
    if tag == _TAG_REF_HANDLE:
        hid = _U64u(b, p)[0]
        kind = b[p + 8]
        tid = _U32u(b, p + 9)[0]
        return _state.wrap_ref_handle(hid, kind, tid, None), p + 13
    raise ValueError(f"unknown self-describing tag {tag}")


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
    if isinstance(v, (BamlRef, WeakRef)):
        v.release()
        return
    if isinstance(v, NativeClosure):
        ref = v._ref
    elif isinstance(v, NativeHandle):
        ref = v._baml_handle
    else:
        ref = handle_ref(v)
    if ref is not None:
        ref.close()


# ----------------------------------------------------------------------------
# Function types: host functions and function values
# ----------------------------------------------------------------------------


class FnSpec:
    """A function type the library checks every value against: its
    parameter names (Python spellings; None for an unnamed one), how a
    host function's result and thrown value are written (self-describing),
    and how a function value's arguments are written (a count, then each
    argument self-describing)."""

    __slots__ = ("names", "ret", "throws", "args", "key", "sites")

    def __init__(self, names, ret, throws, args, key, sites=None):
        self.names = names
        self.ret = ret
        # A writer, None when the type declares no `throws` (any value is
        # taken, as `unknown`), or False for `throws never`.
        self.throws = throws
        self.args = args
        self.key = key
        # Every site of this function type: a function's describe name and a
        # parameter index (-1 for the result). The runtime binds the type to
        # the describe type at the first site the library exports, where
        # union members are in the order the library indexes them (a key
        # sorts them: two function types that differ only in member order
        # share a key).
        self.sites = sites
        if sites is not None:
            _FN_SPECS.append(self)


_FN_SPECS = []


class NativeClosure:
    """A BAML function value the library returned: `await f(...)` runs it as
    an async call, `f.call_sync(...)` blocks, as today's `BamlClosure`.
    Arguments go by position or by the function type's parameter names.
    The handle is released when the object is collected."""

    __slots__ = ("_ref", "_spec", "__weakref__")

    def __init__(self, spec, hid):
        self._spec = spec
        self._ref = HandleRef(hid, _state)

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
            # A function value that came through `unknown` (tag 12) has no
            # declared type the library can check calls against.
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
        for i, v in enumerate(values):
            if v is _MISSING:
                # As today: a BAML `InvalidArgument`.
                missing_argument("BAML closure", names[i] or f"arg{i}")
        w = bytearray()
        try:
            if self._spec.args is not None and not _contains_baml_ref(values):
                self._spec.args(values, w)
            else:
                st = _state or ensure()
                ft = st.fn_types.get(self._spec)
                params = ft.get("params", ()) if ft is not None else ()
                w += _U32p(len(values))
                for idx, val in enumerate(values):
                    if isinstance(val, BamlRef):
                        e_any(val, w)
                    elif idx < len(params) and self._spec.args is None:
                        e_any(val, w)
                    else:
                        e_any(val, w)
        except ArgError as e:
            raise bad_argument("BAML closure", e, e.param) from None
        return bytes(w)

    def _prepare(self, args, kwargs):
        opts = start(kwargs.pop("_baml", None))
        try:
            data = self._encode(args, kwargs)
            hid = self._ref.live("this BAML closure")
        except BaseException:
            # Nothing reaches the library: let go of what the arguments
            # registered (host functions, pins, host values).
            _drop_pending()
            raise
        return data, opts, hid

    async def __call__(self, *args, **kwargs):
        data, opts, hid = self._prepare(args, kwargs)
        st = _state or ensure()
        return await st.run_async(_TARGET_CALLABLE | _TARGET_RETURN_HANDLE, hid, data, opts, "BAML closure", st.fn_result(self._spec))

    def call_sync(self, *args, **kwargs):
        data, opts, hid = self._prepare(args, kwargs)
        st = _state or ensure()
        return st.run_sync(_TARGET_CALLABLE | _TARGET_RETURN_HANDLE, hid, data, opts, "BAML closure", st.fn_result(self._spec))

    def __repr__(self):
        return "<BamlClosure>"


BamlClosure = NativeClosure
FnRef = NativeClosure


class _FnResult:
    """How a call through a function value reads what it gets back: the
    result and a thrown value against the function type's declared
    `returns` and `throws` (union positions may come as tag 16)."""

    __slots__ = ("st", "returns", "throws")

    def __init__(self, st, returns, throws):
        self.st = st
        self.returns = returns
        self.throws = throws

    def __call__(self, b):
        return self.st.decode_at_ref(self.returns, b, 0)[0]


# A function value that came through `unknown` (tag 12): no declared type.
_UNTYPED_FN = None  # set below, once FnSpec exists


def closure(spec, hid):
    return NativeClosure(spec, hid)


class _HostFn:
    """A Python callable passed for a function-typed parameter: what the
    library calls it by (its id), and where it runs. `loop` is the event
    loop of the async call that passed it (its host calls run there, as
    tasks), or None for a sync call (they run on the calling thread while
    the call runs, else on a thread of their own). `ctx` is the context at
    the call."""

    __slots__ = ("fn", "spec", "loop", "ctx", "name")

    def __init__(self, fn, spec):
        self.fn = fn
        self.spec = spec
        self.loop = None
        self.ctx = None
        self.name = getattr(fn, "__qualname__", None) or type(fn).__name__


_host_ids = iter(range(1, 1 << 62))
# What the arguments (or a reply) being encoded on this thread registered,
# until the call (or reply) is accepted or refused: host function ids,
# pinned handles, host value sends.
# One attribute holding the three lists, so a call takes them with one
# thread-local lookup (each lookup costs about 0.15 us).
_pending = threading.local()
_SLOT = {"ids": 0, "refs": 1, "tokens": 2}
_NOTHING = ((), (), ())


# A stack of frames, one per call (or reply) being encoded on this thread:
# a BAML call made while another call's arguments are encoded (by user code
# an encoder runs, such as an int subclass's __int__) gets a frame of its
# own, so it never takes, binds or drops what the outer call registered.
def _stack():
    st = getattr(_pending, "s", None)
    if st is None:
        st = _pending.s = []
    return st


def _begin():
    """A new frame: called once per call (`start`) and per reply (`_answer`)
    before anything is encoded. None until something is registered in it
    (most calls register nothing)."""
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
    """(pinned handles, host value sends) of the reply being encoded: its
    frame is taken."""
    st = getattr(_pending, "s", None)
    f = st.pop() if st else None
    if f is None:
        return (), ()
    return f[1] or (), f[2] or ()


def _take_all():
    """(host function ids, pinned handles, host value sends) the call's
    arguments registered: its frame is taken."""
    st = getattr(_pending, "s", None)
    f = st.pop() if st else None
    if f is None:
        return _NOTHING
    return f[0] or (), f[1] or (), f[2] or ()


def _drop_pending():
    """The arguments of a call were refused before the call started: the
    host functions they registered never reach the library, the handles
    they pinned are let go, and their host value sends are not counted."""
    ids, refs, _tokens = _take_all()
    _unpin(refs)
    st = _state
    if ids and st is not None:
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
    if not stack:
        return
    if stack[-1] is None:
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


def enc_fn(v, w, spec):
    """A function-typed parameter: a function value the library returned
    (kind 0, its handle; the library checks it was issued under this type),
    or a Python callable, which becomes a host function (kind 1)."""
    if type(v) is NativeClosure:
        w.append(0)
        w += _U64p(v._ref.live("this BAML closure"))
        return
    if isinstance(v, type) or not callable(v):
        # A class is callable, but today's back end refuses one here.
        bad_value("a callable", v)
    st = _state or ensure()
    with _host_lock:
        hid = next(_host_ids)
    st.host_fns[hid] = _HostFn(v, spec)
    _plist("ids").append(hid)
    w.append(1)
    w += _U64p(hid)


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
    """Tag 17 and the token for `obj` (a new token when None). The send is
    counted only when the library accepts the bytes (`_commit_tokens`): it
    makes one object per accepted send and reports each when it frees it."""
    if token is None:
        with _host_lock:
            token = next(_host_tokens)
    _plist("tokens").append((token, obj))
    return b"\x11" + _U64p(token)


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
    """A host error reply (status 2): `HostCallable`'s message, class name,
    language and traceback, then the exception object as a host value."""
    w = bytearray()
    # As today (pyo3's `PyErr` display): `<qualified class name>: <str>`.
    try:
        shown = str(exc)
    except BaseException:  # noqa: BLE001 - as pyo3 writes it
        shown = "<exception str() failed>"
    try:
        qualname = type(exc).__qualname__
        if not isinstance(qualname, str):
            raise TypeError
    except BaseException:  # noqa: BLE001 - a class with no usable name
        qualname = "<unknown exception type>"
    try:
        name = type(exc).__name__
        if not isinstance(name, str):
            raise TypeError
    except BaseException:  # noqa: BLE001
        name = qualname
    message = f"{qualname}: {shown}"
    for text in (message, name, "python"):
        b = text.encode("utf-8", "backslashreplace")
        w += _U32p(len(b))
        w += b
    tb = None
    if exc.__traceback__ is not None:
        try:
            tb = "".join(traceback.format_exception(type(exc), exc, exc.__traceback__))
        except Exception:  # noqa: BLE001 - the traceback is best effort
            tb = None
    if tb is None:
        w.append(0)
    else:
        b = tb.encode("utf-8", "backslashreplace")
        w.append(1)
        w += _U32p(len(b))
        w += b
    w += _send_host_value(exc)
    return bytes(w)


def _host_exception(value):
    """The Python exception a thrown `baml.errors.HostCallable` (decoded)
    stands for, if it is one of this process's host errors."""
    if _class_name(value) != "baml.errors.HostCallable":
        return None
    handle = getattr(value, "field_handle", None) if not isinstance(value, NativeObject) else value.fields.get("_handle")
    if handle is None and hasattr(type(value), "model_fields"):
        for name, f in type(value).model_fields.items():
            if f.alias == "_handle":
                handle = getattr(value, name, None)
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
            value = d_any(data, 0)[0]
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

        # Bridge3 v6 C ABI bindings (all release the GIL via ctypes.CDLL).
        u8, u32, u64, i32 = ctypes.c_uint8, ctypes.c_uint32, ctypes.c_uint64, ctypes.c_int32
        pu8, pu32, pu64, psz = ctypes.POINTER(u8), ctypes.POINTER(u32), ctypes.POINTER(u64), ctypes.POINTER(sz)
        self._bind_opt_sym(lib, "baml_lib_interface_digest", [u8p, sz], sz)
        self._bind_opt_sym(lib, "baml_lib_stats", [u8p, sz], sz)
        self._bind_opt_sym(lib, "baml_lib_last_error", [u8p, sz], sz)
        self._bind_opt_sym(lib, "baml_lib_alloc", [u32, u8p, sz, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_alloc_typed", [u8p, sz, u8p, sz, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_snapshot", [u64, u8p, sz, psz, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_repr", [u64, u8p, sz, psz, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_field_get", [u64, u32, u32, u8p, sz, psz, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_field_set", [u64, u32, u32, u8p, sz], i32)
        self._bind_opt_sym(lib, "baml_lib_field_get_by_name", [u64, u8p, sz, u8p, sz, psz, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_field_set_by_name", [u64, u8p, sz, u8p, sz], i32)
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
        self._bind_opt_sym(lib, "baml_lib_bytes_len", [u64, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_bytes_read_at", [u64, u64, u8p, sz, psz], i32)
        self._bind_opt_sym(lib, "baml_lib_bytes_write_at", [u64, u64, u8p, sz], i32)
        self._bind_opt_sym(lib, "baml_lib_string_len", [u64, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_string_read_utf8", [u64, u8p, sz, psz, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_bigint_from_words", [u8, u8p, sz, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_bigint_to_words", [u64, pu8, u8p, sz, psz, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_tuple_len", [u64, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_tuple_get", [u64, u64, u8p, sz, psz, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_future_await", [u64, u32, u64, pu64], i32)
        self._bind_opt_sym(lib, "baml_lib_future_cancel", [u64, pu8], i32)
        self._bind_opt_sym(lib, "baml_lib_handle_same", [u64, u64, pu8], i32)
        self._bind_opt_sym(lib, "baml_lib_handle_type_id", [u64, pu32], i32)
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
        self.class_qn = {}  # host class -> describe name
        self.types = self.describe["types"]
        self.class_dec = {}  # type id -> typed decoder
        self.enum_vals = {}  # type id -> tuple of host enum members
        self.names = {}  # describe name -> host class / enum (lazy)
        self.host_names = None  # host class / enum -> describe name (lazy)
        self.type_by_name = {}  # describe name -> describe type
        self.bad = {}  # describe name of a class or enum -> what differs
        # Function types in full, by FnSpec, bound from each one's own site
        # when the library loads (`_bind`).
        self.fn_types = {}
        self.fn_results = {}  # FnSpec -> _FnResult
        # An exported function's declared throws type, by function id: under
        # a union of two or more members a thrown value names its member
        # (tag 16).
        self.throws_by_fid = {f["id"]: f.get("throws") for f in self.describe["functions"]}
        # Per-SDK-instance Bridge3 state (never process-global).
        self._intern_lock = threading.RLock()
        self._intern = weakref.WeakValueDictionary()
        self.ref_class_by_tid = {}
        self.ref_class_by_qn = {}
        self.iface_ref_by_tid = {}
        self.iface_ref_by_qn = {}
        self.iface_methods = {}  # (iface_qn, class_qn, method_name) -> describe func dict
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
        """Binds the generated codecs to this build of the library. A class,
        enum or function whose shape differs from the SDK's (a library packed
        from another version of the program) is not used: the functions that
        reach it raise, with what differs; the rest of the library works."""
        global _state_sd_class, _state_sd_enum
        by_name = {t["qualified_name"]: t for t in self.types}
        funcs = {}
        for f in self.describe["functions"]:
            # A method is matched by its class's qualified name: `describe`
            # names it `<class>.<method>` with the class's bare name, which
            # leaves out the namespace (`Greeter.create` for
            # `methods_on_classes.Greeter`).
            # A method of an interface implementation is matched by its export
            # name (`<Dog as Animal>.speak`): its class's own `speak` has the
            # short one.
            owner = f.get("method_of")
            if "interface" in f:
                funcs[f["name"]] = f
            elif owner is not None and owner < len(self.types):
                funcs[self.types[owner]["qualified_name"] + "." + f["name"].rpartition(".")[2]] = f
            else:
                funcs[f["name"]] = f
        # Each function type in full, from the first of its own sites the
        # library exports (see FnSpec.sites).
        self.fn_types, self.fn_results = {}, {}
        for spec in _FN_SPECS:
            for name, pos in spec.sites:
                f = funcs.get(name)
                if f is None:
                    continue
                t = f["returns"] if pos < 0 else (f["params"][pos]["type"] if pos < len(f["params"]) else None)
                if t is not None and t.get("kind") == "function" and "params" in t and self.ckey(t) == spec.key:
                    self.fn_types[spec] = t
                    break
        # A function type inside another value (a class field, a list
        # element) has no site: the first describe type with its key. Nested,
        # `describe` puts its parts under `signature`.
        unbound = {}
        for spec in _FN_SPECS:
            if spec not in self.fn_types:
                unbound.setdefault(spec.key, []).append(spec)
        if unbound:

            def scan(node):
                if isinstance(node, dict):
                    if node.get("kind") == "function" and isinstance(node.get("signature"), dict):
                        full = {"kind": "function", **node["signature"]}
                        for spec in unbound.pop(self.ckey(full), ()):
                            self.fn_types[spec] = full
                    for v in node.values():
                        if unbound:
                            scan(v)
                elif isinstance(node, list):
                    for v in node:
                        if unbound:
                            scan(v)

            scan(self.describe.get("types", []))
            scan(self.describe.get("functions", []))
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
        self.host_names = None
        self.bad = {}  # describe name of a class or enum -> what differs
        for qn, keys in shapes["classes"]:
            t = by_name.get(qn)
            if t is None:
                continue
            got = [self.ckey(f["type"]) for f in t.get("fields", ())]
            if t.get("kind") != "class" or got != keys:
                self.bad[qn] = f"class {qn} has fields {got} in the library and {keys} in the SDK"
        c._bind_classes(self, by_name)
        _state_sd_class = c.SD_CLASS
        _state_sd_enum = c.SD_ENUM
        self._close_bad(c)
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
        # Bind Bridge3 *Ref classes and per-function ref decoders & param describe types.
        self.ref_class_by_tid = {}
        self.ref_class_by_qn = {}
        ref_map = dict(getattr(c, "REF_CLASSES", None) or {})
        import importlib as _il
        for qn, (mod_path, attr_name, _fqn) in getattr(c, "NAMES", {}).items():
            if qn in ref_map:
                continue
            t = by_name.get(qn)
            if t is not None and t.get("kind") == "class":
                try:
                    mod = _il.import_module(mod_path)
                    rcls = getattr(mod, f"{attr_name}Ref", None)
                    if rcls is not None:
                        ref_map[qn] = rcls
                except Exception:
                    pass
        for qn, ref_cls in ref_map.items():
            t = by_name.get(qn)
            if t is not None and t.get("kind") == "class":
                tid = t["id"]
                self.ref_class_by_tid[tid] = ref_cls
                self.ref_class_by_qn[qn] = ref_cls
                ref_cls._baml_type_id = tid
                ref_cls._baml_fields_desc = tuple(t.get("fields", ()))
                ref_cls._baml_field_index = {fd["name"]: idx for idx, fd in enumerate(ref_cls._baml_fields_desc)}
        # Bind Bridge3 InterfaceRef subclasses and dynamic interface method dispatch table.
        self.iface_ref_by_tid = {}
        self.iface_ref_by_qn = {}
        iface_map = dict(getattr(c, "IFACE_REF_CLASSES", None) or {})
        for qn, (mod_path, attr_name) in getattr(c, "IFACE_REF_PATHS", {}).items():
            if qn in iface_map:
                continue
            try:
                mod = _il.import_module(mod_path)
                icls = getattr(mod, attr_name, None)
                if icls is not None:
                    iface_map[qn] = icls
            except Exception:
                pass
        for qn, icls in iface_map.items():
            t = by_name.get(qn)
            if t is not None and t.get("kind") == "interface":
                tid = t["id"]
                self.iface_ref_by_tid[tid] = icls
                self.iface_ref_by_qn[qn] = icls
                icls._baml_type_id = tid
                icls._baml_iface_fields = {fd["name"]: fd["type"] for fd in t.get("fields", ())}
        self.iface_methods = {}
        for f in self.describe["functions"]:
            iface_d = f.get("interface")
            cls_tid = f.get("class")
            mname = f.get("method")
            if isinstance(iface_d, dict) and cls_tid is not None and mname:
                itid = iface_d.get("id")
                if itid is not None and itid < len(self.types):
                    iqn = self.types[itid]["qualified_name"]
                    self.iface_methods[(iqn, cls_tid, mname)] = f
        self.func_desc_by_fi = [funcs.get(name) for name in c.FUNCS]
        self.func_param_types = [
            tuple(p["type"] for p in f["params"]) if f is not None else ()
            for f in self.func_desc_by_fi
        ]
        self.func_ref_decoders = []
        for i, f in enumerate(self.func_desc_by_fi):
            if f is not None and self.fids[i] >= 0:
                rdec = self.build_ref_decoder(f["returns"])
                setattr(rdec, "throws", f.get("throws"))
                self.func_ref_decoders.append(rdec)
            else:
                self.func_ref_decoders.append(None)
        # An exported function's result decoder carries its declared throws
        # type, which `raise_call` and `_discard` read a thrown value against
        # (under a union the library names the member, tag 16).
        for i, fid in enumerate(self.fids):
            if fid >= 0:
                for r in _RESULT_DECODERS.get(i, ()):
                    setattr(r, "throws", self.throws_by_fid.get(fid))
        # Published last: a function is usable once every table is bound.
        for i, fid in enumerate(self.fids):
            c._OK[i] = fid >= 0

    def _close_bad(self, c):
        """A class is bad when anything its fields reach is bad: an unchanged
        class around a changed one would otherwise be read with the SDK's
        layout of the inner one (thrown values, values through `unknown`).
        Then every typed codec of a bad class is unregistered, so its values
        go by name (an enum that differs keeps its by-variant-name mapping)."""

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
        for host, qn in list(self.class_qn.items()):
            if qn in self.bad:
                c.SD_CLASS.pop(host, None)
        for t in self.types:
            if t.get("qualified_name") in self.bad and t.get("kind") == "class":
                self.class_dec.pop(t["id"], None)

    def check_class(self, by_name, qn, fields):
        """The type id of class `qn` when the library lists it with the SDK's
        shape; None when it is not listed, or differs (recorded in `bad`)."""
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

    def enum_by_variant_name(self, by_name, qn, members, variants):
        """For an enum whose variants differ in the library: what a value
        through `unknown` sends, by its variant name (tag 11 with the
        library's type id and index). A member the library lacks is left
        out, and refused when sent."""
        t = by_name.get(qn)
        if t is None or t.get("kind") != "enum":
            return None
        pos = {v: i for i, v in enumerate(t.get("variants", ()))}
        index = {m: _U32p(pos[v]) for m, v in zip(members, variants) if v in pos}
        return (b"\x0b" + _U32p(t["id"]), index)

    def ckey(self, t):
        """`NTy::key` from a describe type: full depth, literal values, a union
        as the sorted set of its (flat) member keys, `opt(...)` when it admits
        null."""
        k = t.get("kind")
        if k == "union":
            return "union(" + "|".join(sorted(self.ckey(m) for m in t["members"])) + ")"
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
            return "unknown"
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

    def decode_instance(self, tid, b, p):
        dec = self.class_dec.get(tid)
        if dec is not None:
            return dec(b, p)
        t = self.types[tid]
        if t.get("kind") == "opaque":
            # A handle of a class the SDK has no codec for: still read its
            # 8 bytes, and own the handle (released when collected).
            return NativeHandle(t["qualified_name"], tid, _U64u(b, p)[0]), p + 8
        fields = {}
        for f in t.get("fields", ()):
            fields[f["name"]], p = self.decode_typed(f["type"], b, p)
        return self.instance_by_name(t["qualified_name"], fields), p

    def decode_at(self, t, b, p):
        """Reads a self-describing value at a position declared `t` (a
        describe type, None when not known). At a union position the library
        writes tag 16: a member index into the flat member list `describe`
        gives there, then the value in that member's typed form (an empty
        list under `string[] | int[]` says which member it is). Other tags
        are read as `d_any` reads them, following `t` into lists, maps and
        tuples, whose items may be union positions too."""
        if t is None:
            return d_any(b, p)
        tag = b[p]
        k = t.get("kind")
        if k == "optional":
            if tag == 0:
                return None, p + 1
            t = t["of"]
            k = t.get("kind")
        if tag == 16:
            if k != "union":
                raise ValueError(f"tag 16 (a union member) where the declared type is {k}")
            i = _U32u(b, p + 1)[0]
            return self.decode_typed(t["members"][i], b, p + 5)
        if tag == 7 and k == "list":
            n = _U32u(b, p + 1)[0]
            p += 5
            out = []
            for _ in range(n):
                x, p = self.decode_at(t["of"], b, p)
                out.append(x)
            return out, p
        if tag == 8 and k == "map":
            n = _U32u(b, p + 1)[0]
            p += 5
            out = {}
            for _ in range(n):
                key, p = self.decode_at(t["key"], b, p)
                out[key], p = self.decode_at(t["value"], b, p)
            return out, p
        if tag == 9 and k == "tuple":
            n = _U32u(b, p + 1)[0]
            items = t.get("items", ())
            p += 5
            out = []
            for j in range(n):
                x, p = self.decode_at(items[j] if j < len(items) else None, b, p)
                out.append(x)
            return tuple(out), p
        return d_any(b, p)

    def decode_typed(self, t, b, p):
        """Reads a typed value against a `describe` type (for classes the SDK
        has no codec for)."""
        k = t["kind"]
        if k == "int":
            return d_int(b, p)
        if k == "float":
            return d_float(b, p)
        if k == "bool":
            return d_bool(b, p)
        if k == "string":
            return d_str(b, p)
        if k == "bytes":
            return d_bytes(b, p)
        if k == "bigint":
            return d_bigint(b, p)
        if k in ("null", "never"):
            return None, p
        if k == "literal":
            if t.get("bigint"):
                return d_bigint(b, p)
            return t["value"], p
        if k == "class":
            return self.decode_instance(t["id"], b, p)
        if k == "enum":
            return self.enum_value(t["id"], _U32u(b, p)[0]), p + 4
        if k == "optional":
            if b[p]:
                return self.decode_typed(t["of"], b, p + 1)
            return None, p + 1
        if k == "list":
            n = _U32u(b, p)[0]
            p += 4
            out = []
            for _ in range(n):
                x, p = self.decode_typed(t["of"], b, p)
                out.append(x)
            return out, p
        if k == "map":
            n = _U32u(b, p)[0]
            p += 4
            out = {}
            for _ in range(n):
                key, p = self.decode_typed(t["key"], b, p)
                out[key], p = self.decode_typed(t["value"], b, p)
            return out, p
        if k == "tuple":
            out = []
            for item in t["items"]:
                x, p = self.decode_typed(item, b, p)
                out.append(x)
            return tuple(out), p
        if k == "union":
            i = _U32u(b, p)[0]
            return self.decode_typed(t["members"][i], b, p + 4)
        if k == "host_value":
            return host_value_of(_U64u(b, p + 1)[0]), p + 9
        return d_any(b, p)

    def instance_by_name(self, qn, fields):
        # The SDK's class only when the library's fields are the SDK's: a
        # value of a class that differs (or reaches one that does) is a
        # NativeObject with the library's fields, never a model with fields
        # missing or mistyped.
        cls = None if qn in self.bad else self.host_type(qn)
        if cls is not None and hasattr(cls, "model_construct"):
            renamed = {}
            by_alias = {(f.alias or n): n for n, f in cls.model_fields.items()}
            if set(by_alias) != set(fields):
                return NativeObject(self.fqn(qn), fields)
            for k, v in fields.items():
                renamed[by_alias.get(k, k)] = v
            try:
                return cls.model_construct(**renamed)
            except Exception:
                pass
        return NativeObject(self.fqn(qn), fields)

    # -- values of classes the SDK has no codec for ------------------------------

    def name_of_host(self, cls):
        """The describe name of a generated class or enum, from its host type."""
        m = self.host_names
        if m is None:
            m = {}
            for t in self.types:
                qn = t.get("qualified_name")
                if qn in self.codecs.NAMES:
                    h = self.host_type(qn)
                    if h is not None:
                        m.setdefault(h, qn)
            self.host_names = m
        return m.get(cls)

    def encode_by_describe(self, v, w):
        """Writes an instance of a generated class the SDK has no codec for (one
        reached only through `unknown`, or one that differs in the library):
        tag 10 and its fields from describe, by name. False when `v` is not an
        instance of a generated class."""
        for base in type(v).__mro__:
            qn = self.name_of_host(base)
            if qn is not None:
                break
        else:
            return False
        t = self.type_by_name.get(qn)
        if t is not None and t.get("kind") == "enum":
            # A value of an enum the SDK has no codec for: tag 11, by name.
            variants = t.get("variants") or []
            name = getattr(v, "name", None)
            if name not in variants:
                name = getattr(v, "value", v)
            if name not in variants:
                raise ArgError(f"{v!r}: the library's enum {qn} has no such variant")
            w.append(11)
            w += _U32p(t["id"])
            w += _U32p(variants.index(name))
            return True
        if t is None or t.get("kind") != "class":
            raise ArgError(f"{qn} cannot cross as a self-described value: the library does not list it")
        w.append(10)
        w += _U32p(t["id"])
        self.encode_instance(t, v, w)
        return True

    def encode_instance(self, t, v, w):
        qn = t["qualified_name"]
        lib_names = [f["name"] for f in t.get("fields", ())]
        if isinstance(v, Mapping):
            for k in v:
                if k not in lib_names:
                    raise ArgError(f"{qn} has no field {k!r} in the library")
            get = v.get
        elif hasattr(type(v), "model_fields"):
            by_alias = {(f.alias or n): n for n, f in type(v).model_fields.items()}
            # An SDK class that differs from the library's (or reaches one
            # that does) is never sent: a renamed field would arrive as null
            # and a field the library lacks would be dropped, with no error.
            if qn in self.bad or set(by_alias) != set(lib_names):
                raise ArgError(
                    f"{qn} cannot be sent: the library was built from another version of the "
                    f"program (fields {lib_names} in the library, {list(by_alias)} in the SDK"
                    + (f"; {self.bad[qn]}" if qn in self.bad else "")
                    + ")"
                )
            get = lambda name, default: getattr(v, by_alias.get(name, name), default)  # noqa: E731
        else:
            bad_value(f"a {qn}", v)
        for f in t.get("fields", ()):
            x = get(f["name"], _MISSING)
            if x is _MISSING:
                if f["type"]["kind"] not in ("optional", "null"):
                    raise ArgError(f"{t['qualified_name']} requires field `{f['name']}`")
                x = None
            self.encode_typed(f["type"], x, w)

    def encode_typed(self, t, v, w):
        """Writes `v` in the typed form of a describe type."""
        k = t["kind"]
        if k == "int":
            if type(v) is not int:
                v = as_int(v)
            if not _I64_MIN <= v <= _I64_MAX:
                bad_value("int", v)
            w += _I64p(v)
        elif k == "float":
            w += _F64p(v if type(v) is float else as_float(v))
        elif k == "bool":
            if type(v) is not bool:
                bad_value("bool", v)
            w.append(1 if v else 0)
        elif k == "string":
            if type(v) is not str:
                v = as_str(v)
            s = v.encode()
            w += _U32p(len(s))
            w += s
        elif k == "bytes":
            if not isinstance(v, (bytes, bytearray)):
                bad_value("bytes", v)
            w += _U32p(len(v))
            w += v
        elif k == "bigint":
            if type(v) is not int:
                v = as_int(v)
            e_bigint(v, w)
        elif k in ("null", "never"):
            if v is not None:
                bad_value("None", v)
        elif k == "literal" and t.get("bigint"):
            if type(v) is not int or str(v) != t["value"]:
                raise ArgError(f"expected {t['value']}n, got {v!r}")
            e_bigint(v, w)
        elif k == "literal":
            want = t["value"]
            if type(v) is not type(want) or v != want:
                raise ArgError(f"expected {want!r}, got {v!r}")
        elif k == "optional":
            if v is None:
                w.append(0)
            else:
                w.append(1)
                self.encode_typed(t["of"], v, w)
        elif k == "list":
            if not isinstance(v, (list, tuple)):
                bad_value("a list", v)
            w += _U32p(len(v))
            for x in v:
                self.encode_typed(t["of"], x, w)
        elif k == "map":
            if not isinstance(v, dict):
                bad_value("a dict", v)
            w += _U32p(len(v))
            for key, x in v.items():
                self.encode_typed(t["key"], key, w)
                self.encode_typed(t["value"], x, w)
        elif k == "tuple":
            items = t["items"]
            if not isinstance(v, (tuple, list)) or len(v) != len(items):
                bad_value(f"a tuple of {len(items)}", v)
            for it, x in zip(items, v):
                self.encode_typed(it, x, w)
        elif k == "class":
            ct = self.types[t["id"]]
            if ct.get("kind") == "opaque":
                w += _U64p(any_handle(v, ct["qualified_name"]))
            else:
                self.encode_instance(ct, v, w)
        elif k == "enum":
            vt = self.types[t["id"]]
            name = v.name if isinstance(v, enum.Enum) else v
            try:
                w += _U32p(vt.get("variants", []).index(name))
            except ValueError:
                raise ArgError(f"{v!r} is not a variant of {vt['qualified_name']}") from None
        elif k in ("union", "unknown", "interface"):
            e_any(v, w)
        elif k == "host_value":
            w += host_value_bytes(v)
        else:
            raise ArgError(f"{type(v).__name__} cannot cross as {k}")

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
        if rc == _ERR_TYPE_MISMATCH:
            raise TypeMismatchError(msg or "type mismatch")
        if rc == _ERR_INDEX_OUT_OF_BOUNDS:
            raise IndexError(msg or "index out of bounds")
        if rc == _ERR_KEY_NOT_FOUND:
            raise KeyError(msg or "key not found")
        if rc == _ERR_CYCLE:
            raise BamlCycleError(msg or "cycle detected while snapshotting live object graph")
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

    def intern_proxy(self, hid, type_key, factory):
        """Per-`_State` proxy interning (H1).

        Keyed on `(hid, type_key)` (never `(hid, cls)` and never process-global).
        On intern hit, immediately releases the duplicate C ABI refcount outside
        the lock so repeated crossings of the same object never leak handles.
        """
        key = (hid, type_key)
        duplicate = False
        with self._intern_lock:
            existing = self._intern.get(key)
            if existing is not None and not existing._baml_released:
                duplicate = True
                proxy = existing
            else:
                proxy = factory(self, hid, type_key)
                self._intern[key] = proxy
        if duplicate and not _exiting and not self.broken:
            self.release(hid)
        return proxy

    def _type_key_of(self, t):
        if t is None:
            return ("any",)
        k = t.get("kind")
        if k == "class":
            return ("instance", t.get("id"))
        if k == "list":
            return ("list", self._type_key_of(t.get("of")))
        if k == "map":
            return ("map", self._type_key_of(t.get("key")), self._type_key_of(t.get("value")))
        if k == "tuple":
            return ("tuple", tuple(self._type_key_of(x) for x in t.get("items", ())))
        if k == "future":
            return ("future", self._type_key_of(t.get("of")), self._type_key_of(t.get("throws")))
        if k == "optional":
            return ("opt", self._type_key_of(t.get("of")))
        if k == "union":
            return ("union", tuple(self._type_key_of(m) for m in t.get("members", ())))
        if k == "bytes":
            return ("bytes",)
        if k == "string":
            return ("string",)
        if k == "bigint":
            return ("bigint",)
        if k == "enum":
            return ("enum", t.get("id"))
        if k == "function":
            return ("function", self.ckey(t))
        return (k,)

    def _fn_spec_for_desc(self, t):
        if t is None:
            return _UNTYPED_FN
        key = self.ckey(t)
        for spec, ft in self.fn_types.items():
            if spec.key == key:
                return spec
        # Build an ad-hoc FnSpec backed by describe types.
        ft = {"kind": "function", **t["signature"]} if ("params" not in t and isinstance(t.get("signature"), dict)) else t
        params = ft.get("params", ())
        names = tuple(f"arg{i}" for i in range(len(params)))
        spec = FnSpec(names, None, None, None, key, None)
        self.fn_types[spec] = ft
        return spec

    def wrap_ref_handle(self, hid, kind, tid, t=None):
        """Wraps a C ABI handle `(hid, kind, tid)` in the appropriate interned
        Bridge3 proxy for describe type `t` (or runtime kind/tid if `t` is None)."""
        if t is not None and t.get("kind") == "optional":
            t = t["of"]
        if t is not None and t.get("kind") == "union":
            # Narrow union member by runtime kind / tid.
            t = self._narrow_union_member(t, kind, tid)
        if t is not None and t.get("kind") == "interface":
            iface_tid = t.get("id")
            iface_cls = self.iface_ref_by_tid.get(iface_tid)
            if iface_cls is not None:
                return self.intern_proxy(
                    hid,
                    ("interface", iface_tid),
                    lambda st, h, tk: iface_cls._from_iface_handle(st, h, tk, kind, tid, t),
                )
        if kind == _HANDLE_KIND_INSTANCE:
            ref_cls = self.ref_class_by_tid.get(tid)
            if ref_cls is not None:
                proxy = self.intern_proxy(
                    hid,
                    ("instance", tid),
                    lambda st, h, tk: ref_cls._from_handle(st, h, tk, t),
                )
                if t is not None and t.get("args") and not (proxy._baml_desc_ty and proxy._baml_desc_ty.get("args")):
                    object.__setattr__(proxy, "_baml_desc_ty", t)
                return proxy
            # Fallback for classes without a generated *Ref class (e.g. generic/opaque).
            if tid < len(self.types):
                td = self.types[tid]
                if td.get("kind") == "opaque":
                    qn = td["qualified_name"]
                    host_cls = self.host_type(qn)
                    if host_cls is not None and issubclass(host_cls, BamlOpaque):
                        return handle_obj(host_cls, hid)
                    return NativeHandle(qn, tid, hid, kind)
                return self.intern_proxy(
                    hid,
                    ("instance", tid),
                    lambda st, h, tk: BamlRef._from_raw(st, h, tk, kind, tid),
                )
            return NativeHandle("object", None, hid, kind)
        if kind == _HANDLE_KIND_LIST:
            elem_t = t["of"] if (t is not None and t.get("kind") == "list") else None
            tk = ("list", self._type_key_of(elem_t))
            return self.intern_proxy(
                hid, tk, lambda st, h, k_: ListRef._from_handle(st, h, k_, elem_t)
            )
        if kind == _HANDLE_KIND_MAP:
            key_t = t["key"] if (t is not None and t.get("kind") == "map") else {"kind": "string"}
            val_t = t["value"] if (t is not None and t.get("kind") == "map") else None
            tk = ("map", self._type_key_of(key_t), self._type_key_of(val_t))
            return self.intern_proxy(
                hid, tk, lambda st, h, k_: MapRef._from_handle(st, h, k_, key_t, val_t)
            )
        if kind == _HANDLE_KIND_BYTES:
            return self.intern_proxy(
                hid, ("bytes",), lambda st, h, k_: BytesRef._from_handle(st, h, k_)
            )
        if kind == _HANDLE_KIND_STRING:
            return self.intern_proxy(
                hid, ("string",), lambda st, h, k_: StringRef._from_handle(st, h, k_)
            )
        if kind == _HANDLE_KIND_BIGINT:
            return self.intern_proxy(
                hid, ("bigint",), lambda st, h, k_: BigIntRef._from_handle(st, h, k_)
            )
        if kind == _HANDLE_KIND_TUPLE:
            items_t = tuple(t.get("items", ())) if (t is not None and t.get("kind") == "tuple") else None
            tk = ("tuple", tuple(self._type_key_of(x) for x in items_t) if items_t is not None else ())
            return self.intern_proxy(
                hid, tk, lambda st, h, k_: TupleRef._from_handle(st, h, k_, items_t)
            )
        if kind == _HANDLE_KIND_FUTURE:
            ok_t = t.get("of") if (t is not None and t.get("kind") == "future") else None
            err_t = t.get("throws") if (t is not None and t.get("kind") == "future") else None
            tk = ("future", self._type_key_of(ok_t), self._type_key_of(err_t))
            return self.intern_proxy(
                hid, tk, lambda st, h, k_: FutureRef._from_handle(st, h, k_, ok_t, err_t)
            )
        if kind == _HANDLE_KIND_FUNCTION:
            spec = self._fn_spec_for_desc(t)
            return NativeClosure(spec, hid)
        if kind == _HANDLE_KIND_OBJECT:
            if tid != 0xFFFFFFFF and tid < len(self.types):
                qn = self.types[tid]["qualified_name"]
                host_cls = self.host_type(qn)
                if host_cls is not None and issubclass(host_cls, BamlOpaque):
                    return handle_obj(host_cls, hid)
                return NativeHandle(qn, tid, hid, kind)
            return NativeHandle("object", None, hid, kind)
        return NativeHandle("object", None if tid == 0xFFFFFFFF else tid, hid, kind)

    def _narrow_union_member(self, union_t, kind, tid):
        for m in union_t.get("members", ()):
            mk = m.get("kind")
            if kind == _HANDLE_KIND_INSTANCE and mk == "class" and m.get("id") == tid:
                return m
            if kind == _HANDLE_KIND_LIST and mk == "list":
                return m
            if kind == _HANDLE_KIND_MAP and mk == "map":
                return m
            if kind == _HANDLE_KIND_BYTES and mk == "bytes":
                return m
            if kind == _HANDLE_KIND_STRING and mk == "string":
                return m
            if kind == _HANDLE_KIND_BIGINT and mk == "bigint":
                return m
            if kind == _HANDLE_KIND_TUPLE and mk == "tuple":
                return m
            if kind == _HANDLE_KIND_FUTURE and mk == "future":
                return m
            if kind == _HANDLE_KIND_FUNCTION and mk == "function":
                return m
            if kind == _HANDLE_KIND_OBJECT and mk == "class" and m.get("id") == tid:
                return m
        return None

    def decode_at_ref(self, t, b, p):
        """Decodes a ref-mode self-describing value at describe type `t`."""
        if t is None:
            return d_any(b, p)
        tag = b[p]
        k = t.get("kind")
        if k == "optional":
            if tag == 0:
                return None, p + 1
            t = t["of"]
            k = t.get("kind")
        if tag == _TAG_REF_HANDLE:
            hid = _U64u(b, p + 1)[0]
            kind = b[p + 9]
            tid = _U32u(b, p + 10)[0]
            return self.wrap_ref_handle(hid, kind, tid, t), p + 14
        if tag == 16:
            if k != "union":
                raise ValueError(f"tag 16 (union member) where declared type is {k}")
            i = _U32u(b, p + 1)[0]
            return self.decode_typed_ref(t["members"][i], b, p + 5)
        return self.decode_at(t, b, p)

    def decode_typed_ref(self, t, b, p):
        """Decodes a ref-mode typed return payload (`TARGET_RETURN_HANDLE`) at describe type `t`."""
        k = t["kind"]
        if k == "int":
            return d_int(b, p)
        if k == "float":
            return d_float(b, p)
        if k == "bool":
            return d_bool(b, p)
        if k in ("null", "never"):
            return None, p
        if k == "enum":
            return self.enum_value(t["id"], _U32u(b, p)[0]), p + 4
        if k == "literal":
            if t.get("bigint"):
                return d_bigint(b, p)
            return t["value"], p
        if k == "optional":
            if b[p]:
                return self.decode_typed_ref(t["of"], b, p + 1)
            return None, p + 1
        if k == "union":
            i = _U32u(b, p)[0]
            return self.decode_typed_ref(t["members"][i], b, p + 4)
        if k == "string":
            return self.wrap_ref_handle(_U64u(b, p)[0], _HANDLE_KIND_STRING, 0xFFFFFFFF, t), p + 8
        if k == "bytes":
            return self.wrap_ref_handle(_U64u(b, p)[0], _HANDLE_KIND_BYTES, 0xFFFFFFFF, t), p + 8
        if k == "bigint":
            return self.wrap_ref_handle(_U64u(b, p)[0], _HANDLE_KIND_BIGINT, 0xFFFFFFFF, t), p + 8
        if k == "list":
            return self.wrap_ref_handle(_U64u(b, p)[0], _HANDLE_KIND_LIST, 0xFFFFFFFF, t), p + 8
        if k == "map":
            return self.wrap_ref_handle(_U64u(b, p)[0], _HANDLE_KIND_MAP, 0xFFFFFFFF, t), p + 8
        if k == "tuple":
            return self.wrap_ref_handle(_U64u(b, p)[0], _HANDLE_KIND_TUPLE, 0xFFFFFFFF, t), p + 8
        if k == "future":
            return self.wrap_ref_handle(_U64u(b, p)[0], _HANDLE_KIND_FUTURE, 0xFFFFFFFF, t), p + 8
        if k == "function":
            return self.wrap_ref_handle(_U64u(b, p)[0], _HANDLE_KIND_FUNCTION, 0xFFFFFFFF, t), p + 8
        if k == "class":
            tid = t["id"]
            td = self.types[tid]
            kind = _HANDLE_KIND_OBJECT if td.get("kind") == "opaque" else _HANDLE_KIND_INSTANCE
            return self.wrap_ref_handle(_U64u(b, p)[0], kind, tid, t), p + 8
        if k == "host_value":
            return host_value_of(_U64u(b, p + 1)[0]), p + 9
        return self.decode_at_ref(t, b, p)

    def build_ref_decoder(self, ret_t):
        def _dec(data):
            return self.decode_typed_ref(ret_t, data, 0)[0]
        return _dec

    def _is_handle_bearing_desc(self, t):
        k = t.get("kind")
        if k in ("list", "map", "bytes", "string", "bigint", "tuple", "interface"):
            return True
        if k == "class":
            tid = t.get("id")
            if tid is not None and tid < len(self.types):
                return self.types[tid].get("kind") == "class"
        return False

    def _matches_ref_type(self, t, v):
        if not isinstance(v, BamlRef):
            return False
        k = t.get("kind")
        if k == "interface":
            return True
        if k == "class":
            actual_tid = v._baml_inst_tid if isinstance(v, InterfaceRef) else v._baml_type_id
            return v._baml_kind == _HANDLE_KIND_INSTANCE and actual_tid == t.get("id")
        if k == "list":
            return v._baml_kind == _HANDLE_KIND_LIST
        if k == "map":
            return v._baml_kind == _HANDLE_KIND_MAP
        if k == "bytes":
            return v._baml_kind == _HANDLE_KIND_BYTES
        if k == "string":
            return v._baml_kind == _HANDLE_KIND_STRING
        if k == "bigint":
            return v._baml_kind == _HANDLE_KIND_BIGINT
        if k == "tuple":
            return v._baml_kind == _HANDLE_KIND_TUPLE
        if k == "future":
            return v._baml_kind == _HANDLE_KIND_FUTURE
        return False

    def encode_mixed(self, t, v, w):
        """Encodes `v` in Format v6 mixed mode (`VALUE_INLINE = 0` or `VALUE_HANDLE = 1`)."""
        k = t["kind"]
        if k == "optional":
            if v is None:
                w.append(0)
            else:
                w.append(1)
                self.encode_mixed(t["of"], v, w)
            return
        if k == "int":
            if type(v) is bool or not (type(v) is int or is_int(v)):
                bad_value("int", v)
            e_int(v, w)
            return
        if k == "float":
            if type(v) is bool or not (type(v) is float or type(v) is int or is_int(v)):
                bad_value("float", v)
            e_float(v, w)
            return
        if k == "bool":
            if type(v) is not bool:
                bad_value("bool", v)
            w.append(1 if v else 0)
            return
        if k in ("null", "never"):
            if v is not None:
                bad_value("None", v)
            return
        if k == "literal":
            if t.get("bigint"):
                if type(v) is bool or not (type(v) is int or is_int(v)) or v != int(t["value"]):
                    bad_value(f"literal {t['value']}", v)
                e_bigint(v, w)
            else:
                want = t["value"]
                if type(v) is bool and type(want) is not bool:
                    bad_value(f"literal {want!r}", v)
                if type(want) is bool and type(v) is not bool:
                    bad_value(f"literal {want!r}", v)
                if v != want:
                    bad_value(f"literal {want!r}", v)
            return
        if k == "enum":
            td = self.types[t["id"]]
            variants = td.get("variants", ())
            qn = td["qualified_name"]
            if isinstance(v, enum.Enum):
                host_cls = self.host_type(qn)
                if host_cls is not None and not isinstance(v, host_cls):
                    bad_value(qn, v)
                name = v.name
            elif type(v) is str:
                name = v
            else:
                bad_value(qn, v)
            try:
                idx = variants.index(name)
            except ValueError:
                bad_value(qn, v)
            w += _U32p(idx)
            return
        if k == "string":
            if isinstance(v, StringRef):
                w.append(_VALUE_HANDLE)
                w += _U64p(v._live("StringRef"))
                return
            if isinstance(v, BamlRef):
                bad_value("str or StringRef", v)
            if type(v) is not str and not is_str(v):
                bad_value("str or StringRef", v)
            w.append(_VALUE_INLINE)
            e_str(v, w)
            return
        if k == "bytes":
            if isinstance(v, BytesRef):
                w.append(_VALUE_HANDLE)
                w += _U64p(v._live("BytesRef"))
                return
            if isinstance(v, BamlRef) or not isinstance(v, (bytes, bytearray)):
                bad_value("bytes or BytesRef", v)
            w.append(_VALUE_INLINE)
            e_bytes(v, w)
            return
        if k == "bigint":
            if isinstance(v, BigIntRef):
                w.append(_VALUE_HANDLE)
                w += _U64p(v._live("BigIntRef"))
                return
            if isinstance(v, BamlRef) or type(v) is bool or not (type(v) is int or is_int(v)):
                bad_value("int or BigIntRef", v)
            w.append(_VALUE_INLINE)
            e_bigint(int(v), w)
            return
        if k == "list":
            if isinstance(v, ListRef):
                w.append(_VALUE_HANDLE)
                w += _U64p(v._live("ListRef"))
                return
            if isinstance(v, BamlRef) or not isinstance(v, (list, tuple)):
                bad_value("list or ListRef", v)
            w.append(_VALUE_INLINE)
            w += _U32p(len(v))
            elem_t = t["of"]
            for idx, item in enumerate(v):
                try:
                    self.encode_mixed(elem_t, item, w)
                except ArgError as e:
                    at_index(e, idx)
                    raise
            return
        if k == "map":
            if isinstance(v, MapRef):
                w.append(_VALUE_HANDLE)
                w += _U64p(v._live("MapRef"))
                return
            if isinstance(v, BamlRef) or not is_mapping(v):
                bad_value("dict or MapRef", v)
            w.append(_VALUE_INLINE)
            w += _U32p(len(v))
            key_t, val_t = t["key"], t["value"]
            for mk, mv in v.items():
                self.encode_mixed(key_t, mk, w)
                try:
                    self.encode_mixed(val_t, mv, w)
                except ArgError as e:
                    at_entry(e, mk, True)
                    raise
            return
        if k == "tuple":
            if isinstance(v, TupleRef):
                w.append(_VALUE_HANDLE)
                w += _U64p(v._live("TupleRef"))
                return
            items_t = t["items"]
            if isinstance(v, BamlRef) or not isinstance(v, (tuple, list)) or len(v) != len(items_t):
                bad_value(f"tuple of length {len(items_t)} or TupleRef", v)
            w.append(_VALUE_INLINE)
            for idx, (it, iv) in enumerate(zip(items_t, v)):
                try:
                    self.encode_mixed(it, iv, w)
                except ArgError as e:
                    at_index(e, idx)
                    raise
            return
        if k == "class":
            tid = t["id"]
            td = self.types[tid]
            qn = td["qualified_name"]
            if td.get("kind") == "opaque":
                w += _U64p(any_handle(v, qn))
                return
            if isinstance(v, BamlRef):
                actual_tid = v._baml_inst_tid if isinstance(v, InterfaceRef) else v._baml_type_id
                if v._baml_kind != _HANDLE_KIND_INSTANCE or actual_tid != tid:
                    bad_value(qn, v)
                w.append(_VALUE_HANDLE)
                w += _U64p(v._live(qn))
                return
            host_cls = self.host_type(qn)
            if host_cls is not None and not isinstance(v, host_cls):
                if not isinstance(v, Mapping):
                    bad_value(host_cls.__name__, v)
            w.append(_VALUE_INLINE)
            self.encode_class_fields_mixed(td, v, w, t.get("args"))
            return
        if k == "future":
            if not isinstance(v, FutureRef):
                bad_value("FutureRef", v)
            w += _U64p(v._live("FutureRef"))
            return
        if k == "function":
            spec = self._fn_spec_for_desc(t)
            enc_fn(v, w, spec)
            return
        if k == "host_value":
            w += host_value_bytes(v)
            return
        if k == "union":
            members = t["members"]
            # Pass 1: if v is a BamlRef, match strictly by exact handle kind & type_id.
            if isinstance(v, BamlRef):
                for idx, m in enumerate(members):
                    if self._matches_ref_type(m, v):
                        w.append(16)
                        w += _U32p(idx)
                        self.encode_mixed(m, v, w)
                        return
                bad_value("a union member", v)
            # Pass 2: exact native class/enum/scalar match, then fallback trial with rollback.
            for exact_only in (True, False):
                for idx, m in enumerate(members):
                    if exact_only and not self._exact_native_match(m, v):
                        continue
                    mark = _mark()
                    w0 = len(w)
                    try:
                        w.append(16)
                        w += _U32p(idx)
                        self.encode_mixed(m, v, w)
                        return
                    except (ArgError, TypeError):
                        del w[w0:]
                        _rollback(mark)
            bad_value("a union member", v)
        # Fallback (`unknown`, `interface`, etc.)
        e_any(v, w)

    def _exact_native_match(self, m, v):
        k = m.get("kind")
        if k == "null":
            return v is None
        if k == "bool":
            return type(v) is bool
        if k == "int":
            return type(v) is int and not isinstance(v, enum.Enum)
        if k == "bigint":
            return type(v) is int and not isinstance(v, enum.Enum)
        if k == "float":
            return type(v) is float
        if k == "string":
            return type(v) is str and not isinstance(v, enum.Enum)
        if k == "bytes":
            return isinstance(v, (bytes, bytearray))
        if k == "class":
            td = self.types[m["id"]]
            host_cls = self.host_type(td["qualified_name"])
            return host_cls is not None and isinstance(v, host_cls)
        if k == "enum":
            td = self.types[m["id"]]
            host_cls = self.host_type(td["qualified_name"])
            return host_cls is not None and isinstance(v, host_cls)
        if k == "literal":
            want = m["value"]
            if type(v) is bool or type(want) is bool:
                return type(v) is type(want) and v == want
            return v == want
        if k == "list":
            return isinstance(v, list)
        if k == "map":
            return isinstance(v, dict)
        if k == "tuple":
            return isinstance(v, tuple) and len(v) == len(m.get("items", ()))
        return False

    def encode_class_fields_mixed(self, td, v, w, type_args=None):
        """Encodes all fields of class `td` from a Pydantic instance or Mapping in mixed mode."""
        fields = td.get("fields", ())
        if isinstance(v, Mapping):
            for fd in fields:
                fname = fd["name"]
                fdesc = _subst_desc_ty(fd["type"], type_args) if type_args else fd["type"]
                if fname not in v:
                    if fdesc.get("kind") == "optional":
                        val = None
                    else:
                        missing_field(fname)
                else:
                    val = v[fname]
                try:
                    self.encode_mixed(fdesc, val, w)
                except ArgError as e:
                    at_field(e, fname)
                    raise
            return
        py_names = _field_attr_names(type(v))
        for fd in fields:
            fname = fd["name"]
            fdesc = _subst_desc_ty(fd["type"], type_args) if type_args else fd["type"]
            attr = py_names.get(fname, fname)
            if not hasattr(v, attr):
                missing_field(fname)
            try:
                self.encode_mixed(fdesc, getattr(v, attr), w)
            except ArgError as e:
                at_field(e, fname)
                raise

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
        return self.run_sync(_TARGET_EXPORT | _TARGET_RETURN_HANDLE, fid, args, opts, fqn, dec)

    def call_async_ref(self, fi, args, opts, fqn):
        fid = self.fids[fi]
        if fid < 0:
            _drop_pending()
            self.unavailable(fi, fqn)
        dec = self.func_ref_decoders[fi]
        return self.run_async(_TARGET_EXPORT | _TARGET_RETURN_HANDLE, fid, args, opts, fqn, dec)

    def _start_future_await(self, hid, timeout_ms, waiter, where, dec):
        if self.broken:
            raise RuntimeError(f"the BAML library cannot be used: {self.broken}")
        fn = getattr(self.lib, "baml_lib_future_await", None)
        if fn is None:
            raise NativeUnavailableError("baml_lib_future_await is not available in this library")
        with self.lock:
            out_call = ctypes.c_uint64(0)
            rc = fn(hid, _TARGET_RETURN_HANDLE, timeout_ms, ctypes.byref(out_call))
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
        def _dec(data):
            return self.decode_at_ref(ok_t, data, 0)[0]
        setattr(_dec, "throws", err_t)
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
        def _dec(data):
            return self.decode_at_ref(ok_t, data, 0)[0]
        setattr(_dec, "throws", err_t)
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
                    # Accepted, the library keeps the reply's handles until it
                    # has read it ("Handles in accepted bytes"); refused, it
                    # never reads them.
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
            # Decoded once (a handle in it is owned by one object). A Python
            # exception a callback raised (a host error), which BAML code
            # passed on: the caller gets the same object back, as today.
            value = self.decode_at_ref(getattr(dec, "throws", None), data, 0)[0]
            exc = _host_exception(value)
            if exc is not None:
                raise exc
            raise BamlError(value, class_name=_class_name(value))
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
                self.decode_at(getattr(dec, "throws", None), data, 0)
            elif status == PANICKED:
                d_any(data, 0)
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
        # Keep the persistent daemon reader running whenever host functions or
        # host values cross into the library, so late callbacks or drop notices
        # remain serviced even after an `asyncio.run(...)` loop closes.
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
        # The call has an id: the library keeps the handles its arguments
        # name until it has read them ("Handles in accepted bytes").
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
        """A host call's arguments, each read against the declared type of
        its parameter in the callback's function type (Bridge3 ref mode)."""
        ft = self.fn_types.get(spec)
        params = ft["params"] if ft is not None else ()
        n = _U32u(data, 0)[0]
        p = 4
        args = []
        for j in range(n):
            x, p = self.decode_at_ref(params[j] if j < len(params) else None, data, p)
            args.append(x)
        return args

    def fn_result(self, spec):
        """The result decoder of a call through a function value of type
        `spec`: its result and thrown value read against the declared
        types."""
        r = self.fn_results.get(spec)
        if r is None:
            ft = self.fn_types.get(spec)
            r = _FnResult(self, ft["returns"] if ft else None, ft["throws"] if ft else None)
            self.fn_results[spec] = r
        return r

    def _answer(self, h, cid, value=_MISSING, exc=None):
        """The reply to a host call: (status, bytes, host value sends). It
        never fails: whatever goes wrong while building it (the text, the
        traceback, the encoding) still gives a reply: (status, bytes, host
        value sends, pinned handles). The sender lets go of the pins once the
        reply function returned: the library keeps the handles of a reply it
        accepted until it has read it ("Handles in accepted bytes")."""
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
                w = bytearray()
                e_any("a Python callback failed, and its error could not be described", w)
                status, data = _REPLY_THREW, bytes(w)
        pins, tokens = _take_reply()
        return status, data, tokens, pins

    def _reply(self, h, value, exc):
        """As today's back end:
        - a value is written against the function type's result type; one
          that does not fit is sent as itself, and the library ends the call
          with `baml.panics.HostContractViolation`; one that cannot be
          written at all is that contract violation, sent by this side;
        - a `BamlPanic` a nested BAML call raised stays that panic: the
          bytes it came in are sent back as a panic reply;
        - a `BamlError`, or a `BamlPanic` built in Python, is thrown as its
          value, against the declared throws type when it fits, else as
          itself (a contract violation);
        - any other exception (and `BamlError(None)`) is a host error: the
          library builds `baml.errors.HostCallable`, with the exception as a
          host value, so BAML code can catch it and the caller gets the same
          object back."""
        w = bytearray()
        m = _mark()
        if exc is None:
            try:
                h.spec.ret(value, w)
                return _REPLY_RETURNED, bytes(w)
            except Exception as e:  # noqa: BLE001 - not of the declared type
                why = e
                w = bytearray()
                _rollback(m)
            try:
                e_any(value, w)
                return _REPLY_RETURNED, bytes(w)
            except Exception:  # noqa: BLE001 - no BAML value at all
                _rollback(m)
                message = f"the callable's return value does not inhabit its declared type: result: {why}"
                panic = self._violation(message)
                if panic is not None:
                    return _REPLY_PANIC, panic
                return _REPLY_HOST_ERROR, _host_error_bytes(TypeError(message))
        if isinstance(exc, BamlPanic):
            raw = _panic_raw(exc)
            if raw is not None:
                return _REPLY_PANIC, raw
        if isinstance(exc, (BamlError, BamlPanic)) and exc.value is not None:
            for write in (h.spec.throws, e_any):
                if not write:
                    continue
                try:
                    write(exc.value, w)
                    return _REPLY_THREW, bytes(w)
                except Exception:  # noqa: BLE001 - try the next form
                    w = bytearray()
                    _rollback(m)
        return _REPLY_HOST_ERROR, _host_error_bytes(exc)

    def _violation(self, message):
        """A `baml.panics.HostContractViolation` with `message`, as a tag 10
        instance; None when the library does not list the class (then the
        reply is a host error: a panic is never sent as a bare string)."""
        return self.panic_bytes("baml.panics.HostContractViolation", {"message": message})

    def panic_bytes(self, qn, fields):
        """A `baml.panics` instance as a tag 10 value, from describe; None
        when the library does not list the class."""
        t = self.type_by_name.get(qn)
        if t is None or t.get("kind") != "class":
            return None
        w = bytearray(b"\x0a")
        w += _U32p(t["id"])
        try:
            self.encode_instance(t, fields, w)
        except Exception:  # noqa: BLE001 - fields the library's class does not have
            return None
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
            v = h.fn(*args)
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
        """Answers a host-call event. The host values the reply sends are
        counted first, and uncounted when the library did not take it; its
        handles are let go of once `host_reply` returned (accepted, the
        library keeps them until it has read the reply)."""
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
                    v = h.fn(*args)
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


def _no_write(v, w):
    raise ArgError("no function type")


_NO_SPEC = FnSpec((), _no_write, None, _no_write, "")
_UNTYPED_FN = FnSpec(None, _no_write, None, _no_write, "function")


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
    if trace is not None and not hasattr(trace, "model_fields"):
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


def class_arg(cls, v):
    """A class position: an instance (or a subclass), or a dict validated into
    the class, as today; an unrelated object with the right attributes is not."""
    if isinstance(v, cls):
        return v
    if isinstance(v, Mapping):
        # By BAML name only (not the Python attribute name), every required
        # field present, no other key; then built without validation, so the
        # field encoders check each value exactly as for an instance (no
        # pydantic coercion of "1" to 1), as today.
        by_wire = {(f.alias or n): n for n, f in cls.model_fields.items()}
        kw = {}
        for k, x in v.items():
            h = by_wire.get(k)
            if h is None:
                raise ArgError(f"{cls.__name__} has no field {k!r}")
            kw[h] = x
        for wire, h in by_wire.items():
            if h not in kw and cls.model_fields[h].is_required():
                raise ArgError(f"{cls.__name__} requires field {wire!r}")
        return cls.model_construct(**kw)
    bad_value(f"a {cls.__name__}", v)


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


def raise_status(status, data, fqn, asynchronous=False, timeout_ms=None, fid=None):
    """Turns a finished call's status into the exception today's SDK raises.
    A thrown value is read against the function's declared throws type
    (`fid`), so a union member it names (tag 16) is read."""
    if status == THREW:
        t = _state.throws_by_fid.get(fid) if _state is not None and fid is not None else None
        value, _ = _state.decode_at_ref(t, data, 0) if t is not None else d_any(data, 0)
        raise BamlError(value, class_name=_class_name(value))
    if status == PANICKED:
        value, _ = d_any(data, 0)
        cname = _class_name(value)
        # A cancellation a nested call let through (a callback that did not
        # catch it) is the Cancelled panic: raised as a cancellation, as today.
        cls = BamlCancelledError if cname == _CANCELLED else BamlPanic
        panic = cls(value, class_name=cname)
        # The bytes it came in: a callback it passes through sends them back
        # unchanged (a PANIC reply), so the caller sees the same panic.
        _mark_panic(panic, bytes(data))
        if cls is BamlCancelledError and asynchronous:
            err = asyncio.CancelledError(str(panic))
            err.reason = panic
            raise err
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
    if isinstance(value, BamlRef):
        qn = getattr(value, "_baml_qn", None)
        if qn:
            return _state.fqn(qn) if _state is not None else qn
        if _state is not None and value._baml_type_id is not None and value._baml_type_id < len(_state.types):
            return _state.fqn(_state.types[value._baml_type_id]["qualified_name"])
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
_state_sd_class: dict = {}
_state_sd_enum: dict = {}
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


def method(fi, mode, fqn, names, npos, instance, py_name, pnames=(), encoders=(), defaults=(), decoder=None):
    """The binding of a method the library runs (`Class.method`, `self`
    first for an instance method): the same argument rules as a free
    function's generated body. The first `npos` parameters may be given by
    position; every parameter may be given by name; an omitted one is
    UNSET (its default, or `InvalidArgument` when it has none)."""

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

    spec = function_spec(fi, fqn, pnames, encoders, defaults, decoder, mode)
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

    def __repr__(self):
        return f"<{type(self).__doc__ or 'view'} of {self._baml_target!r}>"

    def __eq__(self, other):
        return type(self) is type(other) and self._baml_target is other._baml_target

    def __hash__(self):
        return hash((type(self), id(self._baml_target)))


def on_target(bound):
    """A view's method: `bound` (a method binding taking the instance
    first) called with the instance the view holds."""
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


def upcast(obj, interface, views):
    """`obj` through `interface` (a BAML interface token, a generic one
    subscripted with its arguments: `Into["string"]` or `Into[str]`):
    `views` maps (token FQN, argument texts) to the view class."""
    origin = typing.get_origin(interface) or interface
    fqn = getattr(origin, "__baml_interface_fqn__", None)
    if fqn is None:
        raise TypeError(f"upcast() takes a BAML interface, not {interface!r}")
    args = typing.get_args(interface)
    texts = tuple(a if isinstance(a, str) else _UPCAST_TYPE_TEXT.get(a, getattr(a, "__name__", repr(a))) for a in args)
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


# -- functions from per-type codecs --------------------------------------------
#
# A generated function's stub names its types and calls the closure
# `function_spec` builds once, at import: it does what each generated
# argument encoder and result decoder did (load the library before reading
# the arguments, presence bytes, defaults, a missing argument, the
# function's name on a refusal), with the codecs of the parameters' and the
# result's types.

_RESULT_DECODERS = {}  # function index -> its result decoders (`.throws` bound at load)
_I64_LO, _I64_HI = -9223372036854775808, 9223372036854775807


def e_int(x, w):
    if type(x) is not int: x = as_int(x)
    if not _I64_LO <= x <= _I64_HI: bad_value("int", x)
    w += _I64p(x)


def e_float(x, w):
    if type(x) is not float: x = as_float(x)
    w += _F64p(x)


def e_bool(x, w):
    if type(x) is not bool: bad_value("bool", x)
    w.append(1 if x else 0)


def e_str(x, w):
    if type(x) is not str: x = as_str(x)
    s = x.encode(); w += _U32p(len(s)); w += s


def e_bytes(x, w):
    if not isinstance(x, (bytes, bytearray)): bad_value("bytes", x)
    w += _U32p(len(x)); w += x


def function_spec(fi, fqn, names, encoders, defaults, decoder, mode="sync") -> typing.Any:
    """The body of generated function `fi`: `call(args, opts)`, `args` a
    tuple in parameter order (UNSET where omitted). Bridge3 Format v6:
    accepts mixed native values and `*Ref` handles, and always returns `Ref(T)`."""
    ok = _codecs()._OK
    params = tuple(zip(names, encoders, defaults))

    def result(data):
        return decoder(data, 0)[0]

    _RESULT_DECODERS.setdefault(fi, []).append(result)
    st = _state
    if st is not None and fi < len(st.fids) and st.fids[fi] >= 0:
        setattr(result, "throws", st.throws_by_fid.get(st.fids[fi]))

    def absent(w, name, dflt):
        if dflt:
            w.append(_ARG_ABSENT)
        else:
            missing_argument(fqn, name)

    def encode_one(st_cur, w, name, enc, dflt, pty, x):
        if x is UNSET:
            absent(w, name, dflt)
            return
        if isinstance(x, BamlRef) and pty is not None and st_cur._is_handle_bearing_desc(pty) and st_cur._matches_ref_type(pty, x):
            w.append(_ARG_HANDLE)
            w += _U64p(x._live(name))
            return
        if pty is not None and (isinstance(x, BamlRef) or _contains_baml_ref(x) or pty.get("kind") == "future"):
            w.append(_ARG_MIXED)
            st_cur.encode_mixed(pty, x, w)
            return
        m = _mark()
        w0 = len(w)
        try:
            w.append(_ARG_PRESENT)
            enc(x, w)
        except (ArgError, TypeError):
            del w[w0:]
            _rollback(m)
            if pty is not None and (isinstance(x, BamlRef) or _contains_baml_ref(x)):
                w.append(_ARG_MIXED)
                st_cur.encode_mixed(pty, x, w)
            else:
                raise

    n = len(params)
    if n == 0:
        def encode(args):
            if not ok[fi]: prepare(fi, fqn)
            return b""
    else:
        def encode(args):
            if not ok[fi]: prepare(fi, fqn)
            st_cur = _state or ensure()
            ptys = st_cur.func_param_types[fi] if fi < len(st_cur.func_param_types) else ()
            w = bytearray()
            cur_name = params[0][0]
            try:
                for idx, ((name, enc, dflt), x) in enumerate(zip(params, args)):
                    cur_name = name
                    pty = ptys[idx] if idx < len(ptys) else None
                    encode_one(st_cur, w, name, enc, dflt, pty, x)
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
# Bridge3 v6 live handle proxies & helpers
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

    Ensures pins and host-value tokens are always released/rolled back on error
    and committed cleanly on success.
    """

    __slots__ = ("st", "ids", "pins", "tokens", "_committed")

    def __init__(self, st):
        self.st = st
        self.ids = ()
        self.pins = ()
        self.tokens = ()
        self._committed = False

    def __enter__(self):
        _begin()
        return self

    def take(self):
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
            if not self.pins and not self.tokens and not self.ids:
                _drop_pending()
            else:
                self.rollback()
        if self.pins:
            _unpin(self.pins)
            self.pins = ()
        return False


def _contains_baml_ref(v, _seen=None):
    """Cycle-safe check for whether `v` is or contains any `BamlRef`."""
    if isinstance(v, BamlRef):
        return True
    if v is None or type(v) in (int, float, bool, str, bytes, bytearray):
        return False
    if isinstance(v, (list, tuple)):
        if _seen is None:
            _seen = set()
        oid = id(v)
        if oid in _seen:
            return False
        _seen.add(oid)
        return any(_contains_baml_ref(x, _seen) for x in v)
    if isinstance(v, Mapping):
        if _seen is None:
            _seen = set()
        oid = id(v)
        if oid in _seen:
            return False
        _seen.add(oid)
        return any(_contains_baml_ref(k, _seen) or _contains_baml_ref(val, _seen) for k, val in v.items())
    mf = getattr(type(v), "model_fields", None)
    if mf:
        if _seen is None:
            _seen = set()
        oid = id(v)
        if oid in _seen:
            return False
        _seen.add(oid)
        return any(_contains_baml_ref(getattr(v, name, None), _seen) for name in mf)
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


def _subst_desc_ty(t, type_args):
    """Substitutes `{"kind": "erased", "type_param": i}` with `type_args[i]`."""
    if not type_args or not isinstance(t, dict):
        return t
    k = t.get("kind")
    if k == "erased" and "type_param" in t:
        idx = t["type_param"]
        if 0 <= idx < len(type_args):
            return type_args[idx]
        return t
    if k in ("list", "optional"):
        return {**t, "of": _subst_desc_ty(t["of"], type_args)}
    if k == "map":
        return {**t, "key": _subst_desc_ty(t["key"], type_args), "value": _subst_desc_ty(t["value"], type_args)}
    if k == "tuple":
        return {**t, "items": [_subst_desc_ty(x, type_args) for x in t["items"]]}
    if k == "union":
        return {**t, "members": [_subst_desc_ty(x, type_args) for x in t["members"]]}
    if k == "class" and t.get("args"):
        return {**t, "args": [_subst_desc_ty(x, type_args) for x in t["args"]]}
    return t


def _py_type_to_desc(st, py_ty):
    """Converts a Python type or `*Ref` class annotation into a `describe` type dict."""
    if isinstance(py_ty, dict) and "kind" in py_ty:
        return py_ty
    if isinstance(py_ty, _GenericRefAlias):
        tid = py_ty._origin._baml_type_id
        if tid is None:
            raise NativeUnavailableError(f"`{py_ty._origin.__name__}` is not bound in this native library")
        return {"kind": "class", "id": tid, "args": [_py_type_to_desc(st, a) for a in py_ty._type_args]}
    if py_ty is int:
        return {"kind": "int"}
    if py_ty is float:
        return {"kind": "float"}
    if py_ty is bool:
        return {"kind": "bool"}
    if py_ty is str or py_ty is StringRef:
        return {"kind": "string"}
    if py_ty is bytes or py_ty is BytesRef:
        return {"kind": "bytes"}
    if py_ty is BigIntRef:
        return {"kind": "bigint"}
    if py_ty is type(None) or py_ty is None:
        return {"kind": "null"}
    if isinstance(py_ty, type) and issubclass(py_ty, BamlRef):
        tid = py_ty._baml_type_id
        if tid is None:
            raise NativeUnavailableError(f"`{py_ty.__name__}` is not bound in this native library")
        if issubclass(py_ty, InterfaceRef):
            return {"kind": "interface", "id": tid}
        return {"kind": "class", "id": tid}
    # Check pydantic value class or enum registered in state
    qn = st.class_qn.get(py_ty)
    if qn is not None:
        td = st.type_by_name.get(qn)
        if td is not None:
            return {"kind": td["kind"], "id": td["id"]}
    # Check typing generic aliases (`list[T]`, `dict[K, V]`, `Optional[T]`, `Box[T]`, `ListRef[T]`, etc.)
    origin = typing.get_origin(py_ty)
    args = typing.get_args(py_ty)
    if origin is list or origin is ListRef:
        return {"kind": "list", "of": _py_type_to_desc(st, args[0])}
    if origin is dict or origin is MapRef:
        return {"kind": "map", "key": _py_type_to_desc(st, args[0]), "value": _py_type_to_desc(st, args[1])}
    if origin is tuple:
        return {"kind": "tuple", "items": [_py_type_to_desc(st, a) for a in args]}
    if origin is typing.Union or origin is types.UnionType:
        non_none = [a for a in args if a is not type(None)]
        if len(non_none) == 1 and len(non_none) < len(args):
            return {"kind": "optional", "of": _py_type_to_desc(st, non_none[0])}
        return {"kind": "union", "members": [_py_type_to_desc(st, a) for a in non_none]}
    if origin is not None and isinstance(origin, type):
        if issubclass(origin, BamlRef) and origin._baml_type_id is not None:
            return {"kind": "class", "id": origin._baml_type_id, "args": [_py_type_to_desc(st, a) for a in args]}
        oqn = st.class_qn.get(origin)
        if oqn is not None:
            td = st.type_by_name.get(oqn)
            if td is not None:
                return {"kind": "class", "id": td["id"], "args": [_py_type_to_desc(st, a) for a in args]}
    raise TypeError(f"cannot convert Python type {py_ty!r} to a BAML type descriptor")


class _GenericRefAlias:
    """Parameterized generic `*Ref` factory returned by `BoxRef[int]`."""

    def __init__(self, origin, type_args):
        self._origin = origin
        self._type_args = type_args if isinstance(type_args, tuple) else (type_args,)
        self.__origin__ = origin
        self.__args__ = self._type_args

    def __call__(self, *args, **kwargs):
        return self._origin._alloc_typed_call(self._type_args, args, kwargs)

    def from_value(self, value):
        return self._origin._from_value_typed(self._type_args, value)

    def __repr__(self):
        inner = ", ".join(getattr(a, "__name__", repr(a)) for a in self._type_args)
        return f"{self._origin.__name__}[{inner}]"


class BamlRef:
    """Base class for all Bridge3 live handles to objects on `bex2_heap`."""

    _baml_qn: typing.Optional[str] = None
    _baml_value_cls: typing.Any = None
    _baml_kind: int = _HANDLE_KIND_INSTANCE
    _baml_type_id: typing.Optional[int] = None
    _baml_type_params: int = 0
    _baml_fields_desc: tuple = ()
    _baml_field_index: dict = {}
    _baml_init_fields: tuple = ()

    def __class_getitem__(cls, params):
        if cls._baml_type_params > 0:
            return _GenericRefAlias(cls, params)
        return super().__class_getitem__(params)

    __slots__ = (
        "_baml_state",
        "_baml_hid",
        "_baml_type_key",
        "_baml_ref",
        "_baml_fin",
        "_baml_released",
        "_baml_desc_ty",
        "_baml_inst_kind",
        "_baml_inst_tid",
        "__weakref__",
    )

    def _init_handle(self, st, hid, type_key, kind, tid, desc_ty=None):
        object.__setattr__(self, "_baml_state", st)
        object.__setattr__(self, "_baml_hid", hid)
        object.__setattr__(self, "_baml_type_key", type_key)
        ref = HandleRef(hid, st)
        object.__setattr__(self, "_baml_ref", ref)
        object.__setattr__(self, "_baml_fin", weakref.finalize(self, _finalize_baml_ref, ref))
        object.__setattr__(self, "_baml_released", False)
        object.__setattr__(self, "_baml_desc_ty", desc_ty)
        object.__setattr__(self, "_baml_inst_kind", kind)
        object.__setattr__(self, "_baml_inst_tid", tid)

    @classmethod
    def _from_handle(cls, st, hid, type_key, desc_ty=None):
        obj = object.__new__(cls)
        obj._init_handle(st, hid, type_key, cls._baml_kind, cls._baml_type_id, desc_ty)
        return obj

    @classmethod
    def _from_raw(cls, st, hid, type_key, kind, tid):
        obj = object.__new__(cls)
        obj._init_handle(st, hid, type_key, kind, tid)
        return obj

    def _require_live(self):
        if self._baml_released or self._baml_ref.closed:
            raise ReleasedHandleError(f"{type(self).__name__} handle {self._baml_hid:#x} was released")
        return self._baml_state, self._baml_hid

    def _live(self, what):
        if self._baml_released or self._baml_ref.closed:
            raise ReleasedHandleError(f"{what} handle {self._baml_hid:#x} was released")
        return self._baml_ref.live(what)

    def release(self) -> None:
        """Eagerly releases this handle, evicts it from the intern table, and
        disarms its finalizer. Equality and hash remain immutable (H1)."""
        st = self._baml_state
        with st._intern_lock:
            if self._baml_released:
                return
            object.__setattr__(self, "_baml_released", True)
            key = (self._baml_hid, self._baml_type_key)
            if st._intern.get(key) is self:
                st._intern.pop(key, None)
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

    def snapshot(self):
        """Captures an eager, detached Python value snapshot of this live object."""
        st, hid = self._require_live()
        fn = st.lib.baml_lib_snapshot
        data = st._run_staged(lambda b, cap, ln, tk: fn(hid, b, cap, ln, tk), hid)
        return d_any(data, 0)[0]

    def downgrade(self) -> WeakRef:
        """Creates a non-rooting weak handle to this live object."""
        st, hid = self._require_live()
        out_weak = ctypes.c_uint64(0)
        rc = st.lib.baml_lib_handle_downgrade(hid, ctypes.byref(out_weak))
        if rc != _OK:
            st._raise_rc(rc, hid)
        kind = self._baml_kind
        tid = self._baml_type_id if self._baml_type_id is not None else 0xFFFFFFFF
        desc_ty = self._baml_desc_ty
        return WeakRef(st, out_weak.value, lambda strong_hid: st.wrap_ref_handle(strong_hid, kind, tid, desc_ty))

    def _field_get(self, field_name: str):
        st, hid = self._require_live()
        tid = self._baml_type_id
        idx = self._baml_field_index[field_name]
        fdesc = self._baml_fields_desc[idx]["type"]
        targs = self._baml_desc_ty.get("args") if isinstance(self._baml_desc_ty, dict) else None
        if targs:
            fdesc = _subst_desc_ty(fdesc, targs)
        fn = st.lib.baml_lib_field_get
        data = st._run_staged(lambda b, cap, ln, tk: fn(hid, tid, idx, b, cap, ln, tk), hid)
        return st.decode_at_ref(fdesc, data, 0)[0]

    def _field_set(self, field_name: str, value) -> None:
        st, hid = self._require_live()
        tid = self._baml_type_id
        idx = self._baml_field_index[field_name]
        fdesc = self._baml_fields_desc[idx]["type"]
        targs = self._baml_desc_ty.get("args") if isinstance(self._baml_desc_ty, dict) else None
        if targs:
            fdesc = _subst_desc_ty(fdesc, targs)
        with _EncodeFrame(st) as frame:
            w = bytearray()
            st.encode_mixed(fdesc, value, w)
            frame.take()
            raw = bytes(w)
            rc = st.lib.baml_lib_field_set(hid, tid, idx, raw, len(raw))
            if rc != _OK:
                frame.rollback()
                st._raise_rc(rc, hid)

    @classmethod
    def _alloc_typed_from_mapping(cls, type_args, field_values: Mapping):
        st = _state or ensure()
        tid = cls._baml_type_id
        if tid is None:
            raise NativeUnavailableError(f"`{cls.__name__}` is not bound in this native library")
        td = st.types[tid]
        arg_descs = [_py_type_to_desc(st, a) for a in type_args]
        desc_ty = {"kind": "class", "id": tid, "args": arg_descs}
        type_json = json.dumps(desc_ty).encode("utf-8")
        out_hid = ctypes.c_uint64(0)
        with _EncodeFrame(st) as frame:
            w = bytearray()
            st.encode_class_fields_mixed(td, field_values, w, arg_descs)
            frame.take()
            raw = bytes(w)
            rc = st.lib.baml_lib_alloc_typed(type_json, len(type_json), raw, len(raw), ctypes.byref(out_hid))
            if rc != _OK:
                frame.rollback()
                st._raise_rc(rc)
        return st.intern_proxy(
            out_hid.value,
            ("instance", tid),
            lambda s, h, tk: cls._from_handle(s, h, tk, desc_ty),
        )

    @classmethod
    def _alloc_typed_call(cls, type_args, args, kwargs):
        mapping = {}
        init_fields = cls._baml_init_fields
        for idx, val in enumerate(args):
            if idx >= len(init_fields):
                raise TypeError(f"{cls.__name__}() takes at most {len(init_fields)} positional arguments")
            py_name, wire_name, _ = init_fields[idx]
            mapping[wire_name] = val
        by_py = {py_n: wire_n for py_n, wire_n, _ in init_fields}
        for k, v in kwargs.items():
            mapping[by_py.get(k, k)] = v
        for py_n, wire_n, nullable in init_fields:
            if wire_n not in mapping and nullable:
                mapping[wire_n] = None
        return cls._alloc_typed_from_mapping(type_args, mapping)

    @classmethod
    def _from_value_typed(cls, type_args, value):
        st = _state or ensure()
        tid = cls._baml_type_id
        if tid is None:
            raise NativeUnavailableError(f"`{cls.__name__}` is not bound in this native library")
        td = st.types[tid]
        arg_descs = [_py_type_to_desc(st, a) for a in type_args]
        desc_ty = {"kind": "class", "id": tid, "args": arg_descs}
        type_json = json.dumps(desc_ty).encode("utf-8")
        out_hid = ctypes.c_uint64(0)
        with _EncodeFrame(st) as frame:
            w = bytearray()
            st.encode_class_fields_mixed(td, value, w, arg_descs)
            frame.take()
            raw = bytes(w)
            rc = st.lib.baml_lib_alloc_typed(type_json, len(type_json), raw, len(raw), ctypes.byref(out_hid))
            if rc != _OK:
                frame.rollback()
                st._raise_rc(rc)
        return st.intern_proxy(
            out_hid.value,
            ("instance", tid),
            lambda s, h, tk: cls._from_handle(s, h, tk, desc_ty),
        )

    @classmethod
    def _alloc_from_mapping(cls, field_values: Mapping):
        st = _state or ensure()
        tid = cls._baml_type_id
        if tid is None:
            raise NativeUnavailableError(f"`{cls.__name__}` is not bound in this native library")
        td = st.types[tid]
        out_hid = ctypes.c_uint64(0)
        with _EncodeFrame(st) as frame:
            w = bytearray()
            st.encode_class_fields_mixed(td, field_values, w)
            frame.take()
            raw = bytes(w)
            rc = st.lib.baml_lib_alloc(tid, raw, len(raw), ctypes.byref(out_hid))
            if rc != _OK:
                frame.rollback()
                st._raise_rc(rc)
        return st.intern_proxy(
            out_hid.value,
            ("instance", tid),
            lambda s, h, tk: cls._from_handle(s, h, tk),
        )

    @classmethod
    def from_value(cls, value):
        """Allocates a new live handle on `bex2_heap` from a Pydantic value."""
        st = _state or ensure()
        tid = cls._baml_type_id
        if tid is None:
            raise NativeUnavailableError(f"`{cls.__name__}` is not bound in this native library")
        td = st.types[tid]
        out_hid = ctypes.c_uint64(0)
        with _EncodeFrame(st) as frame:
            w = bytearray()
            st.encode_class_fields_mixed(td, value, w)
            frame.take()
            raw = bytes(w)
            rc = st.lib.baml_lib_alloc(tid, raw, len(raw), ctypes.byref(out_hid))
            if rc != _OK:
                frame.rollback()
                st._raise_rc(rc)
        return st.intern_proxy(
            out_hid.value,
            ("instance", tid),
            lambda s, h, tk: cls._from_handle(s, h, tk),
        )


class InterfaceRef(BamlRef):
    """Live handle to any BAML object implementing a specific BAML interface."""

    _baml_iface_fields: dict = {}

    @classmethod
    def _from_iface_handle(cls, st, hid, type_key, kind, inst_tid, desc_ty):
        obj = object.__new__(cls)
        obj._init_handle(st, hid, type_key, kind, inst_tid, desc_ty)
        return obj

    def _concrete_type_id(self) -> int:
        if self._baml_inst_tid is not None and self._baml_inst_tid != 0xFFFFFFFF:
            return self._baml_inst_tid
        st, hid = self._require_live()
        out_tid = ctypes.c_uint32(0)
        rc = st.lib.baml_lib_handle_type_id(hid, ctypes.byref(out_tid))
        if rc != _OK:
            st._raise_rc(rc, hid)
        object.__setattr__(self, "_baml_inst_tid", out_tid.value)
        return out_tid.value

    def as_concrete(self):
        """Downcasts this interface handle to its concrete runtime `*Ref` handle."""
        st, hid = self._require_live()
        tid = self._concrete_type_id()
        rc = st.lib.baml_lib_handle_retain(hid)
        if rc != _OK:
            st._raise_rc(rc, hid)
        return st.wrap_ref_handle(hid, self._baml_inst_kind, tid, None)

    def _field_desc_for_name(self, field_name: str):
        fdesc = self._baml_iface_fields.get(field_name)
        if fdesc is not None:
            return fdesc
        st = self._baml_state
        tid = self._concrete_type_id()
        if tid < len(st.types):
            for fd in st.types[tid].get("fields", ()):
                if fd["name"] == field_name:
                    return fd["type"]
        return None

    def _field_get_by_name(self, field_name: str):
        st, hid = self._require_live()
        fn = st.lib.baml_lib_field_get_by_name
        nb = field_name.encode("utf-8")
        data = st._run_staged(lambda b, cap, ln, tk: fn(hid, nb, len(nb), b, cap, ln, tk), hid)
        fdesc = self._field_desc_for_name(field_name)
        return st.decode_at_ref(fdesc, data, 0)[0]

    def _field_set_by_name(self, field_name: str, value) -> None:
        st, hid = self._require_live()
        fn = st.lib.baml_lib_field_set_by_name
        fdesc = self._field_desc_for_name(field_name)
        if fdesc is None:
            raise FieldNotFoundError(f"field `{field_name}` not found on {type(self).__name__}")
        nb = field_name.encode("utf-8")
        with _EncodeFrame(st) as frame:
            w = bytearray()
            st.encode_mixed(fdesc, value, w)
            frame.take()
            raw = bytes(w)
            rc = fn(hid, nb, len(nb), raw, len(raw))
            if rc != _OK:
                frame.rollback()
                st._raise_rc(rc, hid)

    def _call_iface_method(self, method_name: str, args: tuple, is_async: bool):
        st, hid = self._require_live()
        tid = self._concrete_type_id()
        if tid >= len(st.types):
            raise NativeUnavailableError(f"concrete type id {tid} not found in library")
        cls_qn = st.types[tid]["qualified_name"]
        f = st.iface_methods.get((self._baml_qn, tid, method_name))
        if f is None:
            raise NativeUnavailableError(
                f"interface method `{self._baml_qn}.{method_name}` not exported for `{cls_qn}`"
            )
        fid = f["id"]
        fqn = f["qualified_name"]
        params = f["params"]
        all_args = (self,) + tuple(args)
        with _EncodeFrame(st) as frame:
            w = bytearray()
            for idx, (p, val) in enumerate(zip(params, all_args)):
                pty = p["type"]
                if idx == 0:
                    w.append(_ARG_HANDLE)
                    w += _U64p(self._live("self"))
                elif isinstance(val, BamlRef) and st._is_handle_bearing_desc(pty) and st._matches_ref_type(pty, val):
                    w.append(_ARG_HANDLE)
                    w += _U64p(val._live(p["name"]))
                else:
                    w.append(_ARG_MIXED)
                    st.encode_mixed(pty, val, w)
            frame.take()
            raw = bytes(w)
        rdec = st.build_ref_decoder(f["returns"])
        setattr(rdec, "throws", f.get("throws"))
        if is_async:
            return st.run_async(_TARGET_EXPORT | _TARGET_RETURN_HANDLE, fid, raw, None, fqn, rdec)
        return st.run_sync(_TARGET_EXPORT | _TARGET_RETURN_HANDLE, fid, raw, None, fqn, rdec)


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


class StringRef(BamlRef):
    """Live handle to an immutable UTF-8 string on `bex2_heap`."""

    _baml_kind = _HANDLE_KIND_STRING
    __slots__ = ()

    @classmethod
    def _from_handle(cls, st, hid, type_key):
        obj = object.__new__(cls)
        obj._init_handle(st, hid, type_key, _HANDLE_KIND_STRING, None, {"kind": "string"})
        return obj

    def __len__(self) -> int:
        st, hid = self._require_live()
        out = ctypes.c_uint64(0)
        rc = st.lib.baml_lib_string_len(hid, ctypes.byref(out))
        if rc != _OK:
            st._raise_rc(rc, hid)
        return out.value

    def snapshot(self) -> str:
        return super().snapshot()


class BytesRef(BamlRef):
    """Live handle to a `uint8array` buffer on `bex2_heap`."""

    _baml_kind = _HANDLE_KIND_BYTES
    __slots__ = ()

    @classmethod
    def _from_handle(cls, st, hid, type_key):
        obj = object.__new__(cls)
        obj._init_handle(st, hid, type_key, _HANDLE_KIND_BYTES, None, {"kind": "bytes"})
        return obj

    def __len__(self) -> int:
        st, hid = self._require_live()
        out = ctypes.c_uint64(0)
        rc = st.lib.baml_lib_bytes_len(hid, ctypes.byref(out))
        if rc != _OK:
            st._raise_rc(rc, hid)
        return out.value

    def read_at(self, offset: int, length: int) -> bytes:
        st, hid = self._require_live()
        if offset < 0 or length < 0:
            raise IndexError(f"invalid range offset={offset}, length={length}")
        if length == 0:
            return b""
        buf = ctypes.create_string_buffer(length)
        out_len = ctypes.c_size_t(0)
        rc = st.lib.baml_lib_bytes_read_at(hid, offset, buf, length, ctypes.byref(out_len))
        if rc != _OK:
            st._raise_rc(rc, hid)
        return buf.raw[: out_len.value]

    def write_at(self, offset: int, data: bytes | bytearray) -> None:
        st, hid = self._require_live()
        if offset < 0:
            raise IndexError(f"negative offset {offset}")
        raw = bytes(data)
        rc = st.lib.baml_lib_bytes_write_at(hid, offset, raw, len(raw))
        if rc != _OK:
            st._raise_rc(rc, hid)

    def snapshot(self) -> bytes:
        return super().snapshot()


class BigIntRef(BamlRef):
    """Live handle to an immutable arbitrary-precision `bigint` on `bex2_heap`."""

    _baml_kind = _HANDLE_KIND_BIGINT
    __slots__ = ()

    @classmethod
    def _from_handle(cls, st, hid, type_key):
        obj = object.__new__(cls)
        obj._init_handle(st, hid, type_key, _HANDLE_KIND_BIGINT, None, {"kind": "bigint"})
        return obj

    def snapshot(self) -> int:
        return super().snapshot()


class ListRef(BamlRef, typing.Generic[_T]):
    """Live handle to a mutable BAML list on `bex2_heap`."""

    _baml_kind = _HANDLE_KIND_LIST
    __slots__ = ("_elem_t",)

    @classmethod
    def _from_handle(cls, st, hid, type_key, elem_t=None):
        obj = object.__new__(cls)
        obj._init_handle(st, hid, type_key, _HANDLE_KIND_LIST, None, {"kind": "list", "of": elem_t} if elem_t else {"kind": "list"})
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
        fn = st.lib.baml_lib_list_slice
        data = st._run_staged(lambda b, cap, ln, tk: fn(hid, start, end, b, cap, ln, tk), hid)
        n = _U32u(data, 0)[0]
        p = 4
        out = []
        elem_t = self._elem_t
        for _ in range(n):
            v, p = st.decode_at_ref(elem_t, data, p)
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
        return st.decode_at_ref(self._elem_t, data, 0)[0]

    def __setitem__(self, index: int, value) -> None:
        st, hid = self._require_live()
        if index < 0:
            index += len(self)
            if index < 0:
                raise IndexError("list index out of range")
        elem_t = self._elem_t or {"kind": "unknown"}
        with _EncodeFrame(st) as frame:
            w = bytearray()
            st.encode_mixed(elem_t, value, w)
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
            st.encode_mixed(elem_t, value, w)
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
            st.encode_mixed(elem_t, value, w)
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
            return st.decode_at_ref(self._elem_t, data, 0)[0]
        if index < 0:
            index += len(self)
            if index < 0:
                raise IndexError("pop index out of range")
        fn = st.lib.baml_lib_list_remove
        data = st._run_staged(lambda b, cap, ln, tk: fn(hid, index, b, cap, ln, tk), hid)
        return st.decode_at_ref(self._elem_t, data, 0)[0]

    def __delitem__(self, index: int) -> None:
        self.pop(index)

    def clear(self) -> None:
        st, hid = self._require_live()
        rc = st.lib.baml_lib_list_clear(hid)
        if rc != _OK:
            st._raise_rc(rc, hid)

    def __iter__(self) -> typing.Iterator[_T]:
        # Atomic single-call snapshot of element handles (no TOCTOU per-index loop).
        return iter(self.slice(0, len(self)))


class MapRef(BamlRef, typing.Generic[_K, _V]):
    """Live handle to a mutable BAML map on `bex2_heap`."""

    _baml_kind = _HANDLE_KIND_MAP
    __slots__ = ("_key_t", "_val_t")

    @classmethod
    def _from_handle(cls, st, hid, type_key, key_t=None, val_t=None):
        obj = object.__new__(cls)
        desc = {"kind": "map", "key": key_t or {"kind": "string"}, "value": val_t or {"kind": "unknown"}}
        obj._init_handle(st, hid, type_key, _HANDLE_KIND_MAP, None, desc)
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
            st.encode_mixed(self._key_t, key, w)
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
            st.encode_mixed(self._key_t, key, w)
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
        return st.decode_at_ref(self._val_t, data, 0)[0]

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
            st.encode_mixed(self._key_t, key, kw)
            vw = bytearray()
            st.encode_mixed(val_t, value, vw)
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
            st.encode_mixed(self._key_t, key, kw)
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
        return st.decode_at_ref(self._val_t, data, 0)[0]

    def keys(self) -> list[_K]:
        st, hid = self._require_live()
        fn = st.lib.baml_lib_map_keys
        data = st._run_staged(lambda b, cap, ln, tk: fn(hid, b, cap, ln, tk), hid)
        n = _U32u(data, 0)[0]
        p = 4
        out = []
        for _ in range(n):
            k, p = d_any(data, p)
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
            k, p = d_any(data, p)
            v, p = st.decode_at_ref(self._val_t, data, p)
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
    """Live handle to an immutable BAML tuple on `bex2_heap`."""

    _baml_kind = _HANDLE_KIND_TUPLE
    __slots__ = ("_items_t",)

    @classmethod
    def _from_handle(cls, st, hid, type_key, items_t=None):
        obj = object.__new__(cls)
        obj._init_handle(st, hid, type_key, _HANDLE_KIND_TUPLE, None, {"kind": "tuple", "items": list(items_t)} if items_t is not None else {"kind": "tuple"})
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
        return st.decode_at_ref(item_t, data, 0)[0]

    def __iter__(self):
        n = len(self)
        return (self[i] for i in range(n))


class FutureRef(BamlRef, typing.Generic[_T]):
    """Live handle to an in-flight BAML `Future<T, E>` on `bex2_heap`."""

    _baml_kind = _HANDLE_KIND_FUTURE
    __slots__ = ("_ok_t", "_err_t")

    @classmethod
    def _from_handle(cls, st, hid, type_key, ok_t=None, err_t=None):
        obj = object.__new__(cls)
        obj._init_handle(st, hid, type_key, _HANDLE_KIND_FUTURE, None, {"kind": "future", "of": ok_t, "throws": err_t})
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
