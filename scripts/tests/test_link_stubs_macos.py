from __future__ import annotations

import importlib.util
import struct
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / "scripts" / "link_stubs" / "macos.py"


def load_module():
    spec = importlib.util.spec_from_file_location("link_stubs_macos", SOURCE)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


macos = load_module()

ARM64 = 0x0100000C
X86_64 = 0x01000007
UNDEFINED = 0x01
DEFINED = 0x0F
LOCAL = 0x0E
DEBUG = 0x20 | 0x01


def macho(symbols, cpu=ARM64) -> bytes:
    """A Mach-O object with only a symbol table of `(name, n_type, n_value)`."""
    strings = b"\0"
    table = b""
    for name, kind, value in symbols:
        table += struct.pack("<IBBHQ", len(strings), kind, 0, 0, value)
        strings += name.encode() + b"\0"
    symbols_at = 32 + 24
    header = struct.pack("<8I", 0xFEEDFACF, cpu, 0, 1, 1, 24, 0, 0)
    command = struct.pack("<6I", 2, 24, symbols_at, len(symbols), symbols_at + len(table), len(strings))
    return header + command + table + strings


def archive(members) -> bytes:
    """A static archive in the BSD format Apple targets use."""
    out = b"!<arch>\n"
    for name, data in members:
        encoded = name.encode() + b"\0"
        body = encoded + data
        out += b"%-16s%-12d%-6d%-6d%-8s%-10d`\n" % (b"#1/%d" % len(encoded), 0, 0, 0, b"100644", len(body))
        out += body + b"\n" * (len(body) & 1)
    return out


class MacosStubTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.lib = self.root / "lib"
        self.lib.mkdir()
        self.out = self.root / "sysroot"

    def write_archive(self, name, symbols, cpu=ARM64):
        self.lib.joinpath(name).write_bytes(
            archive([("__.SYMDEF", b"index"), ("lib.rmeta", b"rust"), ("a.o", macho(symbols, cpu))])
        )

    def stage(self, target="aarch64-apple-darwin", out=None):
        macos.stage(target, self.lib, out or self.out)

    def stub(self, library):
        return self.out.joinpath(macos.LIBRARIES[library].stub).read_text(encoding="utf-8")

    def test_places_each_import_in_the_library_that_provides_it(self):
        self.write_archive(
            "libstd_http.a",
            [("_malloc", UNDEFINED, 0), ("_CFRelease", UNDEFINED, 0), ("_SecTrustEvaluateWithError", UNDEFINED, 0)],
        )
        self.stage()
        self.assertIn("install-name: '/usr/lib/libSystem.B.dylib'", self.stub("System"))
        self.assertIn("- '_malloc'", self.stub("System"))
        self.assertNotIn("_CFRelease", self.stub("System"))
        self.assertIn("- '_CFRelease'", self.stub("CoreFoundation"))
        self.assertIn("- '_SecTrustEvaluateWithError'", self.stub("Security"))
        self.assertIn("targets: [ arm64-macos ]", self.stub("Security"))

    def test_lists_only_symbols_the_archives_import(self):
        self.write_archive("libbex2_runtime.a", [("_malloc", UNDEFINED, 0)])
        self.stage()
        self.assertNotIn("_getaddrinfo", self.stub("System"))
        self.assertFalse(self.out.joinpath(macos.LIBRARIES["Security"].stub).exists())

    def test_skips_symbols_that_an_archive_the_program_or_the_linker_defines(self):
        self.write_archive(
            "libstd_fs.a",
            [("_baml_rt_alloc", UNDEFINED, 0), ("___baml_class_4_File", UNDEFINED, 0), ("___dso_handle", UNDEFINED, 0)],
        )
        # A common symbol is a definition: undefined, with its size as value.
        self.write_archive("libbex2_runtime.a", [("_baml_rt_alloc", DEFINED, 0), ("_common", UNDEFINED, 8)])
        self.stage()
        for name in ("_baml_rt_alloc", "___baml_class_4_File", "___dso_handle", "_common"):
            self.assertNotIn(name, self.stub("System"))

    def test_accepts_the_archive_for_shared_libraries(self):
        program = ["_baml_boundary_manifest", "_baml_export_table", "_baml_program_init"]
        self.write_archive("libbex2_runtime.a", [("_malloc", UNDEFINED, 0)])
        self.write_archive("libbex2_boundary.a", [(name, UNDEFINED, 0) for name in [*program, "_pipe"]])
        self.stage()
        self.assertIn("- '_pipe'", self.stub("System"))
        for name in program:
            self.assertNotIn(name, self.stub("System"))

    def test_fails_on_a_runtime_function_that_no_archive_defines(self):
        self.write_archive("libbex2_boundary.a", [("_baml_rt_alloc", UNDEFINED, 0)])
        with self.assertRaisesRegex(SystemExit, "_baml_rt_alloc"):
            self.stage()

    def test_ignores_local_and_debug_symbols(self):
        self.write_archive("libbex2_runtime.a", [("ltmp0", LOCAL, 0), ("_debug_only", DEBUG, 0)])
        self.stage()
        self.assertNotIn("_debug_only", self.stub("System"))

    def test_always_offers_what_the_program_object_and_the_linker_import(self):
        self.write_archive("libbex2_runtime.a", [("_malloc", UNDEFINED, 0)])
        self.stage()
        for name in ("_memcpy", "_fma", "dyld_stub_binder"):
            self.assertIn(f"- '{name}'", self.stub("System"))

    def test_fails_on_an_import_it_cannot_place(self):
        self.write_archive("libstd_http.a", [("_SCDynamicStoreCreate", UNDEFINED, 0)])
        with self.assertRaises(SystemExit) as raised:
            self.stage()
        self.assertIn("_SCDynamicStoreCreate (imported by libstd_http.a(a.o))", str(raised.exception))
        self.assertFalse(self.out.exists())

    def test_fails_on_a_symbol_known_only_for_the_other_architecture(self):
        self.write_archive("libstd_fs.a", [("_stat$INODE64", UNDEFINED, 0)])
        with self.assertRaisesRegex(SystemExit, "INODE64"):
            self.stage()
        self.write_archive("libstd_fs.a", [("_stat$INODE64", UNDEFINED, 0)], cpu=X86_64)
        self.stage("x86_64-apple-darwin")
        self.assertIn("- '_stat$INODE64'", self.stub("System"))

    def test_fails_on_archives_of_another_architecture(self):
        self.write_archive("libstd_fs.a", [("_malloc", UNDEFINED, 0)], cpu=X86_64)
        with self.assertRaisesRegex(SystemExit, "another architecture"):
            self.stage()

    def test_fails_without_archives(self):
        with self.assertRaisesRegex(SystemExit, "no static archives"):
            self.stage()

    def test_output_is_the_same_for_the_same_archives(self):
        names = ["_write", "_malloc", "_CFRelease", "_abort"]
        self.write_archive("libstd_fs.a", [(name, UNDEFINED, 0) for name in names])
        self.stage()
        self.write_archive("libstd_fs.a", [(name, UNDEFINED, 0) for name in reversed(names)])
        again = self.root / "again"
        self.stage(out=again)
        files = sorted(path.relative_to(self.out) for path in self.out.rglob("*") if path.is_file())
        self.assertEqual(files, sorted(path.relative_to(again) for path in again.rglob("*") if path.is_file()))
        for path in files:
            self.assertEqual(self.out.joinpath(path).read_bytes(), again.joinpath(path).read_bytes())

    def test_symbol_list_rejects_a_symbol_under_two_libraries(self):
        listing = self.root / "symbols.txt"
        listing.write_text("[System]\n_malloc\n[Security]\n_malloc\n", encoding="utf-8")
        with self.assertRaisesRegex(SystemExit, "listed twice"):
            macos.read_symbols("arm64", listing)

    @unittest.skipUnless(sys.platform == "darwin", "looks symbols up in the running macOS")
    def test_symbols_are_where_the_list_says(self):
        macos.verify()


if __name__ == "__main__":
    unittest.main()
