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
import ctypes
import json
import os
import select
import struct
import sys
import threading
import typing
import weakref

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


class BamlRefusedError(BamlError, TypeError):
    """The library did not run the call (an argument it could not read, too
    many calls in flight, a function that waits on a platform that cannot
    switch tasks, ...), or could not copy the result back. `.value` is the
    library's message. Also a `TypeError`: most refusals are arguments the
    library rejects, which the default back end reports as `TypeError`."""


class NativeUnavailableError(NotImplementedError):
    """This part of the SDK does not exist on the native back end yet: an LLM
    function, a stream, a method, a handle type, or a function the library
    was built without."""


def _unavailable(what: str):
    raise NativeUnavailableError(f"{what} is not available on the native back end")


class _PlaceholderType(type):
    def __getattr__(cls, name):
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


class generic:
    """A generic function: `identity[int](x)` is `identity(x)`. Type
    arguments are checked for arity, not sent: the library takes values of
    a type parameter self-described."""

    def __init__(self, f, params):
        self.f = f
        self.params = params
        self.__name__ = f.__name__
        self.__qualname__ = f.__qualname__
        self.__doc__ = f.__doc__
        self.__wrapped__ = f

    def __call__(self, *args, **kwargs):
        return self.f(*args, **kwargs)

    def __getitem__(self, args):
        n = len(args) if isinstance(args, tuple) else 1
        if n != len(self.params):
            raise TypeError(f"expected {len(self.params)} type argument(s) for {list(self.params)}, got {n}")
        return self.f


class BamlPyHandle(_Placeholder):
    pass


class BamlOpaque(_Placeholder):
    pass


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


