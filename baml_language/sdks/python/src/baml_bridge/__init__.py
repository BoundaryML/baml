import atexit
import asyncio
import functools
import os
import signal
import sys
import traceback
from typing import Any, Callable, Dict, List, Literal, Optional, Sequence

from typing_extensions import Sentinel

from .baml_py import (
    BamlPyHandle,
    BamlRuntime,
    FunctionResult,
    cancel_function_call,
    get_runtime as _rust_get_runtime,
    get_bridge_runtime_version as get_bridge_runtime_version,
    get_toolchain_version as get_toolchain_version,
    get_version,
    new_function_call,
    register_unhandled_spawn_error_callback,
    shutdown_runtime,
)
from .errors import (
    BamlCancelledError,
    BamlError,
    BamlPanic,
    attach_baml_traceback,
    make_sdk_panic,
)
from ._stream import BamlStream
from ._function_spec import BamlFunctionSpec
from ._runtime_value import BamlOpaque, BamlRuntimeValue
from .proto import (
    BamlType,
    decode_call_result,
    encode_call_args,
    python_type_to_wire_ty,
    receiver_type_args,
)
from .typemap import (
    BamlClassInstance,
    BamlTypeMap,
    set_type_map,
    get_type_map,
)


atexit.register(shutdown_runtime)


UnhandledSpawnErrorHandler = Callable[[BaseException, bool], None]
"""What `set_unhandled_spawn_error_handler` takes: `(error, cancelled)`.

`error` is the exception a call would have raised for the same failure (a
`BamlError`, a `BamlPanic`, or the exception a host callback raised), with the
BAML frames in its traceback. `cancelled` is true when the task was cancelled:
its cancellation fired before it failed (the error is then often one of its
cleanup), or `cancel()` was called on it at any time, also after it failed."""


def default_unhandled_spawn_error_handler(error: BaseException, cancelled: bool) -> None:
    traceback.print_exception(error)
    if not cancelled:
        sys.stderr.flush()
        if os.name == "nt":
            os.kill(os.getpid(), signal.SIGTERM)
        else:
            os._exit(1)


_unhandled_spawn_error_handler: UnhandledSpawnErrorHandler = default_unhandled_spawn_error_handler


def set_unhandled_spawn_error_handler(
    handler: Optional[UnhandledSpawnErrorHandler],
) -> UnhandledSpawnErrorHandler:
    global _unhandled_spawn_error_handler
    previous = _unhandled_spawn_error_handler
    _unhandled_spawn_error_handler = (
        default_unhandled_spawn_error_handler if handler is None else handler
    )
    return previous


def _handle_unhandled_spawn_error(error_bytes: bytes, cancelled: bool) -> None:
    try:
        decode_call_result(error_bytes)
    except BaseException as error:
        try:
            _unhandled_spawn_error_handler(error, cancelled)
        except BaseException:
            traceback.print_exception(error)
            raise


register_unhandled_spawn_error_callback(_handle_unhandled_spawn_error)

__version__ = "0.28.0"


def get_runtime() -> BamlRuntime:
    return _rust_get_runtime()


_CANCELLED_PANIC_CLASS = "baml.panics.Cancelled"


def _decode_call_result_async(result_bytes: bytes) -> Any:
    try:
        return decode_call_result(result_bytes)
    except (BamlError, BamlPanic) as exc:
        if getattr(exc, "class_name", None) != _CANCELLED_PANIC_CLASS:
            raise
        reason = BamlCancelledError(
            exc.value,
            baml_trace=exc.baml_trace,
            class_name=getattr(exc, "class_name", None),
        )
        cancelled = asyncio.CancelledError(str(reason))
        cancelled.reason = reason  # type: ignore[attr-defined]
        raise attach_baml_traceback(cancelled) from exc


def call_function_sync(rt, function_name, kwargs, *, _baml=None):
    call_id = new_function_call()
    args_proto = encode_call_args(kwargs, call_id, function_name=function_name, _baml=_baml)
    result_bytes = rt.call_function_sync(args_proto, args_proto.kwargs, args_proto.cancel)
    return FunctionResult(decode_call_result(result_bytes))


async def call_function(rt, function_name, kwargs, *, _baml=None):
    call_id = new_function_call()
    args_proto = encode_call_args(kwargs, call_id, function_name=function_name, _baml=_baml)
    try:
        result_bytes = await rt.call_function(args_proto, args_proto.kwargs, args_proto.cancel)
    except asyncio.CancelledError:
        cancel_function_call(call_id)
        raise
    return FunctionResult(_decode_call_result_async(result_bytes))


