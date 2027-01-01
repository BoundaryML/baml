from __future__ import annotations

import importlib.machinery
import importlib.util
import json
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
TOOL = ROOT / "scripts" / "baml-native-toolchain"


def load_tool():
    loader = importlib.machinery.SourceFileLoader("baml_native_toolchain", str(TOOL))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


tool = load_tool()


def package(name, root, deps=(), features=None, kind=("lib",), crate_types=("lib",)):
    return {
        "name": name,
        "version": "1.2.3",
        "edition": "2024",
        "rust_version": "1.91.1",
        "license": "Apache-2.0",
        "links": None,
        "manifest_path": f"{root}/{name}/Cargo.toml",
        "features": features or {},
        "targets": [
            {
                "kind": list(kind),
                "crate_types": list(crate_types),
                "src_path": f"{root}/{name}/src/lib.rs",
            },
            {"kind": ["test"], "crate_types": ["bin"], "src_path": f"{root}/{name}/tests/t.rs"},
        ],
        "dependencies": list(deps),
    }


def dep(name, path=None, kind=None, **extra):
    value = {
        "name": name,
        "kind": kind,
        "req": "^1.0",
        "source": None if path else "registry+https://github.com/rust-lang/crates.io-index",
        "uses_default_features": True,
        "features": [],
        "optional": False,
        "rename": None,
        "target": None,
    }
    if path:
        value["path"] = path
    value.update(extra)
    return value


class SdkManifestTests(unittest.TestCase):
    def test_closure_follows_path_dependencies_but_not_dev_dependencies(self):
        packages = {
            "baml_native_rt": package(
                "baml_native_rt",
                "/w",
                [dep("helper", path="/w/helper"), dep("runtime", path="/w/runtime", kind="dev")],
            ),
            "helper": package("helper", "/w", [dep("macros", path="/w/macros")]),
            "macros": package("macros", "/w", kind=("proc-macro",), crate_types=("proc-macro",)),
            "runtime": package("runtime", "/w"),
        }
        self.assertEqual(tool.sdk_closure(packages), ["baml_native_rt", "helper", "macros"])

    def test_manifest_is_self_contained(self):
        rendered = tool.render_manifest(
            package(
                "baml_native_rt",
                "/w",
                [
                    dep("helper", path="/w/helper", uses_default_features=False),
                    dep("serde", features=["derive"], optional=True),
                    dep("tokio", kind="dev"),
                    dep("winapi", target="cfg(windows)"),
                ],
                features={"serde": ["dep:serde"]},
                crate_types=("rlib", "staticlib"),
            ),
            {"baml_native_rt", "helper"},
            "1.2.3",
        )
        self.assertNotIn("workspace", rendered)
        self.assertNotIn("tokio", rendered)
        self.assertNotIn("staticlib", rendered)
        self.assertIn('helper = { path = "../helper", default-features = false }', rendered)
        self.assertIn('serde = { version = "^1.0", features = ["derive"], optional = true }', rendered)
        self.assertIn('[target."cfg(windows)".dependencies]', rendered)
        self.assertIn('"serde" = ["dep:serde"]', rendered)
        self.assertIn('crate-type = ["rlib"]', rendered)
        self.assertIn("autotests = false", rendered)

    def test_non_registry_dependency_is_rejected(self):
        bad = dep("forked", source="git+https://example.com/forked")
        with self.assertRaises(SystemExit):
            tool.render_dependency(bad, set())


