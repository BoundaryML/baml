from __future__ import annotations

import re
import sys
import types
from typing import Any, List, Optional, TypeVar

_TRACE_LINE = re.compile(r'File "(?P<file>.*)", line (?P<line>\d+), in (?P<func>.*)')

_E = TypeVar("_E", bound=BaseException)


def _capture_frame(filename: str, lineno: int, func: str) -> Optional[types.FrameType]:
    lineno = max(int(lineno), 1)
    src = ("\n" * (lineno - 1)) + "def __baml(): raise ValueError()\n"
    code = compile(src, filename, "exec")
    ns: dict = {}
    exec(code, ns)  # noqa: S102 — throwaway frame factory, not user input
    fn = ns["__baml"]
    try:
        fn.__code__ = fn.__code__.replace(co_name=func)
    except (ValueError, TypeError):
        pass
    try:
        fn()
    except ValueError:
        tb = sys.exc_info()[2]
        if tb is not None and tb.tb_next is not None:
            return tb.tb_next.tb_frame
    return None


def _synthesize_traceback(lines: List[str]) -> Optional[types.TracebackType]:
    tb_next: Optional[types.TracebackType] = None
    for line in reversed(lines):
        m = _TRACE_LINE.match(line.strip())
        if m is None:
            continue
        frame = _capture_frame(m.group("file"), int(m.group("line")), m.group("func"))
        if frame is None:
            continue
        tb_next = types.TracebackType(
            tb_next, frame, frame.f_lasti, max(int(m.group("line")), 1)
        )
    return tb_next


def attach_baml_traceback(exc: _E) -> _E:
    trace = getattr(exc, "baml_trace", None)
    if not trace:
        trace = getattr(getattr(exc, "reason", None), "baml_trace", None)
    if not trace:
        return exc
    try:
        synth = _synthesize_traceback(trace)
    except Exception:
        synth = None
    if synth is None:
        return exc
    return exc.with_traceback(synth)


def _format_message(class_name: Optional[str], value: Any) -> str:
    name = class_name or type(value).__name__
    return f"{name}: {value!r}"


class BamlError(Exception):

    def __init__(
        self,
        value: Any,
        baml_trace: Optional[List[str]] = None,
        class_name: Optional[str] = None,
    ) -> None:
        self._value = value
        self._baml_trace: List[str] = list(baml_trace) if baml_trace else []
        self._class_name = class_name
        super().__init__(_format_message(class_name, value))

    @property
    def value(self) -> Any:
        return self._value

    @property
    def baml_trace(self) -> List[str]:
        return self._baml_trace

    @property
    def class_name(self) -> Optional[str]:
        return self._class_name


class BamlPanic(BaseException):

    def __init__(
        self,
        value: Any,
        baml_trace: Optional[List[str]] = None,
        class_name: Optional[str] = None,
    ) -> None:
        self._value = value
        self._baml_trace: List[str] = list(baml_trace) if baml_trace else []
        self._class_name = class_name
        super().__init__(_format_message(class_name, value))

    @property
    def value(self) -> Any:
        return self._value

    @property
    def baml_trace(self) -> List[str]:
        return self._baml_trace

    @property
    def class_name(self) -> Optional[str]:
        return self._class_name


class BamlCancelledError(BamlPanic):
    pass


def make_sdk_panic(message: str) -> BamlPanic:
    from .typemap import BamlClassInstance, get_type_map

    value: Any
    try:
        value = get_type_map().get_class("baml.panics.SdkPanic")(message=message)
    except Exception:
        value = BamlClassInstance("baml.panics.SdkPanic", {"message": message})
    return BamlPanic(value, class_name="baml.panics.SdkPanic")


__all__ = [
    "BamlError",
    "BamlCancelledError",
    "BamlPanic",
    "make_sdk_panic",
]
