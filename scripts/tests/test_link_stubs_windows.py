from __future__ import annotations

import os
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))

from link_stubs import windows  # noqa: E402

AMD64 = 0x8664
EXTERNAL = windows.IMAGE_SYM_CLASS_EXTERNAL
WEAK = windows.IMAGE_SYM_CLASS_WEAK_EXTERNAL
STATIC = 3


def coff(symbols, machine=AMD64, big=False):
    """An object with no sections: (name, section number, value, storage class)."""
    strings = b""
    table = b""
    for name, section, value, storage in symbols:
        raw = name.encode()
        if len(raw) > 8:
            field = struct.pack("<II", 0, 4 + len(strings))
            strings += raw + b"\0"
        else:
            field = raw.ljust(8, b"\0")
        # One auxiliary record each, which the reader has to step over.
        entry = struct.pack("<8sIiHBB" if big else "<8sIhHBB", field, value, section, 0, storage, 1)
        table += entry + b"\xff" * len(entry)
    count = len(symbols) * 2
    if big:
        header = struct.pack("<HHHH", 0, 0xFFFF, 2, machine).ljust(44, b"\0")
        header += struct.pack("<III", 0, 56, count)
    else:
        header = struct.pack("<HHIIIHH", machine, 0, 0, 20, count, 0, 0)
    return header + table + struct.pack("<I", 4 + len(strings)) + strings


def import_member(name, dll):
    names = name.encode() + b"\0" + dll.encode() + b"\0"
    return struct.pack("<HHHHIIHH", 0, 0xFFFF, 0, AMD64, 0, len(names), 0, 4) + names


def archive(*members):
    out = b"!<arch>\n"
    for name, data in [("/", b"\0\0\0\0"), ("//", b""), *((f"m{i}/", m) for i, m in enumerate(members))]:
        out += f"{name:<16}{0:<12}{'':<6}{'':<6}{0:<8}{len(data):<10}`\n".encode() + data
        out += b"\n" * (len(data) & 1)
    return out


def has_target(target):
    try:
        libdir = subprocess.run(
            ["rustc", "--print", "target-libdir", "--target", target],
            cwd=windows.RUST_WORKSPACE, check=True, capture_output=True, text=True,
        ).stdout.strip()  # fmt: skip
    except (OSError, subprocess.CalledProcessError):
        return False
    return any(Path(libdir).glob("libcore-*.rlib"))


class ReadSymbols(unittest.TestCase):
    def test_objects_report_only_external_symbols_with_no_definition(self):
        symbols = [
            ("short", 0, 0, EXTERNAL),
            ("a_name_longer_than_eight", 0, 0, EXTERNAL),
            ("defined", 1, 0, EXTERNAL),
            ("absolute", -1, 7, EXTERNAL),
            ("common", 0, 16, EXTERNAL),
            ("weak", 0, 0, WEAK),
            ("local", 0, 0, STATIC),
        ]
        for big in (False, True):
            with self.subTest(big=big):
                defined, needed = windows.object_symbols(coff(symbols, big=big), AMD64)
                self.assertEqual(needed, {"short", "a_name_longer_than_eight"})
                self.assertEqual(defined, {"defined", "absolute", "common", "weak"})

    def test_an_embedded_import_library_satisfies_its_own_archive(self):
        data = archive(
            coff([("__imp_ReadFile", 0, 0, EXTERNAL), ("__imp_CancelIo", 0, 0, EXTERNAL)]),
            import_member("ReadFile", "kernel32.dll"),
        )
        _, needed = windows.link_symbols(windows.archive_members(data), AMD64)
        self.assertEqual(needed, {"__imp_CancelIo"})

    def test_an_object_for_another_machine_is_refused(self):
        with self.assertRaisesRegex(SystemExit, "0xaa64, expected 0x8664"):
            windows.object_symbols(coff([], machine=0xAA64), AMD64)