def define_function(fqn, *args, **kwargs):
    """The binding of a function the native library cannot run (an LLM
    function, a stream, a method, a handle type): calling it raises, with the
    generator's reason."""

    def unavailable(*a, **k):
        from . import _baml_codecs

        why = _baml_codecs.WHY.get(fqn)
        raise NativeUnavailableError(
            f"`{fqn}` is not available on the native back end" + (f": {why}" if why else "")
        )

    unavailable.__name__ = kwargs.get("binding_name", fqn.rpartition(".")[2])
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
_OK, _TOO_SMALL, _EMPTY, _ALREADY = 0, 1, 2, 3
_EVENT_FINISHED = 1
# The byte format this runtime reads (`"format"` in describe).
_FORMAT = 2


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
    interface, a type parameter)."""
    t = type(v)
    cls = _state_sd_class.get(t) if _state_sd_class else None
    if cls is None and _state_sd_class:
        # A parametrized pydantic generic (`Box[int]`) is a subclass of the
        # generated class.
        meta = getattr(t, "__pydantic_generic_metadata__", None)
        origin = meta.get("origin") if meta else None
        if origin is not None:
            cls = _state_sd_class.get(origin)
    if cls is not None:
        w += cls[0]
        cls[1](v, w)
        return
    if v is None:
        w.append(0)
    elif t is bool:
        w.append(1)
        w.append(1 if v else 0)
    elif t is int or (isinstance(v, int) and t not in _state_sd_enum):
        if _I64_MIN <= v <= _I64_MAX:
            w.append(2)
            w += _I64p(v)
        else:
            w.append(6)
            e_bigint(v, w)
    elif t is float:
        w.append(3)
        w += _F64p(v)
    elif t in _state_sd_enum:
        prefix, index = _state_sd_enum[t]
        w += prefix
        w += index[v]
    elif t is str or isinstance(v, str):
        s = v.encode()
        w.append(4)
        w += _U32p(len(s))
        w += s
    elif isinstance(v, (bytes, bytearray, memoryview)):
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
            e_any(k, w)
            e_any(x, w)
    elif isinstance(v, tuple):
        w.append(9)
        w += _U32p(len(v))
        for x in v:
            e_any(x, w)
    else:
        raise TypeError(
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
    raise ValueError(f"unknown self-describing tag {tag}")


# ----------------------------------------------------------------------------
# The library
# ----------------------------------------------------------------------------


class _Result(ctypes.Structure):
    _fields_ = [
        ("call", ctypes.c_uint64),
        ("status", ctypes.c_uint32),
        ("reserved", ctypes.c_uint32),
        ("len", ctypes.c_uint64),
    ]


class _Event(ctypes.Structure):
    _fields_ = [
        ("call", ctypes.c_uint64),
        ("kind", ctypes.c_uint32),
        ("status", ctypes.c_uint32),
        ("len", ctypes.c_uint64),
    ]


class _Config(ctypes.Structure):
    _fields_ = [
        ("size", ctypes.c_uint32),
        ("workers", ctypes.c_uint32),
        ("max_calls", ctypes.c_uint32),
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


class _Waiter:
    """A sync call waiting on the event pump (a sync call with a timeout)."""

    __slots__ = ("event", "result")

    def __init__(self):
        self.event = threading.Event()
        self.result = None


def _set_result(fut, r):
    if not fut.done():
        fut.set_result(r)


def _set_exception(fut, e):
    if not fut.done():
        fut.set_exception(e)


def _default_library_path() -> str:
    here = os.path.dirname(os.path.abspath(__file__))
    ext = {"darwin": "dylib", "win32": "dll"}.get(sys.platform, "so")
    return os.path.join(here, f"baml_program.{ext}")


class _State:
    def __init__(self, path, workers, max_calls, codecs):
        lib = ctypes.CDLL(path, mode=getattr(os, "RTLD_LOCAL", 0))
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

        cfg = _Config(ctypes.sizeof(_Config), workers, max_calls)
        err, n = ctypes.create_string_buffer(4096), sz()
        rc = lib.baml_lib_init(ctypes.byref(cfg), err, 4096, ctypes.byref(n))
        if rc == _ALREADY:
            # Another SDK in this process loaded the same library file (dlopen
            # hands back the same instance). Two event pumps on one wake
            # descriptor would take each other's events, so refuse.
            raise RuntimeError(
                f"the BAML library {path} is already loaded in this process by another SDK; "
                "load each library file from one generated package only"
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
        self.pending = {}  # call id -> Future | _Waiter
        self.early = {}  # call id -> (status, bytes), finished before it was registered
        self.lock = threading.Lock()
        self.drain_lock = threading.Lock()
        self.ev = _Event()
        self.pev = ctypes.pointer(self.ev)
        self.evbuf = ctypes.create_string_buffer(4096)
        self.loops = weakref.WeakSet()
        self.timed_out = set()

        self.codecs = codecs
        self.class_qn = {}  # host class -> describe name
        self.types = self.describe["types"]
        self.class_dec = {}  # type id -> typed decoder
        self.enum_vals = {}  # type id -> tuple of host enum members
        self.names = {}  # describe name -> host class / enum (lazy)
        self._bind(codecs)

    # -- binding the generated codecs to this build of the library -------------

    def _bind(self, c):
        global _state_sd_class, _state_sd_enum
        funcs = {f["name"]: f for f in self.describe["functions"]}
        self.fids = []
        self.why = []
        self.may_wait = []
        for name, arity in zip(c.FUNCS, c.FUNC_ARITY):
            f = funcs.get(name)
            self.may_wait.append(f is None or f.get("may_wait", True) is not False)
            if f is None:
                self.fids.append(-1)
                self.why.append(f"the library {os.path.basename(self.path)} does not export it")
            elif len(f["params"]) != arity:
                self.fids.append(-1)
                self.why.append("the library's signature differs from the SDK's (stale library?)")
            else:
                self.fids.append(f["id"])
                self.why.append("")
        by_name = {t["qualified_name"]: t for t in self.types}
        self._check_shapes(json.loads(c.SHAPES), funcs, by_name)
        c._bind_classes(self, by_name)
        _state_sd_class = c.SD_CLASS
        _state_sd_enum = c.SD_ENUM
        perms = [None] * c.UNION_OCCURRENCES
        sites = json.loads(c.SITES)
        for owner, shape in sites:
            if owner[0] == "r":
                f = funcs.get(owner[1])
                t = f["returns"] if f else None
            else:
                t = by_name.get(owner[1])
                t = t["fields"][owner[2]]["type"] if t and owner[2] < len(t.get("fields", ())) else None
            if t is not None:
                self._walk(shape, t, perms)
        c._bind_unions(perms)

    def _check_shapes(self, shapes, funcs, by_name):
        """A library packed from another version of the program must not give
        wrong values: every class and function the SDK knows is compared,
        type by type, with describe; any difference fails the load."""
        bad = []
        for qn, keys in shapes["classes"]:
            t = by_name.get(qn)
            if t is None:
                continue
            got = [self.check_key(f["type"]) for f in t.get("fields", ())]
            if t.get("kind") != "class" or got != keys:
                bad.append(f"class {qn}: library {got}, SDK {keys}")
        for name, params, ret in shapes["functions"]:
            f = funcs.get(name)
            if f is None:
                continue
            got = [self.check_key(p["type"]) for p in f["params"]]
            got_ret = self.check_key(f["returns"])
            if got != params or got_ret != ret:
                bad.append(f"function {name}: library {got} -> {got_ret}, SDK {params} -> {ret}")
        if bad:
            raise RuntimeError(
                f"the BAML library {self.path} was built from another version of the program than this SDK "
                "(regenerate the SDK or repack the library):\n  " + "\n  ".join(bad[:20])
            )

    def check_key(self, t):
        """`NTy::check_key` from a describe type: full depth, literal values,
        sorted union members."""
        k = t.get("kind")
        if k == "optional":
            return f"opt({self.check_key(t['of'])})"
        if k == "list":
            return f"list({self.check_key(t['of'])})"
        if k == "map":
            return f"map({self.check_key(t['key'])},{self.check_key(t['value'])})"
        if k == "tuple":
            return "tuple(" + ",".join(self.check_key(x) for x in t["items"]) + ")"
        if k == "union":
            return "union(" + "|".join(sorted(self.check_key(x) for x in t["members"])) + ")"
        if k == "never":
            return "null"
        return self.key(t, 0)

    def check_class(self, by_name, qn, fields):
        """The type id of class `qn` when the library lists it, after
        checking its fields match the SDK's; None when it is not listed (no
        exported signature carries it)."""
        t = by_name.get(qn)
        if t is None:
            return None
        got = tuple(f["name"] for f in t.get("fields", ()))
        if t.get("kind") != "class" or got != fields:
            raise RuntimeError(
                f"the BAML library {self.path} does not match this SDK: class {qn} has "
                f"fields {got} in the library and {fields} in the SDK; regenerate or rebuild"
            )
        return t["id"]

    def check_enum(self, by_name, qn, variants):
        t = by_name.get(qn)
        if t is None:
            return None
        got = tuple(t.get("variants", ()))
        if t.get("kind") != "enum" or got != variants:
            raise RuntimeError(
                f"the BAML library {self.path} does not match this SDK: enum {qn} has "
                f"variants {got} in the library and {variants} in the SDK; regenerate or rebuild"
            )
        return t["id"]

    def _walk(self, shape, t, perms):
        if not shape:
            return
        k = shape[0]
        kind = t.get("kind")
        if k == "o" and kind == "optional":
            self._walk(shape[1], t["of"], perms)
        elif k == "l" and kind == "list":
            self._walk(shape[1], t["of"], perms)
        elif k == "m" and kind == "map":
            self._walk(shape[1], t["key"], perms)
            self._walk(shape[2], t["value"], perms)
        elif k == "t" and kind == "tuple":
            for s, item in zip(shape[1], t["items"]):
                self._walk(s, item, perms)
        elif k == "u" and kind == "union":
            uid, keys, members = shape[1], shape[2], shape[3]
            dkeys = [self.key(m, 0) for m in t["members"]]
            perm, used = [], set()
            for dk in dkeys:
                g = next((i for i, gk in enumerate(keys) if gk == dk and i not in used), None)
                if g is None:
                    perm = None
                    break
                used.add(g)
                perm.append(g)
            if perm is not None and len(perm) == len(keys):
                perms[uid] = perm
                for d, g in enumerate(perm):
                    self._walk(members[g], t["members"][d], perms)

    def key(self, t, depth):
        """The structural key of a `describe` type, as the generator computes
        it for a union member (`NTy::key`)."""
        if depth > 3:
            return "*"
        k = t.get("kind")
        d = depth + 1
        if k in ("class", "enum"):
            tid = t.get("id")
            qn = self.types[tid]["qualified_name"] if tid is not None else t.get("name", "")
            return f"{k}:{qn}"
        if k == "literal":
            v = t["value"]
            if isinstance(v, float):
                return "lit:float"
            return "lit:" + json.dumps(v, ensure_ascii=False)
        if k == "optional":
            return f"opt({self.key(t['of'], d)})"
        if k == "list":
            return f"list({self.key(t['of'], d)})"
        if k == "map":
            return f"map({self.key(t['key'], d)},{self.key(t['value'], d)})"
        if k == "tuple":
            return "tuple(" + ",".join(self.key(x, d) for x in t["items"]) + ")"
        if k == "union":
            return "union(" + "|".join(self.key(x, d) for x in t["members"]) + ")"
        if k == "interface":
            return "unknown"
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
        return cls

    def fqn(self, qn):
        entry = self.codecs.NAMES.get(qn)
        return entry[2] if entry is not None else qn

    def decode_instance(self, tid, b, p):
        dec = self.class_dec.get(tid)
        if dec is not None:
            return dec(b, p)
        t = self.types[tid]
        fields = {}
        for f in t.get("fields", ()):
            fields[f["name"]], p = self.decode_typed(f["type"], b, p)
        return self.instance_by_name(t["qualified_name"], fields), p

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
        return d_any(b, p)

    def instance_by_name(self, qn, fields):
        cls = self.host_type(qn)
        if cls is not None and hasattr(cls, "model_construct"):
            renamed = {}
            by_alias = {(f.alias or n): n for n, f in cls.model_fields.items()}
            for k, v in fields.items():
                renamed[by_alias.get(k, k)] = v
            try:
                return cls.model_construct(**renamed)
            except Exception:
                pass
        return NativeObject(self.fqn(qn), fields)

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

    # -- calls -------------------------------------------------------------------

    broken = None

    def fail_all(self, why):
        """The event pump cannot go on: fail every waiting call, and every
        later call at once, instead of letting them hang."""
        self.broken = why
        with self.lock:
            pending, self.pending = self.pending, {}
        for target in pending.values():
            err = RuntimeError(f"the BAML library's event pump stopped: {why}")
            if type(target) is _Waiter:
                target.result = err
                target.event.set()
            else:
                try:
                    target.get_loop().call_soon_threadsafe(_set_exception, target, err)
                except RuntimeError:
                    pass

    def unavailable(self, fi, fqn):
        raise NativeUnavailableError(f"`{fqn}` is not available on the native back end: {self.why[fi]}")

    def call_sync(self, fi, args, opts, fqn):
        fid = self.fids[fi]
        if fid < 0:
            self.unavailable(fi, fqn)
        if opts:
            _check_options(opts)
        if opts and opts.get("timeout_ms") is not None:
            return self._call_sync_timeout(fid, args, opts["timeout_ms"], fqn)
        cf = self._cffi
        if cf is not None:
            return cf.call_sync(self, fid, args, fqn)
        try:
            slot = self.slots.pop()
        except IndexError:
            slot = _Slot()
        res = slot.res
        rc = self._call_sync(0, fid, args, len(args), 0, slot.buf, _SLOT_CAP, slot.pres)
        status, n = res.status, res.len
        if rc == _OK:
            data = slot.buf[:n]
        elif rc == _TOO_SMALL:
            big = ctypes.create_string_buffer(n)
            self._take(res.call, big, n, None)
            data = big.raw
        else:
            self.slots.append(slot)
            raise RuntimeError(f"baml_lib_call_sync failed ({rc})")
        self.slots.append(slot)
        if status:
            raise_status(status, data, fqn)
        return data

    def _start(self, fid, args):
        if self.broken:
            raise RuntimeError(f"the BAML library's event pump stopped: {self.broken}")
        cid = self._call(0, fid, args, len(args), 0)
        if cid == 0:
            raise RuntimeError("the BAML library is not initialized")
        return cid

    def _register(self, cid, target):
        """Registers who waits for `cid`; returns its result if it already
        finished."""
        with self.lock:
            r = self.early.pop(cid, None)
            if r is None:
                self.pending[cid] = target
            return r

    def _call_sync_timeout(self, fid, args, timeout_ms, fqn):
        _check_timeout(timeout_ms)
        waiter = _Waiter()
        cid = self._start(fid, args)
        r = self._register(cid, waiter)
        if r is None:
            import time

            deadline = time.monotonic() + timeout_ms / 1000
            while not waiter.event.is_set():
                left = deadline - time.monotonic()
                if left <= 0:
                    with self.lock:
                        self.pending.pop(cid, None)
                    self._cancel(cid)
                    raise BamlTimeoutError(f"timed out after {timeout_ms} ms", class_name=None)
                select.select([self.fd], [], [], min(left, 0.05))
                self.drain(None, block=True)
            r = waiter.result
        if isinstance(r, BaseException):
            raise r
        status, data = r
        if status:
            raise_status(status, data, fqn)
        return data

    async def call_async(self, fi, args, opts, fqn):
        fid = self.fids[fi]
        if fid < 0:
            self.unavailable(fi, fqn)
        if opts:
            _check_options(opts)
        if not self.may_wait[fi] and not (opts and opts.get("timeout_ms") is not None):
            # A function that never waits (`may_wait` false in describe)
            # finishes on the calling thread: run it inline instead of a
            # round trip through a library worker and the wake descriptor
            # (such code has no cancellation point anyway).
            return self.call_sync(fi, args, None, fqn)
        loop = asyncio.get_running_loop()
        if loop not in self.loops:
            self.attach(loop)
        fut = loop.create_future()
        cid = self._start(fid, args)
        r = self._register(cid, fut)
        if r is not None:
            fut.set_result(r)
        timer = None
        timeout_ms = opts.get("timeout_ms") if opts else None
        if timeout_ms is not None:
            _check_timeout(timeout_ms)
            timer = loop.call_later(timeout_ms / 1000, self._time_out, cid, fut, timeout_ms)
        try:
            status, data = await fut
        except asyncio.CancelledError:
            # Host cancellation (task.cancel, TaskGroup, asyncio.timeout):
            # ask the library to stop the call where it next waits. Its late
            # event finds the future done and is dropped.
            self._cancel(cid)
            raise
        finally:
            if timer is not None:
                timer.cancel()
        if status:
            raise_status(status, data, fqn)
        return data

    def _time_out(self, cid, fut, timeout_ms):
        if not fut.done():
            self._cancel(cid)
            fut.set_exception(BamlTimeoutError(f"timed out after {timeout_ms} ms"))

    def attach(self, loop):
        try:
            loop.add_reader(self.fd, self.drain, loop)
        except NotImplementedError:
            # A loop without readers (Windows' proactor): a thread waits on
            # the descriptor instead.
            threading.Thread(target=self._pump_thread, daemon=True).start()
        self.loops.add(loop)

    def _pump_thread(self):
        while True:
            select.select([self.fd], [], [])
            self.drain(None, block=True)

    def drain(self, loop, block=False):
        """Pops every queued event and hands each result to its waiter. Runs
        in a loop's reader callback (`loop` set) or in a sync waiter."""
        if not self.drain_lock.acquire(blocking=block):
            return
        try:
            self._drain(loop)
        except BaseException as e:  # noqa: BLE001 - a pump that stops must not strand its calls
            self.fail_all(repr(e))
            if loop is not None:
                try:
                    loop.remove_reader(self.fd)
                except Exception:
                    pass
        finally:
            self.drain_lock.release()

    def _drain(self, loop):
        ev, pev = self.ev, self.pev
        while True:
            buf = self.evbuf
            rc = self._next_event(pev, buf, len(buf))
            if rc == _EMPTY:
                return
            if rc == _TOO_SMALL:
                self.evbuf = ctypes.create_string_buffer(max(ev.len, 2 * len(buf)))
                continue
            if rc != _OK:
                self.fail_all(f"baml_lib_next_event returned {rc}")
                return
            if ev.kind != _EVENT_FINISHED:
                continue  # a kind this runtime does not know (partial results, later)
            r = (ev.status, buf[: ev.len])
            cid = ev.call
            with self.lock:
                target = self.pending.pop(cid, None)
                if target is None:
                    self.early[cid] = r
                    continue
            if type(target) is _Waiter:
                target.result = r
                target.event.set()
            elif target.get_loop() is loop:
                if not target.done():
                    target.set_result(r)
            else:
                try:
                    target.get_loop().call_soon_threadsafe(_set_result, target, r)
                except RuntimeError:
                    pass  # its loop is closed


