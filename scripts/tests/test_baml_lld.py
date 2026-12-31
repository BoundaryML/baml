from __future__ import annotations

import importlib.machinery
import importlib.util
import json
import re
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
WORKFLOW = ROOT / ".github" / "workflows" / "build2-baml-lld.reusable.yaml"


def load_tool():
    loader = importlib.machinery.SourceFileLoader("baml_lld", str(ROOT / "scripts" / "baml-lld"))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


tool = load_tool()


def elf(machine: int, program_headers: list[int]) -> bytes:
    header = bytearray(64)
    header[:6] = b"\x7fELF\x02\x01"
    struct.pack_into("<H", header, 18, machine)
    struct.pack_into("<Q", header, 32, 64)
    struct.pack_into("<HH", header, 54, 56, len(program_headers))
    return bytes(header) + b"".join(struct.pack("<I52x", kind) for kind in program_headers)


def macho(cpu: int, libraries: list[str]) -> bytes:
    commands = b""
    for library in libraries:
        name = library.encode() + b"\0"
        name += b"\0" * (-len(name) % 8)
        commands += struct.pack("<6I", 0xC, 24 + len(name), 24, 0, 0, 0) + name
    return struct.pack("<8I", 0xFEEDFACF, cpu, 0, 2, len(libraries), len(commands), 0, 0) + commands


def pe(machine: int, imports: list[str], delay_imports: list[str] = ()) -> bytes:
    base = 0x1000
    body = bytearray()
    directories = {}
    for directory, names, size, field in ((1, imports, 20, 12), (13, delay_imports, 32, 4)):
        if not names:
            continue
        table = len(body)
        directories[directory] = base + table
        body += bytes(size * (len(names) + 1))
        for i, name in enumerate(names):
            struct.pack_into("<I", body, table + i * size + field, base + len(body))
            body += name.encode() + b"\0"
    optional = bytearray(240)
    for directory, rva in directories.items():
        struct.pack_into("<I", optional, 112 + 8 * directory, rva)
    headers = b"MZ".ljust(0x3C, b"\0") + struct.pack("<I", 0x40)
    headers += b"PE\0\0" + struct.pack("<HH12xHH", machine, 1, len(optional), 0) + optional
    headers += struct.pack("<8s4I16x", b".rdata", len(body), base, len(body), 0x200)
    return headers.ljust(0x200, b"\0") + body


