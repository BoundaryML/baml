#!/usr/bin/env python3
"""Generate the libraries a Mach-O link of a pure-BAML program needs off a Mac.

A macOS executable takes no code from the system at link time. The linker only
has to know which system library provides each imported symbol, so that `dyld`
can bind it when the program starts. A `.tbd` file is that list as text.

`stage` writes one `.tbd` per system library, laid out like an SDK so that
`-syslibroot <out_dir> -lSystem -framework Security` finds them. It reads which
symbols our own archives import, and takes the library of each from
`macos_symbols.txt` beside this file. No file from Apple's SDK is read.

Subcommands:

  stage  --target T --lib-dir DIR --out DIR   write the stubs
  verify                                      on a Mac, check that each symbol
                                              in macos_symbols.txt is exported
                                              by the library it is listed under
"""

from __future__ import annotations

import argparse
import struct
import sys
from collections.abc import Iterator
from pathlib import Path
from typing import NamedTuple

SYMBOLS_FILE = Path(__file__).resolve().with_name("macos_symbols.txt")


class Library(NamedTuple):
    # Where `dyld` loads the library from.
    install_name: str
    # Where the linker looks for the stub, under `-syslibroot`.
    stub: str
    # `dyld` refuses a library older than this. As recorded in the load
    # commands of the macOS `baml-cli` we release.
    compatibility_version: str


LIBRARIES: dict[str, Library] = {
    "System": Library("/usr/lib/libSystem.B.dylib", "usr/lib/libSystem.tbd", "1"),
    "CoreFoundation": Library(
        "/System/Library/Frameworks/CoreFoundation.framework/Versions/A/CoreFoundation",
        "System/Library/Frameworks/CoreFoundation.framework/CoreFoundation.tbd",
        "150",
    ),
    "Security": Library(
        "/System/Library/Frameworks/Security.framework/Versions/A/Security",
        "System/Library/Frameworks/Security.framework/Security.tbd",
        "1",
    ),
}

ARCHS = {
    "aarch64-apple-darwin": ("arm64", 0x0100000C),
    "x86_64-apple-darwin": ("x86_64", 0x01000007),
}

# The compiler writes these into every BAML program, beside the archives.
PROGRAM_SYMBOL_PREFIXES = ("___baml_class_", "___baml_enum_")

# The compiler also writes these, and the archive for shared libraries
# (`libbex2_boundary.a`) reads them.
PROGRAM_SYMBOLS = {
    "_baml_boundary_manifest",
    "_baml_boundary_manifest_len",
    "_baml_export_table",
    "_baml_global_count",
    "_baml_program_init",
    "_baml_stack_maps",
    "_baml_unwind_table",
}

# The linker defines `___dso_handle`.
LINKER_SYMBOLS = {"___dso_handle"}

# What the object of a BAML program may import when no archive does: the
# routines Cranelift calls for operations without an instruction.
PROGRAM_IMPORTS = {
    "_ceil",
    "_ceilf",
    "_floor",
    "_floorf",
    "_fma",
    "_fmaf",
    "_memcmp",
    "_memcpy",
    "_memmove",
    "_memset",
    "_nearbyint",
    "_nearbyintf",
    "_trunc",
    "_truncf",
}

# What the linker itself imports, to bind functions on their first call.
LINKER_IMPORTS = {"dyld_stub_binder"}

AR_MAGIC = b"!<arch>\n"
MH_MAGIC_64 = 0xFEEDFACF
LC_SYMTAB = 0x2
N_STAB = 0xE0
N_TYPE = 0x0E
N_EXT = 0x01
N_UNDF = 0x0


def fail(message: str) -> None:
    raise SystemExit(f"error: {message}")