_OPTIONS = frozenset(("trace", "cancel", "timeout_ms"))


def _check_options(opts):
    """`_baml` options: `timeout_ms` is honoured (the call is cancelled when
    it runs out); `trace` is accepted and ignored (tracing is not wired to the
    native library); a `cancel` token needs handles, which the library does
    not have yet."""
    unknown = opts.keys() - _OPTIONS
    if unknown:
        raise ValueError(f"unknown _baml option(s): {', '.join(sorted(unknown))}")
    if opts.get("cancel") is not None:
        _unavailable("`_baml={'cancel': ...}` (cancel tokens are handles)")


class _Cffi:
    """The hot `baml_lib_call_sync` through cffi (ABI mode, no compiler),
    used when cffi is installed: about 2x cheaper per call than ctypes
    (measured: 0.57 against 1.06 µs for the raw call). Everything else
    stays on ctypes."""

    def __init__(self, ffi, lib):
        self.ffi = ffi
        self.call = lib.baml_lib_call_sync
        self.take = lib.baml_lib_take
        self.slots = []

    def call_sync(self, st, fid, args, fqn):
        ffi = self.ffi
        try:
            out, res = self.slots.pop()
        except IndexError:
            out, res = ffi.new("uint8_t[]", _SLOT_CAP), ffi.new("baml_lib_result *")
        rc = self.call(0, fid, args, len(args), 0, out, _SLOT_CAP, res)
        status, n = res.status, res.len
        if rc == _OK:
            data = ffi.buffer(out, n)[:]
        elif rc == _TOO_SMALL:
            big = ffi.new("uint8_t[]", n)
            self.take(res.call, big, n, ffi.NULL)
            data = ffi.buffer(big, n)[:]
        else:
            self.slots.append((out, res))
            raise RuntimeError(f"baml_lib_call_sync failed ({rc})")
        self.slots.append((out, res))
        if status:
            raise_status(status, data, fqn)
        return data