class LayoutCheckTests(unittest.TestCase):
    def stage(self, root: Path, target: str, std=("std_fs",)):
        lib = root / "lib" / target
        lib.mkdir(parents=True)
        for crate in ("bex2_runtime", "bex2_boundary", tool.NATIVE_COMPILER_CRATE, *std):
            (lib / tool.static_lib_name(crate, target)).write_bytes(b"!<arch>\n")
        (lib / "native-libs.json").write_text(
            json.dumps(
                {
                    "runtime": "bex2_runtime",
                    "boundary": "bex2_boundary",
                    "compiler": tool.NATIVE_COMPILER_CRATE,
                    "std": list(std),
                }
            )
        )
        sdk = root / "rust" / "baml_native_rt" / "src"
        sdk.mkdir(parents=True)
        (sdk / "lib.rs").write_text("")
        (sdk.parent / "Cargo.toml").write_text('[package]\nname = "baml_native_rt"\n')
        (root / "rust" / "rust-toolchain.toml").write_text('[toolchain]\nchannel = "1.98.0"\n')

    def test_complete_layout_passes(self):
        with tempfile.TemporaryDirectory() as tmp:
            self.stage(Path(tmp), "aarch64-apple-darwin")
            tool.check(Path(tmp), "aarch64-apple-darwin")

    def test_windows_uses_lib_names(self):
        with tempfile.TemporaryDirectory() as tmp:
            self.stage(Path(tmp), "x86_64-pc-windows-msvc")
            self.assertTrue((Path(tmp) / "lib/x86_64-pc-windows-msvc/bex2_runtime.lib").is_file())
            tool.check(Path(tmp), "x86_64-pc-windows-msvc")

    def test_missing_archive_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            self.stage(Path(tmp), "aarch64-apple-darwin")
            (Path(tmp) / "lib/aarch64-apple-darwin/libstd_fs.a").unlink()
            with self.assertRaises(SystemExit):
                tool.check(Path(tmp), "aarch64-apple-darwin")

    def test_missing_boundary_library_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            self.stage(Path(tmp), "aarch64-apple-darwin")
            (Path(tmp) / "lib/aarch64-apple-darwin/libbex2_boundary.a").unlink()
            with self.assertRaises(SystemExit):
                tool.check(Path(tmp), "aarch64-apple-darwin")

    def test_musl_requires_sysroot(self):
        with tempfile.TemporaryDirectory() as tmp:
            self.stage(Path(tmp), "x86_64-unknown-linux-musl")
            with self.assertRaises(SystemExit):
                tool.check(Path(tmp), "x86_64-unknown-linux-musl")

    def test_workspace_inheritance_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            self.stage(Path(tmp), "aarch64-apple-darwin")
            (Path(tmp) / "rust/baml_native_rt/Cargo.toml").write_text("version = { workspace = true }\n")
            with self.assertRaises(SystemExit):
                tool.check(Path(tmp), "aarch64-apple-darwin")

    def stage_wasm(self, root: Path, std=("std_core", "std_http")):
        lib = root / "lib" / tool.WASM_TARGET
        lib.mkdir(parents=True)
        for crate in (tool.WASM_RUNTIME_LIB, *std):
            (lib / tool.static_lib_name(crate, tool.WASM_TARGET)).write_bytes(b"!<arch>\n")
        (lib / tool.WASM_COMPILER_FILE).write_bytes(b"\x00asm\x01\x00\x00\x00")
        (lib / "native-libs.json").write_text(
            json.dumps(
                {
                    "runtime": tool.WASM_RUNTIME_LIB,
                    "std": list(std),
                    "compiler": tool.WASM_COMPILER_FILE,
                }
            )
        )

    def test_wasm_complete_layout_passes(self):
        with tempfile.TemporaryDirectory() as tmp:
            self.stage_wasm(Path(tmp))
            tool.check(Path(tmp), tool.WASM_TARGET)

    def test_wasm_missing_or_invalid_compiler_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            self.stage_wasm(Path(tmp))
            (Path(tmp) / "lib/wasm32-unknown-unknown" / tool.WASM_COMPILER_FILE).unlink()
            with self.assertRaises(SystemExit):
                tool.check(Path(tmp), tool.WASM_TARGET)
        with tempfile.TemporaryDirectory() as tmp:
            self.stage_wasm(Path(tmp))
            (Path(tmp) / "lib/wasm32-unknown-unknown" / tool.WASM_COMPILER_FILE).write_bytes(b"notwasm")
            with self.assertRaises(SystemExit):
                tool.check(Path(tmp), tool.WASM_TARGET)

    def test_wasm_missing_runtime_or_std_archive_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            self.stage_wasm(Path(tmp))
            (Path(tmp) / "lib/wasm32-unknown-unknown/libbex2_wasm_runtime.a").unlink()
            with self.assertRaises(SystemExit):
                tool.check(Path(tmp), tool.WASM_TARGET)
        with tempfile.TemporaryDirectory() as tmp:
            self.stage_wasm(Path(tmp))
            (Path(tmp) / "lib/wasm32-unknown-unknown/libstd_http.a").unlink()
            with self.assertRaises(SystemExit):
                tool.check(Path(tmp), tool.WASM_TARGET)

    def test_wasm_empty_archive_or_symlink_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            self.stage_wasm(Path(tmp))
            (Path(tmp) / "lib/wasm32-unknown-unknown/libbex2_wasm_runtime.a").write_bytes(b"")
            with self.assertRaises(SystemExit):
                tool.check(Path(tmp), tool.WASM_TARGET)
        with tempfile.TemporaryDirectory() as tmp:
            self.stage_wasm(Path(tmp))
            (Path(tmp) / "lib/wasm32-unknown-unknown/link.a").symlink_to("libstd_core.a")
            with self.assertRaises(SystemExit):
                tool.check(Path(tmp), tool.WASM_TARGET)


