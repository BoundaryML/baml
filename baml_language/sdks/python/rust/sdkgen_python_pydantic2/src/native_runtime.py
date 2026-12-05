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
import ctypes
import enum
import json
import os
import select
import struct
import sys
import threading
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


def define_function(fqn, mode="sync", *args, **kwargs):
    """The binding of a function the native library cannot run (an LLM
    function, a stream, a method, a handle type): calling it raises, with the
    generator's reason. An async binding is a coroutine function, so the
    error surfaces where it is awaited, as any other failure would."""

    def why():
        from . import _baml_codecs

        reason = _baml_codecs.WHY.get(fqn)
        if reason is None and not fqn.startswith("user."):
            reason = "the native library exports the project's own functions only"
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
    # `f[T]` for a free generic function; a method stays a plain function
    # (a class body keeps functions as methods, not other callables).
    if params and "." not in kwargs.get("binding_qualname", ""):
        return generic(unavailable, tuple(params))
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
_FORMAT = 5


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
    raise ValueError(f"unknown self-describing tag {tag}")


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


class _OpenFailed(OSError):
    """The library file could not be opened: nothing was loaded, so a later
    `init_native` with another path may try again."""


class _State:
    def __init__(self, path, workers, max_calls, codecs):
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

        cfg = _Config(ctypes.sizeof(_Config), workers, max_calls)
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
        self.pending = {}  # call id -> Future | _Waiter
        self.early = {}  # call id -> (status, bytes), finished before it was registered
        self.lock = threading.Lock()
        self.drain_lock = threading.Lock()
        self.ev = _Event()
        self.pev = ctypes.pointer(self.ev)
        self.evbuf = ctypes.create_string_buffer(4096)
        self.loops = weakref.WeakSet()
        self.abandoned = set()  # call ids whose waiter gave up

        self.codecs = codecs
        self.class_qn = {}  # host class -> describe name
        self.types = self.describe["types"]
        self.class_dec = {}  # type id -> typed decoder
        self.enum_vals = {}  # type id -> tuple of host enum members
        self.names = {}  # describe name -> host class / enum (lazy)
        self.host_names = None  # host class / enum -> describe name (lazy)
        self.type_by_name = {}  # describe name -> describe type
        self.bad = {}  # describe name of a class or enum -> what differs
        # An exported function's declared throws type, by function id: under
        # a union of two or more members a thrown value names its member
        # (tag 16).
        self.throws_by_fid = {f["id"]: f.get("throws") for f in self.describe["functions"]}
        self._bind(codecs)

    # -- binding the generated codecs to this build of the library -------------

    def _bind(self, c):
        """Binds the generated codecs to this build of the library. A class,
        enum or function whose shape differs from the SDK's (a library packed
        from another version of the program) is not used: the functions that
        reach it raise, with what differs; the rest of the library works."""
        global _state_sd_class, _state_sd_enum
        funcs = {f["name"]: f for f in self.describe["functions"]}
        by_name = {t["qualified_name"]: t for t in self.types}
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
        bad_results = {}
        for owner, shape in json.loads(c.SITES):
            if owner[0] == "r":
                f = funcs.get(owner[1])
                t = f["returns"] if f else None
            else:
                t = by_name.get(owner[1])
                t = t["fields"][owner[2]]["type"] if t and owner[2] < len(t.get("fields", ())) else None
            if t is None:
                continue
            try:
                self._walk(shape, t, c)
            except _Mismatch as e:
                if owner[0] == "r":
                    bad_results[owner[1]] = str(e)
                else:
                    self.bad.setdefault(owner[1], f"class {owner[1]} field {owner[2]}: {e}")
        self._close_bad(c)
        for i, ud in enumerate(c.UD):
            if ud is None:
                c.UD[i] = _no_layout(i)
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
            elif name in bad_results:
                why = f"its result: {bad_results[name]}"
            else:
                why = next((self.bad[q] for q in reach if q in self.bad), None)
            if why is not None:
                self.fids[i] = -1
                self.why[i] = _STALE + why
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

    def _walk(self, shape, t, c):
        """Follows a decoding shape next to its describe type, and builds the
        decoder of each union occurrence from the library's own layout."""
        if not shape:
            return
        k = shape[0]
        kind = t.get("kind")
        if k == "u":
            uid, nullable, keys, members = shape[1], shape[2], shape[3], shape[4]
            c.UD[uid] = self._union_decoder(t, nullable, keys, members, c.MEMBERS[uid], c)
            return
        expect = {"o": "optional", "l": "list", "m": "map", "t": "tuple"}[k]
        if kind != expect:
            raise _Mismatch(f"the library has {kind} where the SDK has {expect}")
        if k in ("o", "l"):
            self._walk(shape[1], t["of"], c)
        elif k == "m":
            self._walk(shape[1], t["key"], c)
            self._walk(shape[2], t["value"], c)
        else:
            if len(shape[1]) != len(t["items"]):
                raise _Mismatch("tuple sizes differ")
            for s, item in zip(shape[1], t["items"]):
                self._walk(s, item, c)

    def _union_decoder(self, t, nullable, keys, members, decs, c):
        """A decoder for a union occurrence, from the library's layout: unions
        cross flat (since format 3), so it is one presence byte when the union
        admits null, then one member index into the flat member list
        `describe` gives. Each member's bytes go to the generated decoder of
        the SDK member with the same key, whatever the order."""
        opt = t.get("kind") == "optional"
        if opt != bool(nullable):
            raise _Mismatch(
                f"the library's union {'admits' if opt else 'does not admit'} null "
                f"and the SDK's {'does' if nullable else 'does not'}"
            )
        u = t["of"] if opt else t
        if u.get("kind") != "union":
            raise _Mismatch(f"the library has {u.get('kind')} where the SDK has a union")
        subs = []
        for m in u["members"]:
            key = self.ckey(m)
            try:
                g = keys.index(key)
            except ValueError:
                raise _Mismatch(f"the library's union member {key} is not one of the SDK's {keys}") from None
            self._walk(members[g], m, c)
            subs.append(decs[g])

        def union(b, p):
            return subs[_U32u(b, p)[0]](b, p + 4)

        if not opt:
            return union

        def optional(b, p):
            if b[p]:
                return union(b, p + 1)
            return None, p + 1

        return optional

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
            self.encode_instance(self.types[t["id"]], v, w)
        elif k == "enum":
            vt = self.types[t["id"]]
            name = v.name if isinstance(v, enum.Enum) else v
            try:
                w += _U32p(vt.get("variants", []).index(name))
            except ValueError:
                raise ArgError(f"{v!r} is not a variant of {vt['qualified_name']}") from None
        elif k in ("union", "unknown", "interface"):
            e_any(v, w)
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
        later call at once, instead of letting them hang."""
        self.broken = why
        with self.lock:
            pending, self.pending = self.pending, {}
        for target in pending.values():
            err = RuntimeError(f"the BAML library cannot be used: {why}")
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
        if self.broken:
            raise RuntimeError(f"the BAML library cannot be used: {self.broken}")
        fid = self.fids[fi]
        if fid < 0:
            self.unavailable(fi, fqn)
        if opts is not None:
            _check_options(opts)
            if opts.get("timeout_ms") is not None:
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
            rc2 = self._take(res.call, big, n, None)
            if rc2 != _OK:
                self.slots.append(slot)
                raise RuntimeError(f"baml_lib_take failed ({rc2})")
            data = big.raw
        else:
            self.slots.append(slot)
            raise RuntimeError(f"baml_lib_call_sync failed ({rc})")
        self.slots.append(slot)
        if status:
            raise_status(status, data, fqn, fid=fid)
        return data

    def _start(self, fid, args, target):
        """Starts an async call and registers who waits for it. The library
        may queue the result, and another thread may read it, before the id
        is known here: those results wait in `early`."""
        if self.broken:
            raise RuntimeError(f"the BAML library cannot be used: {self.broken}")
        cid = self._call(0, fid, args, len(args), 0)
        if cid == 0:
            raise RuntimeError("the BAML library is not initialized")
        with self.lock:
            r = self.early.pop(cid, None)
            if r is None:
                self.pending[cid] = target
        return cid, r

    def _abandon(self, cid):
        """Forgets a call whose waiter gave up (a timeout, a cancellation):
        its late result is dropped when it arrives, not kept."""
        with self.lock:
            waiting = self.pending.pop(cid, None) is not None
            early = self.early.pop(cid, None) is not None
            # Remember the id only while its result can still arrive: one the
            # pump already delivered (to a waiter that was then cancelled)
            # never comes back, and would stay in the set forever.
            if waiting and not early:
                self.abandoned.add(cid)
        self._cancel(cid)

    def _call_sync_timeout(self, fid, args, timeout_ms, fqn):
        # The timeout ends the wait, not the work: code that only computes
        # keeps running on a library worker until it ends (cancellation stops
        # a call where it next waits).
        _check_timeout(timeout_ms)
        waiter = _Waiter()
        cid, r = self._start(fid, args, waiter)
        if r is None:
            import time

            deadline = time.monotonic() + timeout_ms / 1000
            while not waiter.event.is_set():
                left = deadline - time.monotonic()
                if left <= 0:
                    self._abandon(cid)
                    msg = f"{fqn}: timed out after {timeout_ms} ms"
                    raise BamlTimeoutError(self.cancelled_value(msg), class_name=_CANCELLED)
                select.select([self.fd], [], [], min(left, 0.05))
                self.drain(None, block=True)
            r = waiter.result
        if isinstance(r, BaseException):
            raise r
        status, data = r
        if status:
            raise_status(status, data, fqn, fid=fid)
        return data

    async def call_async(self, fi, args, opts, fqn):
        """Every async call runs on a library worker and its result comes
        through the event pump, so the event loop never runs BAML code."""
        if self.broken:
            raise RuntimeError(f"the BAML library cannot be used: {self.broken}")
        fid = self.fids[fi]
        if fid < 0:
            self.unavailable(fi, fqn)
        timeout_ms = None
        if opts is not None:
            _check_options(opts)
            timeout_ms = opts.get("timeout_ms")
            if timeout_ms is not None:
                _check_timeout(timeout_ms)
        loop = asyncio.get_running_loop()
        if loop not in self.loops:
            self.attach(loop)
        fut = loop.create_future()
        cid, r = self._start(fid, args, fut)
        if r is not None:
            fut.set_result(r)
        timer = None
        if timeout_ms is not None:
            timer = loop.call_later(timeout_ms / 1000, self._time_out, cid, fut, timeout_ms, fqn)
        try:
            status, data = await fut
        except asyncio.CancelledError:
            # Host cancellation (task.cancel, TaskGroup, asyncio.timeout) or
            # `timeout_ms`: ask the library to stop the call where it next
            # waits, and drop its late result.
            self._abandon(cid)
            raise
        finally:
            if timer is not None:
                timer.cancel()
        if status:
            raise_status(status, data, fqn, asynchronous=True, fid=fid)
        return data

    def _time_out(self, cid, fut, timeout_ms, fqn):
        # As today's SDK: an async call that runs out of time raises
        # `asyncio.CancelledError` whose `reason` is the cancellation.
        if not fut.done():
            reason = BamlTimeoutError(self.cancelled_value(f"{fqn}: timed out after {timeout_ms} ms"), class_name=_CANCELLED)
            err = asyncio.CancelledError(str(reason))
            err.reason = reason
            fut.set_exception(err)

    def attach(self, loop):
        try:
            loop.add_reader(self.fd, self.drain, loop)
        except NotImplementedError:
            # A loop without readers (Windows' proactor): a thread waits on
            # the descriptor instead.
            threading.Thread(target=self._pump_thread, daemon=True).start()
        self.loops.add(loop)

    def _pump_thread(self):
        while not self.broken:
            select.select([self.fd], [], [], 1.0)
            self.drain(None, block=True)

    def drain(self, loop, block=False):
        """Pops every queued event and hands each result to its waiter. Runs
        in a loop's reader callback (`loop` set) or in a sync waiter."""
        if not self.drain_lock.acquire(blocking=block):
            return
        try:
            self._drain(loop)
        except Exception as e:  # noqa: BLE001 - a pump that stops must not strand its calls
            self.fail_all(f"the event pump stopped: {e!r}")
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
                if len(buf) > 65536:
                    self.evbuf = ctypes.create_string_buffer(4096)
                return
            if rc == _TOO_SMALL:
                self.evbuf = ctypes.create_string_buffer(max(ev.len, 2 * len(buf)))
                continue
            if rc != _OK:
                self.fail_all(f"the event pump stopped: baml_lib_next_event returned {rc}")
                return
            if ev.kind != _EVENT_FINISHED:
                continue  # a kind this runtime does not know (partial results, later)
            cid = ev.call
            with self.lock:
                target = self.pending.pop(cid, None)
                if target is None:
                    if cid in self.abandoned:
                        self.abandoned.discard(cid)
                    else:
                        self.early[cid] = (ev.status, buf[: ev.len])
                    continue
            r = (ev.status, buf[: ev.len])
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