def _load_cffi(path):
    if os.environ.get("BAML_NATIVE_NO_CFFI"):
        return None
    try:
        import cffi
    except ImportError:
        return None
    ffi = cffi.FFI()
    ffi.cdef(
        "typedef struct { uint64_t call; uint32_t status; uint32_t reserved; uint64_t len; } baml_lib_result;"
        "int32_t baml_lib_call_sync(uint32_t, uint64_t, const uint8_t *, size_t, uint64_t, uint8_t *, size_t,"
        " baml_lib_result *);"
        "int32_t baml_lib_take(uint64_t, uint8_t *, size_t, size_t *);"
    )
    return _Cffi(ffi, ffi.dlopen(path))


def _check_timeout(timeout_ms):
    if isinstance(timeout_ms, bool) or not isinstance(timeout_ms, int) or not 0 <= timeout_ms <= 2_147_483_647:
        raise ValueError("timeout_ms must be an integer in 0…2147483647 or None")


def raise_status(status, data, fqn):
    """Turns a finished call's status into the exception today's SDK raises."""
    if status == THREW:
        value, _ = d_any(data, 0)
        raise BamlError(value, class_name=_class_name(value))
    if status == PANICKED:
        value, _ = d_any(data, 0)
        raise BamlPanic(value, class_name=_class_name(value))
    if status == CANCELLED:
        raise BamlCancelledError("cancelled", class_name=None)
    if status == TIMED_OUT:
        raise BamlTimeoutError("timed out", class_name=None)
    if status == EXITED:
        sys.stdout.flush()
        sys.stderr.flush()
        code = _I64u(data, 0)[0]
        # As the default back end: a code that does not fit an i32 exits 1.
        os._exit(code if -(1 << 31) <= code < (1 << 31) else 1)
    if status == REFUSED:
        msg = bytes(data).decode(errors="replace")
        raise BamlRefusedError(f"{fqn}: {msg}", class_name=None)
    raise RuntimeError(f"{fqn}: unknown call status {status}")


