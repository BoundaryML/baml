
from typing import Any

from .proto import BamlType


class _TypeNamespace:
    __slots__ = ()

    def of(self, token: Any) -> BamlType:
        return BamlType._from_python(token)


Type = _TypeNamespace()

__all__ = ["Type"]