class _Mismatch(Exception):
    """A shape of the library that differs from the SDK's."""


def _no_layout(uid):
    def dec(b, p):
        raise RuntimeError(f"union occurrence {uid}: the library does not describe its layout")

    return dec


_STALE = "the library was built from another version of the program (regenerate the SDK or repack the library): "
_CANCELLED = "baml.panics.Cancelled"
_OPTIONS = frozenset(("trace", "cancel", "timeout_ms"))


def _check_options(opts):
    """`_baml` options, checked as today's SDK checks them. `timeout_ms` ends
    the wait, not the work: when it runs out the call raises, and the
    library is asked to cancel it, which stops it where it next waits (code
    that only computes keeps running on a library worker until it ends).
    `trace` is accepted and ignored (tracing is not wired to the native
    library). A `cancel` token needs handles, which the library does not
    have yet."""
    if not isinstance(opts, dict):
        raise TypeError("_baml must be a dictionary or None")
    unknown = opts.keys() - _OPTIONS
    if unknown:
        raise TypeError(f"unknown _baml controls: {sorted(unknown, key=str)!r}")
    trace = opts.get("trace")
    if trace is not None and not hasattr(trace, "model_fields"):
        raise TypeError("_baml['trace'] must be trace.Options, trace.ReservedSpan or None")
    if opts.get("cancel") is not None:
        _unavailable("`_baml={'cancel': ...}` (cancel tokens are handles)")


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
    user code (a property, a nested BAML call) passes through unchanged."""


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
            rc2 = self.take(res.call, big, n, ffi.NULL)
            if rc2 != _OK:
                self.slots.append((out, res))
                raise RuntimeError(f"baml_lib_take failed ({rc2})")
            data = ffi.buffer(big, n)[:]
        else:
            self.slots.append((out, res))
            raise RuntimeError(f"baml_lib_call_sync failed ({rc})")
        self.slots.append((out, res))
        if status:
            raise_status(status, data, fqn, fid=fid)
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
        "typedef struct { uint64_t call; uint32_t status; uint32_t kind; uint64_t len; uint64_t reply;"
        " uint64_t host_fn; } baml_lib_result;"
        "int32_t baml_lib_call_sync(uint32_t, uint64_t, const uint8_t *, size_t, uint64_t, uint8_t *, size_t,"
        " baml_lib_result *);"
        "int32_t baml_lib_take(uint64_t, uint8_t *, size_t, size_t *);"
    )
    return _Cffi(ffi, ffi.dlopen(path))


def _check_timeout(timeout_ms):
    if isinstance(timeout_ms, bool) or not isinstance(timeout_ms, int) or not 0 <= timeout_ms <= 2_147_483_647:
        raise ValueError("timeout_ms must be an integer in 0…2147483647 or None")


def raise_status(status, data, fqn, asynchronous=False, fid=None):
    """Turns a finished call's status into the exception today's SDK raises.
    A thrown value is read against the function's declared throws type
    (`fid`), so a union member it names (tag 16) is read."""
    if status == THREW:
        t = _state.throws_by_fid.get(fid) if _state is not None and fid is not None else None
        value, _ = _state.decode_at(t, data, 0) if t is not None else d_any(data, 0)
        raise BamlError(value, class_name=_class_name(value))
    if status == PANICKED:
        value, _ = d_any(data, 0)
        raise BamlPanic(value, class_name=_class_name(value))
    if status in (CANCELLED, TIMED_OUT):
        cls = BamlCancelledError if status == CANCELLED else BamlTimeoutError
        what = "cancelled" if status == CANCELLED else "timed out"
        value = _state.cancelled_value(f"{fqn}: {what}") if _state else what
        reason = cls(value, class_name=_CANCELLED)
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


def _class_name(value):
    if isinstance(value, NativeObject):
        return value.class_name
    if _state is None:
        return None
    # A class decoded by type, or an enum value (thrown enums name their enum).
    qn = _state.class_qn.get(type(value)) or _state.name_of_host(type(value))
    return _state.fqn(qn) if qn else None


def bad_argument(fqn, err):
    """An argument the encoder could not write (wrong type, out of range)."""
    return TypeError(f"{fqn}: invalid argument: {err}")


# ----------------------------------------------------------------------------
# Loading
# ----------------------------------------------------------------------------

_state: typing.Optional[_State] = None
_load_error: typing.Optional[BaseException] = None
_state_sd_class: dict = {}
_state_sd_enum: dict = {}
_init_lock = threading.Lock()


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


def init(path=None, *, workers=0, max_calls=0):
    """Loads the program's library. Optional: the first call loads it with
    the defaults. `path` defaults to `$BAML_NATIVE_LIBRARY`, else
    `baml_program.<so|dylib|dll>` next to the generated package. `workers`
    (0: one per core) and `max_calls` (0: 16384) go to `baml_lib_init`."""
    with _init_lock:
        if _state is not None:
            raise RuntimeError(f"the BAML library is already loaded from {_state.path}")
        return _load(path, workers, max_calls)


def _load(path, workers, max_calls):
    """Under `_init_lock`."""
    global _state, _load_error
    if _load_error is not None:
        raise RuntimeError(f"the BAML library failed to load earlier: {_load_error}") from _load_error
    from . import _baml_codecs

    path = path or os.environ.get("BAML_NATIVE_LIBRARY") or _default_library_path()
    try:
        _state = _State(path, workers, max_calls, _baml_codecs)
    except _OpenFailed:
        raise
    except BaseException as e:
        # Anything after the open is repeated as the cause of later calls.
        _load_error = e
        raise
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
    st = ensure()
    if st.fids[fi] < 0:
        st.unavailable(fi, fqn)


def call_sync(fi, args, opts, fqn):
    return (_state or ensure()).call_sync(fi, args, opts, fqn)


def call_async(fi, args, opts, fqn):
    return (_state or ensure()).call_async(fi, args, opts, fqn)