def archive_members(path: Path) -> Iterator[tuple[str, memoryview]]:
    data = path.read_bytes()
    if data[:8] != AR_MAGIC:
        fail(f"{path} is not a static archive")
    view = memoryview(data)
    offset = 8
    while offset + 60 <= len(data):
        header = data[offset : offset + 60]
        if header[58:60] != b"`\n":
            fail(f"{path} has a damaged member header at offset {offset}")
        size = int(header[48:58])
        start = offset + 60
        end = start + size
        if end > len(data):
            fail(f"{path} is truncated")
        name = header[:16].decode("ascii", "replace").rstrip()
        if name.startswith("#1/"):
            name_size = int(name[3:])
            name = data[start : start + name_size].rstrip(b"\0").decode("utf-8", "replace")
            start += name_size
        yield name, view[start:end]
        offset = end + (size & 1)


def object_symbols(label: str, data: memoryview, cpu_type: int) -> tuple[set[str], set[str]]:
    """The external symbols a Mach-O object defines, and those it imports."""
    if len(data) < 32:
        fail(f"{label} is not a Mach-O object")
    magic, cpu, _, _, command_count, _, _, _ = struct.unpack_from("<8I", data, 0)
    if magic != MH_MAGIC_64:
        fail(f"{label} is not a 64-bit Mach-O object")
    if cpu != cpu_type:
        fail(f"{label} is for another architecture (CPU type {cpu:#x})")
    defined: set[str] = set()
    imported: set[str] = set()
    offset = 32
    for _ in range(command_count):
        command, size = struct.unpack_from("<2I", data, offset)
        if command == LC_SYMTAB:
            symbols, count, strings, strings_size = struct.unpack_from("<4I", data, offset + 8)
            names = bytes(data[strings : strings + strings_size])
            for index in range(count):
                name_at, kind, _, _, value = struct.unpack_from("<IBBHQ", data, symbols + index * 16)
                if kind & N_STAB or not kind & N_EXT:
                    continue
                name = names[name_at : names.index(b"\0", name_at)].decode("utf-8")
                # An undefined symbol with a value is a common definition.
                if kind & N_TYPE == N_UNDF and value == 0:
                    imported.add(name)
                else:
                    defined.add(name)
        offset += size
    return defined, imported


def system_imports(lib_dir: Path, cpu_type: int) -> dict[str, str]:
    """Each symbol that no archive in `lib_dir` defines, and one object that imports it."""
    archives = sorted(lib_dir.glob("*.a"))
    if not archives:
        fail(f"{lib_dir} has no static archives")
    defined: set[str] = set()
    importers: dict[str, str] = {}
    for archive in archives:
        for member, data in archive_members(archive):
            if member.startswith(("__.SYMDEF", "/")) or member == "lib.rmeta":
                continue
            label = f"{archive.name}({member})"
            object_defined, object_imported = object_symbols(label, data, cpu_type)
            defined |= object_defined
            for name in object_imported:
                importers.setdefault(name, label)
    return {
        name: label
        for name, label in importers.items()
        if name not in defined
        and name not in LINKER_SYMBOLS
        and name not in PROGRAM_SYMBOLS
        and not name.startswith(PROGRAM_SYMBOL_PREFIXES)
    }


def read_symbols(arch: str, path: Path = SYMBOLS_FILE) -> dict[str, str]:
    """The library each known system symbol of `arch` comes from."""
    libraries: dict[str, str] = {}
    library = ""
    for number, raw in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        if line.startswith("["):
            library = line.strip("[]")
            if library not in LIBRARIES:
                fail(f"{path.name}:{number}: unknown library {library!r}")
            continue
        name, _, only_arch = line.partition(" ")
        if not library:
            fail(f"{path.name}:{number}: {name} is not under a library")
        if only_arch not in ("", "arm64", "x86_64"):
            fail(f"{path.name}:{number}: unknown architecture {only_arch!r}")
        if name in libraries:
            fail(f"{path.name}:{number}: {name} is listed twice")
        if only_arch in ("", arch):
            libraries[name] = library
    return libraries


def render_stub(library: Library, arch: str, symbols: list[str]) -> str:
    target = f"{arch}-macos"
    lines = [
        "--- !tapi-tbd",
        "tbd-version: 4",
        f"targets: [ {target} ]",
        f"install-name: '{library.install_name}'",
        f"compatibility-version: {library.compatibility_version}",
        "exports:",
        f"  - targets: [ {target} ]",
        "    symbols:",
        *(f"      - '{symbol}'" for symbol in symbols),
        "...",
    ]
    return "\n".join(lines) + "\n"