class BuildLibsTests(unittest.TestCase):
    def test_runtime_and_boundary_are_built_apart(self):
        packages = {
            name: package(name, "/w", crate_types=("rlib", "staticlib"))
            for name in ("bex2_runtime", "bex2_boundary", "baml_native_compiler", "std_fs")
        }
        target = "x86_64-unknown-linux-gnu"
        commands = []
        with tempfile.TemporaryDirectory() as tmp:
            built = Path(tmp) / "target" / target / "release"
            built.mkdir(parents=True)
            for name in packages:
                (built / tool.static_lib_name(name, target)).write_bytes(ARCHIVE)
            with (
                mock.patch.object(tool, "cargo_metadata", return_value={}),
                mock.patch.object(tool, "workspace_packages", return_value=packages),
                mock.patch.object(tool, "strip_debug_info"),
                mock.patch.object(tool.subprocess, "run", side_effect=lambda cmd, **_: commands.append(cmd)),
            ):
                dest = tool.build_libs(Path(tmp) / "out", target, "cargo", Path(tmp) / "target")
            self.assertTrue((dest / "libbex2_boundary.a").is_file())
        built_crates = [[cmd[i + 1] for i, arg in enumerate(cmd) if arg == "-p"] for cmd in commands]
        self.assertEqual(built_crates, [["bex2_runtime", "baml_native_compiler", "std_fs"], ["bex2_boundary"]])
        self.assertEqual([cmd[-1] for cmd in commands], ["bex2_runtime/entry", "bex2_boundary/library"])


ELF = b"\x7fELF\x02\x01\x01\0fake"
ARCHIVE = b"!<arch>\nfake"