def _media_from_file(class_fqn, file, mime_type):
    encoded = encode_call_args(
        {"file": file, "mime_type": mime_type},
        new_function_call(),
        function_name=f"{class_fqn}.from_file",
    )
    return decode_call_result(
        get_runtime().call_function_sync(encoded, encoded.kwargs, encoded.cancel)
    )


Mode = Literal["sync", "async"]


UNSET = Sentinel("UNSET")


def _build_kwargs(
    args: Sequence[Any],
    kwargs: Dict[str, Any],
    required_param_names: List[str],
    optional_param_names: List[str],
    param_aliases: Optional[Dict[str, str]] = None,
) -> Dict[str, Any]:
    positional_limit = len(required_param_names)
    if len(args) > positional_limit:
        raise TypeError(
            f"got {len(args)} positional arguments but only "
            f"{positional_limit} positional parameter names "
            f"({required_param_names!r})"
        )
    aliases = param_aliases or {}
    built: Dict[str, Any] = {}
    for name, value in zip(required_param_names, args):
        built[aliases.get(name, name)] = value
    for k, v in kwargs.items():
        if v is UNSET:
            continue
        wire_name = aliases.get(k, k)
        if wire_name in built:
            raise TypeError(f"multiple values for argument {k!r}")
        built[wire_name] = v
    return built


def _resolve_types_kwarg(types_kwarg: Any, type_params: List[str]) -> List[Any]:
    if not type_params:
        if types_kwarg is not None:
            raise TypeError(
                "_types= is not accepted here: this function/method declares no "
                "generic type parameters of its own"
            )
        return []
    example = f"{{{type_params[0]!r}: int}}"
    if types_kwarg is None:
        return [None for _ in type_params]
    if not isinstance(types_kwarg, dict):
        raise TypeError(
            f"_types= must be a dict mapping type-parameter names to types "
            f"(e.g. _types={example}); got {type(types_kwarg).__name__}. The "
            f"single-type and positional tuple/list forms are no longer accepted."
        )
    extra = [k for k in types_kwarg if k not in type_params]
    if extra:
        raise TypeError(
            f"_types= has unknown type parameter(s) {extra!r}; expected exactly "
            f"{type_params!r}."
        )
    return [types_kwarg.get(name) for name in type_params]


def _build_type_args(
    merged: Dict[str, Any],
    types_kwarg: Any,
    type_params: List[str],
    class_type_params: List[str],
) -> List[Any]:
    wire: List[Any] = []
    class_args = receiver_type_args(merged.get("self")) if class_type_params else []
    if class_args:
        for i, name in enumerate(class_type_params):
            arg = class_args[i] if i < len(class_args) else None
            wire.append(
                (
                    name,
                    arg if isinstance(arg, BamlType) else python_type_to_wire_ty(arg),
                )
            )

    resolved = _resolve_types_kwarg(types_kwarg, type_params)
    bound = [(name, r) for name, r in zip(type_params, resolved) if r is not None]
    if bound:
        if class_type_params and not class_args:
            raise TypeError(
                "_types= on a generic method requires a receiver that carries "
                "its class type args (a reference, or a parameterized Pydantic "
                "instance)"
            )
        wire.extend(
            (name, r if isinstance(r, BamlType) else python_type_to_wire_ty(r))
            for name, r in bound
        )
    return wire


class _GenericCallable(staticmethod):

    def __new__(cls, call: Callable[..., Any], type_param_names: List[str]):
        return super().__new__(cls, call)

    def __init__(self, call: Callable[..., Any], type_param_names: List[str]) -> None:
        super().__init__(call)
        self._type_param_names = type_param_names
        for attr in functools.WRAPPER_ASSIGNMENTS:
            if hasattr(call, attr):
                setattr(self, attr, getattr(call, attr))

    def __call__(self, *args: Any, **kwargs: Any) -> Any:
        return self.__func__(*args, **kwargs)

    def __getitem__(self, key: Any) -> Callable[..., Any]:
        types = key if isinstance(key, tuple) else (key,)
        if len(types) != len(self._type_param_names):
            raise TypeError(
                f"expected {len(self._type_param_names)} type argument(s) for "
                f"{self._type_param_names!r}, got {len(types)}"
            )
        bound = dict(zip(self._type_param_names, types))
        return functools.partial(self.__func__, _types=bound)

    def __get__(self, obj: Any, objtype: Any = None) -> "_GenericCallable":
        if obj is None:
            return self
        bound = _GenericCallable(
            functools.partial(self.__func__, obj), self._type_param_names
        )
        for attr in ("__name__", "__qualname__", "__module__", "__doc__"):
            setattr(bound, attr, getattr(self, attr))
        return bound