PROVENANCE = """\
Every .tbd file here was generated by scripts/link_stubs/macos.py in
https://github.com/BoundaryML/baml. None was copied from Apple's SDK.

The symbol names are the undefined symbols of the static archives in the parent
directory. The library of each comes from scripts/link_stubs/macos_symbols.txt.
The files hold names only, no code. macOS provides the libraries at run time.
"""


def stage(target: str, lib_dir: Path, out_dir: Path) -> None:
    """Write the stubs that linking the archives in `lib_dir` needs."""
    if target not in ARCHS:
        fail(f"no macOS stubs for target {target!r}")
    arch, cpu_type = ARCHS[target]
    known = read_symbols(arch)
    imports = system_imports(lib_dir, cpu_type)
    for name in PROGRAM_IMPORTS | LINKER_IMPORTS:
        imports.setdefault(name, "the object of a BAML program")

    unplaced = sorted(name for name in imports if name not in known)
    if unplaced:
        listing = "\n".join(f"  {name} (imported by {imports[name]})" for name in unplaced)
        fail(
            f"{len(unplaced)} symbols that {target} archives import are not in {SYMBOLS_FILE.name}:\n"
            f"{listing}\n"
            "Add each under the library that exports it, then run "
            "`python3 scripts/link_stubs/macos.py verify` on a Mac."
        )

    by_library: dict[str, list[str]] = {}
    for name in sorted(imports):
        by_library.setdefault(known[name], []).append(name)
    for library_name, symbols in sorted(by_library.items()):
        library = LIBRARIES[library_name]
        path = out_dir / library.stub
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(render_stub(library, arch, symbols).encode())
    out_dir.joinpath("PROVENANCE.txt").write_bytes(PROVENANCE.encode())


def verify() -> None:
    import ctypes
    import platform

    if sys.platform != "darwin":
        fail("`verify` looks symbols up in the running system, so it needs a Mac")
    arch = platform.machine()

    class ImageInfo(ctypes.Structure):
        _fields_ = [
            ("file_name", ctypes.c_char_p),
            ("file_base", ctypes.c_void_p),
            ("symbol_name", ctypes.c_char_p),
            ("symbol_address", ctypes.c_void_p),
        ]

    system = ctypes.CDLL(LIBRARIES["System"].install_name)
    system.dlsym.restype = ctypes.c_void_p
    system.dlsym.argtypes = [ctypes.c_void_p, ctypes.c_char_p]
    system.dladdr.argtypes = [ctypes.c_void_p, ctypes.POINTER(ImageInfo)]

    problems = []
    checked = 0
    for name, library_name in sorted(read_symbols(arch).items()):
        # `dlsym` can only look up names that start with an underscore.
        if not name.startswith("_"):
            continue
        library = LIBRARIES[library_name]
        handle = ctypes.CDLL(library.install_name)._handle
        address = system.dlsym(handle, name[1:].encode())
        checked += 1
        if not address:
            problems.append(f"{library_name} does not export {name}")
            continue
        info = ImageInfo()
        system.dladdr(address, ctypes.byref(info))
        image = (info.file_name or b"").decode()
        # libSystem re-exports the libraries in /usr/lib/system.
        expected = ("/usr/lib/",) if library_name == "System" else (library.install_name,)
        if not image.startswith(expected):
            problems.append(f"{name} is listed under {library_name} but comes from {image}")
    if problems:
        fail("\n".join(problems))
    print(f"{checked} symbols are where macos_symbols.txt says ({platform.mac_ver()[0]}, {arch})")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)
    stage_parser = sub.add_parser("stage")
    stage_parser.add_argument("--target", required=True, choices=sorted(ARCHS))
    stage_parser.add_argument("--lib-dir", required=True, type=Path)
    stage_parser.add_argument("--out", required=True, type=Path)
    sub.add_parser("verify")
    args = parser.parse_args()
    if args.command == "stage":
        stage(args.target, args.lib_dir, args.out)
    else:
        verify()


if __name__ == "__main__":
    main()