class StripToolSelectionTests(unittest.TestCase):
    def test_prefers_target_prefixed_strip_then_llvm_strip_then_rust_objcopy(self):
        archive = Path("/tmp/libbex2_runtime.a")
        cmd, env = tool.elf_strip_command(
            archive,
            "aarch64-unknown-linux-gnu",
            which=lambda name: f"/usr/bin/{name}" if name == "aarch64-unknown-linux-gnu-strip" else None,
            find_rust_objcopy=lambda: (Path("/rust/bin/rust-objcopy"), Path("/rust/lib")),
        )
        self.assertEqual(cmd[0], "/usr/bin/aarch64-unknown-linux-gnu-strip")
        self.assertIsNone(env)

        cmd, env = tool.elf_strip_command(
            archive,
            "aarch64-unknown-linux-gnu",
            which=lambda name: "/usr/bin/llvm-strip" if name == "llvm-strip" else None,
            find_rust_objcopy=lambda: (Path("/rust/bin/rust-objcopy"), Path("/rust/lib")),
        )
        self.assertEqual(cmd[0], "/usr/bin/llvm-strip")
        self.assertIsNone(env)

        cmd, env = tool.elf_strip_command(
            archive,
            "aarch64-unknown-linux-gnu",
            which=lambda _name: None,
            find_rust_objcopy=lambda: (Path("/rust/bin/rust-objcopy"), Path("/rust/lib")),
            platform="linux",
        )
        self.assertEqual(cmd[0], "/rust/bin/rust-objcopy")
        self.assertIn("/rust/lib", env["LD_LIBRARY_PATH"])

        cmd, env = tool.elf_strip_command(
            archive,
            "aarch64-unknown-linux-gnu",
            which=lambda _name: None,
            find_rust_objcopy=lambda: (Path("/rust/bin/rust-objcopy"), Path("/rust/lib")),
            platform="darwin",
        )
        self.assertEqual(cmd[0], "/rust/bin/rust-objcopy")
        self.assertIn("/rust/lib", env["DYLD_FALLBACK_LIBRARY_PATH"])

        cmd, env = tool.elf_strip_command(
            archive,
            "x86_64-unknown-linux-gnu",
            which=lambda _name: None,
            find_rust_objcopy=lambda: None,
        )
        self.assertEqual(cmd[0], "strip")
        self.assertIsNone(env)

    def test_darwin_prefers_rust_objcopy_then_llvm_and_never_uses_apple_strip(self):
        archive = Path("/tmp/libstd_http.a")
        expected_flags = [
            "--strip-debug",
            "-R",
            "__LLVM,__bitcode",
            "-R",
            "__LLVM,__cmdline",
            str(archive),
        ]

        selected = tool.darwin_strip_command(
            archive,
            which=lambda name: f"/usr/bin/{name}",
            find_rust_objcopy=lambda: (Path("/rust/bin/rust-objcopy"), Path("/rust/lib")),
            platform="darwin",
        )
        self.assertIsNotNone(selected)
        cmd, env = selected
        self.assertEqual(cmd, ["/rust/bin/rust-objcopy", *expected_flags])
        self.assertIn("/rust/lib", env["DYLD_FALLBACK_LIBRARY_PATH"])

        selected = tool.darwin_strip_command(
            archive,
            which=lambda name: "/opt/llvm/bin/llvm-objcopy" if name == "llvm-objcopy" else None,
            find_rust_objcopy=lambda: None,
            platform="darwin",
        )
        self.assertEqual(selected, (["/opt/llvm/bin/llvm-objcopy", *expected_flags], None))

        selected = tool.darwin_strip_command(
            archive,
            which=lambda name: "/opt/llvm/bin/llvm-strip" if name == "llvm-strip" else None,
            find_rust_objcopy=lambda: None,
            platform="darwin",
        )
        self.assertEqual(selected, (["/opt/llvm/bin/llvm-strip", *expected_flags], None))

        # Apple's `/usr/bin/strip -S` corrupts arm64 `aws-lc-sys` Mach-O objects,
        # so darwin stripping must return None rather than falling back to `strip`.
        selected = tool.darwin_strip_command(
            archive,
            which=lambda name: "/usr/bin/strip" if name == "strip" else None,
            find_rust_objcopy=lambda: None,
            platform="darwin",
        )
        self.assertIsNone(selected)

    def test_strip_sysroot_debug_info_strips_only_elf_and_archives(self):
        with tempfile.TemporaryDirectory() as tmp:
            sr = Path(tmp) / "sysroot"
            sr.mkdir()
            (sr / "README.txt").write_text("not an elf\n", encoding="utf-8")
            (sr / "crt1.o").write_bytes(ELF)
            (sr / "libc.a").write_bytes(ARCHIVE)
            seen = []
            tool.strip_sysroot_debug_info(sr, "aarch64-unknown-linux-musl", stripper=lambda p, t: seen.append((p.name, t)))
            self.assertEqual(
                seen,
                [
                    ("crt1.o", "aarch64-unknown-linux-musl"),
                    ("libc.a", "aarch64-unknown-linux-musl"),
                ],
            )

    def test_check_rejects_symlinks_in_staged_layout(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            LayoutCheckTests().stage(root, "aarch64-apple-darwin")
            (root / "lib/aarch64-apple-darwin/link.a").symlink_to("libstd_fs.a")
            with self.assertRaises(SystemExit):
                tool.check(root, "aarch64-apple-darwin")


if __name__ == "__main__":
    unittest.main()
