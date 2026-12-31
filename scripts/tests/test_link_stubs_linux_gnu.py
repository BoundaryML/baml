from __future__ import annotations

import ctypes
import os
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))

from link_stubs import linux_gnu  # noqa: E402

X86 = "x86_64-unknown-linux-gnu"
ARM = "aarch64-unknown-linux-gnu"
RUNTIME = linux_gnu.RUNTIME_ARCHIVE


def imports(defined=(), strong=(), weak=()):
    return linux_gnu.Imports(set(defined), set(strong), set(weak))


def place(target, **runtime):
    return linux_gnu.place_imports({RUNTIME: imports(**runtime)}, {}, target)


class PlaceImports(unittest.TestCase):
    def test_uses_the_version_each_architecture_exports(self):
        self.assertEqual(place(X86, strong=["memcpy"])["libc.so.6"]["memcpy"], (2, 14))
        self.assertEqual(place(ARM, strong=["memcpy"])["libc.so.6"]["memcpy"], (2, 17))
        self.assertEqual(place(X86, strong=["__tls_get_addr"])["ld-linux-x86-64.so.2"], {"__tls_get_addr": (2, 3)})

    def test_unknown_symbol_fails_and_names_its_archive(self):
        with self.assertRaisesRegex(SystemExit, rf"brand_new_call \(from {RUNTIME}\)"):
            place(X86, strong=["brand_new_call"])
        with self.assertRaisesRegex(SystemExit, "brand_new_hook"):
            place(X86, weak=["brand_new_hook"])

    def test_symbol_newer_than_the_floor(self):
        with self.assertRaisesRegex(SystemExit, "getrandom.*GLIBC_2.25.*GLIBC_2.17"):
            place(X86, strong=["getrandom"])
        self.assertNotIn("getrandom", place(X86, weak=["getrandom"])["libc.so.6"])
        self.assertEqual(place(ARM, weak=["getrandom"])["libc.so.6"]["getrandom"], (2, 25))

    def test_a_strong_import_anywhere_wins_over_a_weak_one(self):
        archives = {RUNTIME: imports(), "a.a": imports(weak=["gettid"]), "b.a": imports(strong=["gettid"])}
        with self.assertRaisesRegex(SystemExit, "gettid"):
            linux_gnu.place_imports(archives, {}, X86)

    def test_an_archive_is_satisfied_by_the_runtime_but_not_by_another_archive(self):
        archives = {RUNTIME: imports(defined=["in_runtime"]), "a.a": imports(strong=["in_runtime"])}
        linux_gnu.place_imports(archives, {}, X86)
        archives["a.a"].strong.add("in_b")
        archives["b.a"] = imports(defined=["in_b"])
        with self.assertRaisesRegex(SystemExit, "in_b"):
            linux_gnu.place_imports(archives, {}, X86)

    def test_the_optional_boundary_archive_reads_tables_the_program_defines(self):
        boundary = imports(strong=["baml_boundary_manifest", "baml_program_init", "pipe"])
        libc = linux_gnu.place_imports({RUNTIME: imports(), "libbex2_boundary.a": boundary}, {}, X86)["libc.so.6"]
        self.assertEqual(libc["pipe"], (2, 2, 5))
        self.assertNotIn("baml_program_init", libc)

    def test_archives_built_against_a_recent_glibc_are_refused(self):
        with self.assertRaisesRegex(SystemExit, "__isoc23_strtol.*GLIBC_2.38, newer than the supported GLIBC_2.17"):
            place(X86, strong=["__isoc23_strtol"])

    def test_a_local_build_can_raise_the_floor(self):
        with mock.patch.dict(os.environ, {linux_gnu.FLOOR_ENV: "2.39"}):
            placed = place(X86, strong=["__isoc23_strtol", "malloc"])["libc.so.6"]
        self.assertEqual((placed["__isoc23_strtol"], placed["malloc"]), ((2, 38), (2, 2, 5)))
        with mock.patch.dict(os.environ, {linux_gnu.FLOOR_ENV: "2.5"}):
            self.assertIn("statx", place(ARM, strong=["statx"])["libc.so.6"])

    def test_environ_brings_its_aliases(self):
        libc = place(X86, strong=["environ"])["libc.so.6"]
        self.assertLessEqual({"environ", "__environ", "_environ"}, set(libc))


@unittest.skipUnless(platform.libc_ver()[0] == "glibc", "needs glibc")
@unittest.skipUnless(f"{platform.machine()}-unknown-linux-gnu" in linux_gnu.ARCHES, "unsupported machine")
class SymbolTable(unittest.TestCase):
    def test_host_glibc_exports_every_entry_at_its_version(self):
        host = tuple(int(part) for part in platform.libc_ver()[1].split("."))
        arch = linux_gnu.ARCHES[f"{platform.machine()}-unknown-linux-gnu"]
        dlvsym = ctypes.CDLL(None).dlvsym
        dlvsym.restype = ctypes.c_void_p
        dlvsym.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_char_p]
        missing = []
        for name, (soname, version) in linux_gnu.symbol_index(arch).items():
            if version > host:
                continue
            # The loader answers only through the global scope, not its own handle.
            handle = ctypes.CDLL(None if soname == arch.loader else soname)._handle
            if not dlvsym(handle, name.encode(), linux_gnu.version_name(version).encode()):
                missing.append((soname, name, version))
        self.assertEqual(missing, [])