class BamlLldTests(unittest.TestCase):
    def problems(self, target: str, data: bytes, license: bool = True) -> list[str]:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            exe = root / "bin" / tool.exe_name(target)
            exe.parent.mkdir()
            exe.write_bytes(data)
            exe.chmod(0o755)
            if license:
                (root / "licenses").mkdir()
                (root / "licenses" / "baml-lld.txt").write_text("license")
            return tool.problems(root, target)

    def test_linux_binary_must_be_static(self):
        target = "x86_64-unknown-linux-gnu"
        self.assertEqual(self.problems(target, elf(0x3E, [1])), [])
        for loader_header in (2, 3):
            self.assertEqual(
                self.problems(target, elf(0x3E, [1, loader_header])), ["bin/baml-lld needs a dynamic loader"]
            )

    def test_macos_binary_may_only_load_system_libraries(self):
        target = "aarch64-apple-darwin"
        system = ["/usr/lib/libSystem.B.dylib", "/usr/lib/libc++.1.dylib"]
        self.assertEqual(self.problems(target, macho(0x0100000C, system)), [])
        self.assertEqual(
            self.problems(target, macho(0x0100000C, [*system, "@rpath/libLLVM.dylib"])),
            ["bin/baml-lld needs @rpath/libLLVM.dylib"],
        )

    def test_windows_binary_must_not_need_the_visual_cpp_runtime(self):
        target = "x86_64-pc-windows-msvc"
        self.assertEqual(self.problems(target, pe(0x8664, ["KERNEL32.dll", "ADVAPI32.dll"])), [])
        self.assertEqual(
            self.problems(target, pe(0x8664, ["KERNEL32.dll", "VCRUNTIME140.dll"], ["LLVM.dll"])),
            ["bin/baml-lld.exe needs VCRUNTIME140.dll", "bin/baml-lld.exe needs LLVM.dll"],
        )

    def test_wrong_architecture_format_and_missing_license_are_reported(self):
        self.assertEqual(
            self.problems("aarch64-unknown-linux-musl", elf(0x3E, [1])),
            ["bin/baml-lld is built for x86_64, not aarch64-unknown-linux-musl"],
        )
        self.assertEqual(
            self.problems("aarch64-apple-darwin", elf(0xB7, [1])),
            ["bin/baml-lld is not an executable for aarch64-apple-darwin"],
        )
        self.assertEqual(
            self.problems("x86_64-unknown-linux-gnu", elf(0x3E, [1]), license=False),
            ["missing licenses/baml-lld.txt"],
        )

    def test_packaging_runs_on_a_python_without_libffi(self):
        code = (
            "import runpy, sys; sys.modules['ctypes'] = None; "
            "sys.argv = sys.argv[1:]; runpy.run_path(sys.argv[0], run_name='__main__')"
        )
        name = subprocess.run(
            [sys.executable, "-c", code, str(ROOT / "scripts" / "baml-lld"), "name", "--target", "aarch64-unknown-linux-gnu"],
            check=True, stdout=subprocess.PIPE, text=True,
        ).stdout.strip()  # fmt: skip
        self.assertEqual(name, "baml-lld-aarch64-linux")

    def test_licenses_name_what_each_platform_links(self):
        with tempfile.TemporaryDirectory() as tmp:
            work = Path(tmp) / "work"
            support = work / "llvm" / "llvm" / "lib" / "Support"
            for path in (
                support.parents[1] / "LICENSE.TXT", support / "COPYRIGHT.regex", support / "BLAKE3" / "LICENSE",
                work / "zlib" / "LICENSE", work / "zstd" / "LICENSE", work / "mimalloc" / "LICENSE",
            ):  # fmt: skip
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text("license")
            for name in ("regstrlcpy.c", "xxhash.cpp", "ConvertUTF.cpp"):
                (support / name).write_text("/* Copyright */")
            (support / "rpmalloc").mkdir()
            (support / "rpmalloc" / "README.md").write_text("# rpmalloc\nfast\n\n# License\n\nfree software\n")
            titles = {}
            for target in ("x86_64-unknown-linux-gnu", "aarch64-apple-darwin", "x86_64-pc-windows-msvc"):
                tool.write_licenses(target, work, Path(tmp) / target)
                text = (Path(tmp) / target / "licenses" / "baml-lld.txt").read_text()
                titles[target] = re.findall(r"={78}\n(.+)\n={78}", text)
                self.assertNotIn("fast", text)
        linux, mac, windows = titles.values()
        self.assertIn("libc++", linux[0])
        self.assertEqual(linux[-2:], ["mimalloc", "musl libc"])
        self.assertEqual(mac[0], "LLVM and lld")
        self.assertEqual(windows, [*mac, "rpmalloc (LLVMSupport)"])

    def test_llvm_can_read_the_pinned_rustc_bitcode(self):
        # rustc 1.100.1 embeds LLVM 23.1.5. Bump both together.
        channel = re.search(
            r'channel = "(.*)"', (ROOT / "baml_language" / "rust-toolchain.toml").read_text()
        ).group(1)
        self.assertEqual(channel, "1.100.1", "check `rustc -vV` against LLVM_VERSION in scripts/baml-lld")
        self.assertGreaterEqual(tuple(map(int, tool.LLVM_VERSION.split("."))), (23, 1, 5))

    def test_workflow_builds_a_linker_for_every_toolchain_host(self):
        platforms = json.loads((ROOT / "release" / "platforms.json").read_text())
        hosts = {t["triple"] for t in platforms["targets"] if "toolchain" in t["artifacts"]}
        self.assertEqual(hosts, set(tool.TARGETS))
        built = re.findall(r"- \{ target: ([\w-]+),", WORKFLOW.read_text())
        self.assertEqual({tool.build_name(t) for t in built}, {tool.build_name(h) for h in hosts})
        self.assertEqual(len(built), len({tool.build_name(t) for t in built}))


if __name__ == "__main__":
    unittest.main()