def _class_name(value):
    if isinstance(value, NativeObject):
        return value.class_name
    qn = _state.class_qn.get(type(value)) if _state is not None else None
    return _state.fqn(qn) if qn else None


def bad_argument(fqn, err):
    """An argument the encoder could not write (wrong type, out of range)."""
    return TypeError(f"{fqn}: invalid argument: {err}")


# ----------------------------------------------------------------------------
# Loading
# ----------------------------------------------------------------------------

_state: typing.Optional[_State] = None
_state_sd_class: dict = {}
_state_sd_enum: dict = {}
_init_lock = threading.Lock()
_options = {"path": None, "workers": 0, "max_calls": 0}


def init(path=None, *, workers=0, max_calls=0):
    """Loads the program's library. Optional: the first call loads it with
    the defaults. `path` defaults to `$BAML_NATIVE_LIBRARY`, else
    `baml_program.<so|dylib|dll>` next to the generated package. `workers`
    (0: one per core) and `max_calls` (0: 16384) go to `baml_lib_init`."""
    with _init_lock:
        if _state is not None:
            raise RuntimeError(f"the BAML library is already loaded from {_state.path}")
        _options.update(path=path, workers=workers, max_calls=max_calls)
    return ensure()


def ensure():
    global _state
    if _state is not None:
        return _state
    with _init_lock:
        if _state is None:
            from . import _baml_codecs

            path = _options["path"] or os.environ.get("BAML_NATIVE_LIBRARY") or _default_library_path()
            _state = _State(path, _options["workers"], _options["max_calls"], _baml_codecs)
    return _state


def call_sync(fi, args, opts, fqn):
    return (_state or ensure()).call_sync(fi, args, opts, fqn)


def call_async(fi, args, opts, fqn):
    return (_state or ensure()).call_async(fi, args, opts, fqn)
