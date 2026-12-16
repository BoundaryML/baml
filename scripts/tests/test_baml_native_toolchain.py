from __future__ import annotations

import importlib.machinery
import importlib.util
import json
import tempfile
import unittest
from pathlib import Path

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
        for crate in ("bex2_runtime", *std):
            (lib / tool.static_lib_name(crate, target)).write_bytes(b"!<arch>\n")
        (lib / "native-libs.json").write_text(
            json.dumps({"runtime": "bex2_runtime", "std": list(std)})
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


ELF = b"\x7fELF\x02\x01\x01\0fake"
ARCHIVE = b"!<arch>\nfake"


class FakeCrossEnv:
    """A cross gcc whose sysroot is /sysroot, mimicking glibc 2.17's layout."""

    def __init__(self, omit=()):
        script = "/* GNU ld script\n   Use the shared library.  */\n"
        self.files = {
            "/sysroot/usr/lib64/Scrt1.o": ELF,
            "/sysroot/usr/lib64/crt1.o": ELF,
            "/sysroot/usr/lib64/crti.o": ELF,
            "/sysroot/usr/lib64/crtn.o": ELF,
            "/gcc/crtbeginS.o": ELF,
            "/gcc/crtendS.o": ELF,
            "/gcc/libgcc.a": ARCHIVE,
            "/sysroot/usr/lib64/libc.so": (
                script
                + "OUTPUT_FORMAT(elf64-x86-64)\n"
                + "GROUP ( /lib64/libc.so.6 /usr/lib64/libc_nonshared.a "
                + " AS_NEEDED ( /lib64/ld-linux-x86-64.so.2 ) )\n"
            ).encode(),
            "/sysroot/lib64/libc.so.6": ELF,
            "/sysroot/usr/lib64/libc_nonshared.a": ARCHIVE,
            "/sysroot/lib64/ld-linux-x86-64.so.2": ELF,
            "/sysroot/usr/lib64/libpthread.so": (
                script + "GROUP ( /lib64/libpthread.so.0 /usr/lib64/libpthread_nonshared.a )\n"
            ).encode(),
            "/sysroot/lib64/libpthread.so.0": ELF,
            "/sysroot/usr/lib64/libpthread_nonshared.a": ARCHIVE,
            "/sysroot/usr/lib64/libm.so": ELF,
            "/sysroot/usr/lib64/libdl.so": ELF,
            "/sysroot/usr/lib64/librt.so": ELF,
            "/gcc/libgcc_s.so": b"/* GNU ld script */\nGROUP ( libgcc_s.so.1 -lgcc )\n",
            "/gcc/libgcc_s.so.1": ELF,
        }
        self.lookup = {
            "Scrt1.o": "/sysroot/usr/lib64/Scrt1.o",
            "crt1.o": "/sysroot/usr/lib64/crt1.o",
            "crti.o": "/sysroot/usr/lib64/crti.o",
            "crtn.o": "/sysroot/usr/lib64/crtn.o",
            "crtbeginS.o": "/gcc/crtbeginS.o",
            "crtendS.o": "/gcc/crtendS.o",
            "libgcc.a": "/gcc/libgcc.a",
            "libc.so": "/sysroot/usr/lib64/libc.so",
            "libpthread.so": "/sysroot/usr/lib64/libpthread.so",
            "libm.so": "/sysroot/usr/lib64/libm.so",
            "libdl.so": "/sysroot/usr/lib64/libdl.so",
            "librt.so": "/sysroot/usr/lib64/librt.so",
            "libgcc_s.so": "/gcc/libgcc_s.so",
        }
        for name in omit:
            del self.lookup[name]

    def run(self, command):
        if command[1] == "-print-sysroot":
            return "/sysroot"
        name = command[1].split("=", 1)[1]
        return self.lookup.get(name, name)

    def read(self, path):
        return self.files[path]

    def exists(self, path):
        return path in self.files


class GlibcSysrootTests(unittest.TestCase):
    def test_linker_script_operands(self):
        script = "/* GROUP ( /not/me ) */\nGROUP ( /lib64/libc.so.6 /usr/lib64/libc_nonshared.a AS_NEEDED ( /lib64/ld.so.2 ) -lgcc )"
        self.assertEqual(
            tool.linker_script_inputs(script),
            ["/lib64/libc.so.6", "/usr/lib64/libc_nonshared.a", "/lib64/ld.so.2"],
        )
        self.assertFalse(tool.is_linker_script(ELF))
        self.assertFalse(tool.is_linker_script(ARCHIVE + b"GROUP"))

    def test_stages_flat_sysroot_with_rewritten_scripts(self):
        with tempfile.TemporaryDirectory() as tmp:
            dest = Path(tmp) / "sysroot"
            tool.stage_glibc_sysroot(FakeCrossEnv(), "x86_64-unknown-linux-gnu-gcc", dest)
            libc = (dest / "libc.so").read_text()
            self.assertIn("GROUP ( libc.so.6 libc_nonshared.a  AS_NEEDED ( ld-linux-x86-64.so.2 ) )", libc)
            self.assertNotIn("/lib64", libc)
            for name in [
                "libc.so.6", "libc_nonshared.a", "ld-linux-x86-64.so.2", "libpthread.so.0",
                "libpthread_nonshared.a", "libgcc_s.so.1", "Scrt1.o", "crtbeginS.o", "libgcc.a",
            ]:
                self.assertTrue((dest / name).is_file(), name)
            self.assertIn("GROUP ( libpthread.so.0 libpthread_nonshared.a )", (dest / "libpthread.so").read_text())
            self.assertIn("GROUP ( libgcc_s.so.1 -lgcc )", (dest / "libgcc_s.so").read_text())

            target = "x86_64-unknown-linux-gnu"
            root = Path(tmp) / "tc"
            LayoutCheckTests().stage(root, target)
            dest.rename(root / "lib" / target / "sysroot")
            tool.check(root, target)

    def test_missing_required_file_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaises(SystemExit):
                tool.stage_glibc_sysroot(FakeCrossEnv(omit=["crti.o"]), "gcc", Path(tmp))

    def test_check_rejects_gnu_layout_without_sysroot(self):
        with tempfile.TemporaryDirectory() as tmp:
            LayoutCheckTests().stage(Path(tmp), "aarch64-unknown-linux-gnu")
            with self.assertRaises(SystemExit):
                tool.check(Path(tmp), "aarch64-unknown-linux-gnu")

    def test_stages_relative_linker_script_operand_via_print_file_name(self):
        # Mirrors Debian/Ubuntu multiarch GCC where `libgcc_s.so` is in
        # `/usr/lib/gcc/...` and references `libgcc_s.so.1` in `/lib/<triple>/`.
        env = FakeCrossEnv()
        del env.files["/gcc/libgcc_s.so.1"]
        env.files["/sysroot/lib/x86_64-linux-gnu/libgcc_s.so.1"] = ELF
        env.lookup["libgcc_s.so.1"] = "/sysroot/lib/x86_64-linux-gnu/libgcc_s.so.1"
        with tempfile.TemporaryDirectory() as tmp:
            dest = Path(tmp) / "sysroot"
            tool.stage_glibc_sysroot(env, "gcc", dest)
            self.assertTrue((dest / "libgcc_s.so.1").is_file())
            self.assertEqual((dest / "libgcc_s.so.1").read_bytes(), ELF)
            self.assertIn("GROUP ( libgcc_s.so.1 -lgcc )", (dest / "libgcc_s.so").read_text())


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
        )
        self.assertEqual(cmd[0], "/rust/bin/rust-objcopy")
        self.assertIn("/rust/lib", env["LD_LIBRARY_PATH"])

        cmd, env = tool.elf_strip_command(
            archive,
            "x86_64-unknown-linux-gnu",
            which=lambda _name: None,
            find_rust_objcopy=lambda: None,
        )
        self.assertEqual(cmd[0], "strip")
        self.assertIsNone(env)

    def test_strip_sysroot_debug_info_strips_only_elf_and_archives(self):
        with tempfile.TemporaryDirectory() as tmp:
            sr = Path(tmp) / "sysroot"
            sr.mkdir()
            (sr / "libc.so").write_text("GROUP ( libc.so.6 libc_nonshared.a )\n", encoding="utf-8")
            (sr / "libc.so.6").write_bytes(ELF)
            (sr / "libc_nonshared.a").write_bytes(ARCHIVE)
            seen = []
            tool.strip_sysroot_debug_info(sr, "aarch64-unknown-linux-gnu", stripper=lambda p, t: seen.append((p.name, t)))
            self.assertEqual(
                seen,
                [
                    ("libc.so.6", "aarch64-unknown-linux-gnu"),
                    ("libc_nonshared.a", "aarch64-unknown-linux-gnu"),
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