# Stands in for our runtime: exercises what the stubs and startup code provide.
PROGRAM = r"""
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

static CONSTRUCTED: AtomicUsize = AtomicUsize::new(0);
static DROPPED: AtomicUsize = AtomicUsize::new(0);

extern "C" fn constructor(argc: i32) {
    CONSTRUCTED.store(argc as usize, Ordering::SeqCst);
}
#[used]
#[unsafe(link_section = ".init_array")]
static CONSTRUCTOR: extern "C" fn(i32) = constructor;

struct Guard;
impl Drop for Guard {
    fn drop(&mut self) {
        DROPPED.fetch_add(1, Ordering::SeqCst);
    }
}
thread_local!(static LOCAL: Cell<u32> = const { Cell::new(7) });

#[unsafe(no_mangle)]
pub extern "C" fn main(argc: i32, _argv: *const *const u8) -> i32 {
    std::panic::set_hook(Box::new(|_| {}));
    let caught = std::thread::spawn(|| {
        LOCAL.with(|local| local.set(8));
        std::panic::catch_unwind(|| {
            let _guard = Guard;
            panic!("unwind me");
        })
        .is_err()
    })
    .join()
    .unwrap();
    println!(
        "constructed={} caught={} dropped={} local={} dir={}",
        CONSTRUCTED.load(Ordering::SeqCst) == argc as usize,
        caught,
        DROPPED.load(Ordering::SeqCst),
        LOCAL.with(Cell::get),
        std::fs::metadata("/").unwrap().is_dir(),
    );
    0
}
"""


def rust_lld():
    host = f"{platform.machine()}-unknown-linux-gnu"
    path = linux_gnu.rustc_sysroot() / "lib/rustlib" / host / "bin/rust-lld"
    return path if path.is_file() else None


@unittest.skipUnless(sys.platform == "linux" and (shutil.which("rustc") or os.environ.get("CI")), "needs rustc on Linux")
class Link(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.target = f"{platform.machine()}-unknown-linux-gnu"
        cls.arch = linux_gnu.ARCHES[cls.target]
        cls.lld = rust_lld()
        if cls.lld is None:
            missing = "this Rust toolchain has no rust-lld"
            if os.environ.get("CI"):
                raise AssertionError(missing)
            raise unittest.SkipTest(missing)
        temporary = tempfile.TemporaryDirectory()
        cls.addClassCleanup(temporary.cleanup)
        cls.root = Path(temporary.name)
        cls.lib = cls.root / "lib"
        cls.lib.mkdir()
        (cls.root / "program.rs").write_text(PROGRAM, encoding="utf-8")
        subprocess.run(
            ["rustc", "--edition=2024", "--crate-type=staticlib", "-Cpanic=unwind", "-o", cls.lib / RUNTIME, cls.root / "program.rs"],
            cwd=linux_gnu.WORKSPACE,
            check=True,
        )
        cls.sysroot = cls.root / "sysroot"
        linux_gnu.stage(cls.target, cls.lib, cls.sysroot)

    def link(self, output, *flags):
        emulation = {"x86_64": "elf_x86_64", "aarch64": "aarch64linux"}[platform.machine()]
        subprocess.run(
            [
                self.lld, "-flavor", "gnu", "-m", emulation, "--gc-sections", "--eh-frame-hdr",
                "-z", "defs", "-o", output, "-L", self.sysroot, *flags,
                self.lib / RUNTIME, "-lc", "-lm", "-lpthread", "-ldl", "-lgcc_s",
            ],
            check=True,
        )

    def test_executable_runs_and_needs_nothing_newer_than_the_floor(self):
        program = self.root / "program"
        loader = {"x86_64": "/lib64/", "aarch64": "/lib/"}[platform.machine()] + self.arch.loader
        self.link(program, "-pie", "--dynamic-linker", loader, self.sysroot / "Scrt1.o")
        output = subprocess.run([program], check=True, stdout=subprocess.PIPE).stdout.decode()
        self.assertEqual(output, "constructed=true caught=true dropped=1 local=7 dir=true\n")

        required = {
            linux_gnu.parse_version(version)
            for version in re.findall(r"GLIBC_([0-9.]+)", program.read_bytes().decode("latin-1"))
        }
        self.assertTrue(required)
        self.assertLessEqual(max(required), self.arch.floor)
        self.assertNotIn(b"libgcc_s", program.read_bytes())

    def test_shared_library_links_and_exports_none_of_our_shims(self):
        library = self.root / "liboutput.so"
        self.link(library, "-shared", "-u", "main")
        loaded = ctypes.CDLL(str(library))
        self.assertTrue(loaded.main)
        exported = {name for name, defined, _ in dynamic_symbols(library) if defined}
        self.assertEqual(exported & {"stat64", "fstat64", "__clear_cache"}, set())

    def test_output_is_deterministic(self):
        again = self.root / "again"
        linux_gnu.stage(self.target, self.lib, again)
        for path in sorted(self.sysroot.iterdir()):
            self.assertEqual(path.read_bytes(), (again / path.name).read_bytes(), path.name)
        self.assertEqual(len(list(again.iterdir())), len(list(self.sysroot.iterdir())))


def dynamic_symbols(path):
    """The symbols of a shared library, read by turning .dynsym into a .symtab."""
    data = bytearray(path.read_bytes())
    table = int.from_bytes(data[40:48], "little")
    for i in range(int.from_bytes(data[60:62], "little")):
        kind = table + 64 * i + 4
        old = int.from_bytes(data[kind : kind + 4], "little")
        data[kind : kind + 4] = {2: 0, 11: 2}.get(old, old).to_bytes(4, "little")
    machine = int.from_bytes(data[18:20], "little")
    return list(linux_gnu.object_symbols(bytes(data), machine, str(path)))


if __name__ == "__main__":
    unittest.main()