def _maybe_generic_callable(
    call: Callable[..., Any], own_type_params: List[str]
) -> Callable[..., Any]:
    if own_type_params:
        return _GenericCallable(call, own_type_params)
    return call


def define_function(
    baml_fqn: str,
    mode: Mode,
    required_param_names: List[str],
    optional_param_names: Optional[List[str]] = None,
    *,
    type_params: Optional[List[str]] = None,
    class_type_params: Optional[List[str]] = None,
    param_aliases: Optional[Dict[str, str]] = None,
    binding_name: Optional[str] = None,
    binding_qualname: Optional[str] = None,
    binding_module: Optional[str] = None,
) -> Callable[..., Any]:
    required_names = list(required_param_names)
    optional_names = list(optional_param_names or [])
    type_param_names = list(type_params or [])
    class_type_param_names = list(class_type_params or [])
    host_to_wire_param_names = dict(param_aliases or {})
    is_generic = bool(type_param_names or class_type_param_names)

    def _set_binding_metadata(call: Callable[..., Any]) -> None:
        if binding_name is not None:
            call.__name__ = binding_name
        if binding_qualname is not None:
            call.__qualname__ = binding_qualname
        if binding_module is not None:
            call.__module__ = binding_module

    if mode == "sync":

        def _sync(*args: Any, **kwargs: Any) -> Any:
            options = kwargs.pop("_baml", None)
            types_kwarg = kwargs.pop("_types", None)
            merged = _build_kwargs(
                args,
                kwargs,
                required_names,
                optional_names,
                host_to_wire_param_names,
            )
            call_kwargs = merged
            type_args = (
                _build_type_args(
                    call_kwargs,
                    types_kwarg,
                    type_param_names,
                    class_type_param_names,
                )
                if is_generic
                else None
            )
            rt = get_runtime()
            call_id = new_function_call()
            args_proto = encode_call_args(
                call_kwargs,
                call_id,
                type_args,
                function_name=baml_fqn,
                _baml=options,
            )
            if baml_fqn.endswith("@stream"):
                from ._stream import _decode_stream_result
                return _decode_stream_result(
                    rt.call_function_sync(
                        args_proto, args_proto.kwargs, args_proto.cancel, stream=True
                    )
                )
            result_bytes = rt.call_function_sync(args_proto, args_proto.kwargs, args_proto.cancel)
            return decode_call_result(result_bytes)

        _set_binding_metadata(_sync)
        return _maybe_generic_callable(_sync, type_param_names)
    elif mode == "async":

        async def _async(*args: Any, **kwargs: Any) -> Any:
            options = kwargs.pop("_baml", None)
            types_kwarg = kwargs.pop("_types", None)
            merged = _build_kwargs(
                args,
                kwargs,
                required_names,
                optional_names,
                host_to_wire_param_names,
            )
            call_kwargs = merged
            type_args = (
                _build_type_args(
                    call_kwargs,
                    types_kwarg,
                    type_param_names,
                    class_type_param_names,
                )
                if is_generic
                else None
            )
            rt = get_runtime()
            call_id = new_function_call()
            args_proto = encode_call_args(
                call_kwargs,
                call_id,
                type_args,
                function_name=baml_fqn,
                _baml=options,
            )
            try:
                result_bytes = await rt.call_function(
                    args_proto,
                    args_proto.kwargs,
                    args_proto.cancel,
                    stream=baml_fqn.endswith("@stream"),
                )
            except asyncio.CancelledError:
                cancel_function_call(call_id)
                raise
            if baml_fqn.endswith("@stream"):
                from ._stream import _decode_stream_result
                return _decode_stream_result(result_bytes, asynchronous=True)
            return _decode_call_result_async(result_bytes)

        _set_binding_metadata(_async)
        return _maybe_generic_callable(_async, type_param_names)
    else:
        raise ValueError(f"mode must be 'sync' or 'async', got {mode!r}")


__all__ = [
    "BamlPyHandle",
    "BamlRuntime",
    "BamlType",
    "BamlStream",
    "BamlFunctionSpec",
    "BamlRuntimeValue",
    "BamlOpaque",
    "FunctionResult",
    "UNSET",
    "BamlCancelledError",
    "BamlError",
    "BamlPanic",
    "make_sdk_panic",
    "shutdown_runtime",
    "UnhandledSpawnErrorHandler",
    "default_unhandled_spawn_error_handler",
    "set_unhandled_spawn_error_handler",
    "get_runtime",
    "get_version",
    "new_function_call",
    "cancel_function_call",
    "encode_call_args",
    "decode_call_result",
    "call_function",
    "call_function_sync",
    "define_function",
    "BamlClassInstance",
    "BamlTypeMap",
    "set_type_map",
    "get_type_map",
]
