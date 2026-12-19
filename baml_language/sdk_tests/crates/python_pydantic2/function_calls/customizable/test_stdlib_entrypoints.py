from __future__ import annotations

from pathlib import Path

from baml_sdk.baml.fs import exists_sync
from baml_sdk.baml.sys import argv_sync


def _generated_sdk_file(rel_path: str) -> str | None:
    path = Path.cwd() / "baml_sdk" / rel_path
    if not path.exists():
        return None
    return path.read_text(encoding="utf-8")


def test_stdlib_entrypoints_native_argv_callable_as_entry_point():
    assert isinstance(argv_sync(), list)


def test_stdlib_entrypoints_sysop_fs_exists_callable_as_entry_point():
    assert exists_sync(".") is True


def test_stdlib_entrypoints_compiler_intrinsics_are_not_emitted_as_entry_points():
    forbidden = [
        ("vendor/log/__init__.py", '"log.info"'),
        ("vendor/log/__init__.py", '"log.debug"'),
        ("vendor/log/__init__.py", '"log.warn"'),
        ("vendor/log/__init__.py", '"log.error"'),
        ("vendor/log/__init__.pyi", "def info("),
        ("vendor/log/__init__.pyi", "def debug("),
        ("vendor/log/__init__.pyi", "def warn("),
        ("vendor/log/__init__.pyi", "def error("),
        ("baml/events/__init__.py", '"baml.events.send"'),
        ("baml/events/__init__.pyi", "def send("),
    ]

    for rel_path, snippet in forbidden:
        contents = _generated_sdk_file(rel_path)
        assert contents is None or snippet not in contents