class PlaceSymbols(unittest.TestCase):
    def test_symbols_go_to_the_dll_that_exports_them(self):
        needed = {
            "__imp_ReadFile": {"a.lib"},
            "ReadFile": {"b.lib"},
            "memcpy": {"a.lib"},
            "__chkstk": {"a.lib"},
            "__ImageBase": {"a.lib"},
            "__baml_class_4_baml": {"a.lib"},
            "baml_program_init": {"bex2_boundary.lib"},
        }
        self.assertEqual(
            windows.place(needed, {"__chkstk"}), {"kernel32": ["ReadFile"], "ucrtbase": ["memcpy"]}
        )

    def test_unknown_symbols_fail_and_name_their_users(self):
        needed = {"__imp_NewApi": {"std_fs.lib", "bex2_runtime.lib"}, "other": {"std_io.lib"}}
        with self.assertRaises(SystemExit) as caught:
            windows.place(needed, set())
        message = str(caught.exception)
        self.assertIn("__imp_NewApi (needed by bex2_runtime.lib, std_fs.lib)", message)
        self.assertIn("other (needed by std_io.lib)", message)

    def test_no_function_is_listed_under_two_dlls(self):
        names = [name for names in windows.DLL_EXPORTS.values() for name in names.split()]
        self.assertEqual(len(names), len(set(names)))

    def test_no_dll_needs_a_separate_install(self):
        for dll in windows.DLL_EXPORTS:
            self.assertFalse(dll.startswith(("vcruntime", "msvcp")), dll)


class Stage(unittest.TestCase):
    def test_other_targets_are_refused(self):
        with self.assertRaisesRegex(SystemExit, "x86_64-pc-windows-gnu"):
            windows.stage("x86_64-pc-windows-gnu", Path("."), Path("."))

    def test_stage_is_reproducible_and_links_a_program(self):
        for target, (machine, name) in windows.MACHINES.items():
            with self.subTest(target=target), tempfile.TemporaryDirectory() as tmp:
                if not has_target(target):
                    missing = f"rustc has no {target} standard library; run `rustup target add {target}`"
                    if os.environ.get("CI"):
                        self.fail(missing)
                    self.skipTest(missing)
                lib_dir = Path(tmp)
                runtime = coff([("__imp_ReadFile", 0, 0, EXTERNAL)], machine)
                (lib_dir / windows.RUNTIME_LIB).write_bytes(archive(runtime))
                outputs = []
                for run in ("one", "two"):
                    windows.stage(target, lib_dir, lib_dir / run)
                    outputs.append({p.name: p.read_bytes() for p in (lib_dir / run).iterdir()})
                self.assertEqual(outputs[0], outputs[1])
                self.assertEqual(
                    sorted(outputs[0]),
                    ["PROVENANCE.txt", "baml_crt.lib", "bcryptprimitives.lib", "kernel32.lib", "ucrtbase.lib"],
                )

                source = lib_dir / "main.rs"
                source.write_text(
                    "#![no_std]\n#[unsafe(no_mangle)]\n"
                    'extern "C" fn main(_: i32, _: *const *const u8) -> i32 { 0 }\n'
                )
                obj = lib_dir / "main.obj"
                subprocess.run(
                    ["rustc", "--edition=2024", "--crate-type=lib", "--emit=obj", "-Cpanic=abort",
                     f"--target={target}", "-o", str(obj), str(source)],
                    cwd=windows.RUST_WORKSPACE, check=True,
                )  # fmt: skip
                exe = lib_dir / "main.exe"
                subprocess.run(
                    [str(windows.rust_lld()), "-flavor", "link", "/nologo", "/nodefaultlib", "/subsystem:console",
                     f"/machine:{name}", f"/out:{exe}", str(obj), *map(str, sorted((lib_dir / "one").glob("*.lib")))],
                    check=True,
                )  # fmt: skip
                self.assertEqual(exe.read_bytes()[:2], b"MZ")


if __name__ == "__main__":
    unittest.main()
