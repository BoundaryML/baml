from __future__ import annotations

import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import unittest
import zipfile

from baml_language.wrapper_tests.release_artifacts import candidates_from_archives
from scripts.baml_release_platforms import (
    DEFAULT_PLATFORMS,
    expected_wrapper_assets,
    load_wrapper_targets,
    verify_wrapper_artifacts,
)


ROOT = Path(__file__).resolve().parents[2]
VERSION = tomllib.loads((ROOT / "baml_language/wrapper/baml.toml").read_text())["package"]["version"]


class WrapperReleasePackingTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.toolchains = self.root / "toolchains"
        self.output = self.root / "published"
        self.environment = {
            **os.environ,
            "BAML_WRAPPER_BOUNDARY_API_KEY": "test-release-key",
            "BAML_WRAPPER_BCS_PROJECT": "test-org/wrapper",
            "BAML_WRAPPER_BCS_ENVIRONMENT": "Test",
        }
        for target in load_wrapper_targets():
            directory = self.toolchains / f"toolchain-{target.triple}/unpacked/bin"
            directory.mkdir(parents=True)
            (directory / f"baml-pack-host{target.executable_suffix}").write_text(target.triple)
        cli = self.toolchains / "toolchain-x86_64-unknown-linux-gnu/unpacked/bin/baml-cli"
        # Exercise the real wrapper builder, archive writer, and Linux ELF
        # layout gate, substituting only the compiler so every target can be
        # checked without executing foreign code.
        cli.write_text(
            f"#!{sys.executable}\n"
            "import json, os, pathlib, struct, sys, tomllib\n"
            "def synthetic_elf(payload: bytes, align: int, overlap: bool) -> bytes:\n"
            "    ehdr_sz, phent_sz, phnum = 64, 56, 3\n"
            "    rw_off, rw_vaddr = 0x1000, align + 0x1000\n"
            "    rw_filesz, rw_memsz = 0x400, 0x3dd8\n"
            "    note_align = 0x1000 if overlap else align\n"
            "    bss_end = rw_vaddr + rw_memsz\n"
            "    note_vaddr = (bss_end + note_align - 1) & ~(note_align - 1)\n"
            "    note_off = note_vaddr\n"
            "    buf = bytearray(note_off + len(payload))\n"
            "    buf[0:4] = b'\\x7fELF'\n"
            "    buf[4], buf[5], buf[6] = 2, 1, 1\n"
            "    struct.pack_into('<HHIQQQ', buf, 16, 3, 183, 1, 0x1000, ehdr_sz, 0)\n"
            "    struct.pack_into('<HHHHHH', buf, 52, ehdr_sz, phent_sz, phnum, 0, 0, 0)\n"
            "    phdrs = [\n"
            "        (1, 5, 0, 0, 0, rw_off, rw_off, align),\n"
            "        (1, 6, rw_off, rw_vaddr, rw_vaddr, rw_filesz, rw_memsz, align),\n"
            "        (1, 4, note_off, note_vaddr, note_vaddr, len(payload), len(payload), note_align),\n"
            "    ]\n"
            "    for idx, entry in enumerate(phdrs):\n"
            "        struct.pack_into('<IIQQQQQQ', buf, ehdr_sz + idx * phent_sz, *entry)\n"
            "    buf[note_off:note_off + len(payload)] = payload\n"
            "    return bytes(buf)\n"
            "args = sys.argv[1:]\n"
            "assert args[:2] == ['build', '--vm'] and '--embed-telemetry' in args\n"
            "project = pathlib.Path(args[args.index('--project-dir') + 1])\n"
            "manifest = tomllib.loads((project / 'baml.toml').read_text())\n"
            "target = args[args.index('--target') + 1]\n"
            "host = pathlib.Path(args[args.index('--host-binary') + 1])\n"
            "assert host.read_text() == target\n"
            "payload = dict(target=target, version=manifest['package']['version'], project=manifest['boundary']['project'],\n"
            "    environment=manifest['telemetry']['build']['embed_telemetry_env'],\n"
            "    key_variable=manifest['telemetry']['build']['embed_telemetry_api_key_from_env_var'],\n"
            "    source=(project / 'baml_src/build.baml').read_text())\n"
            "raw_payload = json.dumps(payload).encode()\n"
            "out_path = pathlib.Path(args[args.index('--output') + 1])\n"
            "if 'linux' in target and os.environ.get('TEST_NON_ELF_TARGET') != target:\n"
            "    align = 0x10000 if target.startswith('aarch64-') else 0x1000\n"
            "    overlap = os.environ.get('TEST_OVERLAP_TARGET') == target\n"
            "    out_path.write_bytes(synthetic_elf(raw_payload, align, overlap))\n"
            "else:\n"
            "    out_path.write_bytes(raw_payload)\n"
        )
        cli.chmod(0o755)

    def pack(self, *, check=True, version=VERSION):
        return subprocess.run(
            [sys.executable, ROOT / "scripts/baml-pack-wrapper-release",
             "--toolchains", self.toolchains, "--out", self.output, "--version", version],
            env=self.environment, capture_output=True, text=True, check=check,
        )

    def test_packs_all_canonical_archives_with_correct_hosts_and_variants(self):
        self.pack()
        self.assertEqual(
            {path.name for path in self.output.iterdir()},
            set(expected_wrapper_assets(VERSION)),
        )
        for target in load_wrapper_targets():
            for variant in target.variants:
                archive = self.output / target.asset_name(VERSION, variant)
                binary_name = f"bin/baml{target.executable_suffix}"
                with self.subTest(archive=archive.name):
                    if archive.suffix == ".zip":
                        with zipfile.ZipFile(archive) as source:
                            self.assertEqual(set(source.namelist()), {binary_name, "LICENSE"})
                            binary = source.read(binary_name)
                            license_text = source.read("LICENSE")
                    else:
                        with tarfile.open(archive) as source:
                            binary_info = source.getmember(f"./{binary_name}")
                            self.assertEqual(binary_info.mode & 0o777, 0o755)
                            binary = source.extractfile(binary_info).read()
                            license_text = source.extractfile("./LICENSE").read()
                    if target.os == "linux":
                        self.assertTrue(binary.startswith(b"\x7fELF"))
                        (e_phoff,) = struct.unpack_from("<Q", binary, 0x20)
                        e_phentsize, e_phnum = struct.unpack_from("<HH", binary, 0x36)
                        last_phdr = e_phoff + (e_phnum - 1) * e_phentsize
                        _, _, p_offset, _, _, p_filesz, _, _ = struct.unpack_from(
                            "<IIQQQQQQ", binary, last_phdr
                        )
                        payload = json.loads(binary[p_offset : p_offset + p_filesz])
                    else:
                        payload = json.loads(binary)
                    self.assertEqual(payload["target"], target.triple)
                    self.assertEqual(payload["project"], "test-org/wrapper")
                    self.assertEqual(payload["environment"], "Test")
                    self.assertEqual(payload["key_variable"], "BAML_WRAPPER_BOUNDARY_API_KEY")
                    self.assertEqual(payload["version"], VERSION)
                    self.assertNotIn("wrapper_version", payload["source"])
                    enabled = "true" if variant == "self-update" else "false"
                    self.assertIn(f"function self_update_enabled() -> bool {{\n    {enabled}\n}}", payload["source"])
                    self.assertEqual(license_text, (ROOT / "LICENSE").read_bytes())

    def test_version_tool_updates_only_the_manifest_package_version(self):
        scripts = self.root / "scripts"
        scripts.mkdir()
        tool = scripts / "baml-wrapper-version"
        tool.write_bytes((ROOT / "scripts/baml-wrapper-version").read_bytes())
        wrapper = self.root / "baml_language/wrapper"
        wrapper.mkdir(parents=True)
        manifest = wrapper / "baml.toml"
        original = '[package]\nname = "wrapper"\nversion = "1.2.3"\n[boundary]\nproject = "org/wrapper"\n'
        manifest.write_text(original)
        release = wrapper / "release.toml"
        release.write_text('[posthog]\nhost = "https://example.invalid"\n')
        subprocess.run([sys.executable, tool, "bump", "--patch"], check=True)
        self.assertEqual(manifest.read_text(), original.replace('"1.2.3"', '"1.2.4"'))
        self.assertEqual(release.read_text(), '[posthog]\nhost = "https://example.invalid"\n')

    def test_mismatched_release_version_fails_before_packing(self):
        result = self.pack(check=False, version="99.98.97")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("release version must match wrapper/baml.toml package.version", result.stderr)
        self.assertFalse(self.output.exists())

    def test_missing_host_fails_before_producing_any_archives(self):
        host = next(self.toolchains.rglob("baml-pack-host.exe"))
        host.unlink()
        result = self.pack(check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Missing release toolchain executable", result.stderr)
        self.assertFalse(self.output.exists())

    def test_missing_release_configuration_fails_before_packing(self):
        self.environment["BAML_WRAPPER_BCS_PROJECT"] = " "
        result = self.pack(check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Missing wrapper BCS release configuration: BAML_WRAPPER_BCS_PROJECT", result.stderr)
        self.assertFalse(self.output.exists())

    def test_release_tests_stage_the_canonical_archives(self):
        self.pack()
        platform = next(
            target for target in json.loads(DEFAULT_PLATFORMS.read_text())["targets"]
            if target["triple"] == "x86_64-pc-windows-msvc"
        )
        staged = self.root / "staged"
        staged.mkdir()
        candidates = candidates_from_archives(self.root, staged, platform, VERSION)
        self.assertEqual({entry["label"] for entry in candidates}, {"baml", "baml-no-self-update"})
        for entry in candidates:
            binary = Path(entry["command"][0]).read_bytes()
            self.assertEqual(json.loads(binary)["target"], platform["triple"])
        canonical = self.output / f"baml-wrapper-{VERSION}-{platform['triple']}.zip"
        canonical.unlink()
        with self.assertRaisesRegex(ValueError, "expected exactly one baml-wrapper-.*found 0"):
            candidates_from_archives(self.root, staged, platform, VERSION)

    def test_publishing_verifier_rejects_unexpected_archives(self):
        self.pack()
        archive = next(self.output.iterdir())
        archive.rename(archive.with_name(archive.name.replace("baml-wrapper-", "baml-wrapper-other-", 1)))
        with self.assertRaisesRegex(SystemExit, "wrapper artifact mismatch missing=.*extra=.*other"):
            verify_wrapper_artifacts(self.output, VERSION)

    def test_release_gate_rejects_overlapping_aarch64_elf_pt_load_segments(self):
        self.environment["TEST_OVERLAP_TARGET"] = "aarch64-unknown-linux-gnu"
        result = self.pack(check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(f"baml-wrapper-{VERSION}-aarch64-unknown-linux-gnu.tar.gz:bin/baml", result.stderr)
        self.assertIn("overlaps", result.stderr)
        self.assertIn("0x10000", result.stderr)

    def test_release_gate_rejects_non_elf_linux_archive(self):
        self.environment["TEST_NON_ELF_TARGET"] = "x86_64-unknown-linux-gnu"
        result = self.pack(check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(f"baml-wrapper-{VERSION}-x86_64-unknown-linux-gnu.tar.gz:bin/baml", result.stderr)
        self.assertIn("expected a 64-bit ELF binary", result.stderr)


if __name__ == "__main__":
    unittest.main()
