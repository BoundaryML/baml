from __future__ import annotations

import re
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))

import baml_cross_link as matrix

WORKFLOW = ROOT / ".github" / "workflows" / "verify2-native-toolchain.reusable.yaml"
LINUX = "x86_64-unknown-linux-gnu"


class CleanHostTests(unittest.TestCase):
    def test_strace_separates_what_ran_from_what_was_missing(self):
        trace = matrix.parse_strace(
            "\n".join(
                [
                    '10 execve("/home/bin/baml", ["baml"], 0x1 /* 9 vars */) = 0',
                    '10 openat(AT_FDCWD, "/lib/x86_64-linux-gnu/libc.so.6", O_RDONLY|O_CLOEXEC) = 3',
                    '11 execve("/bin/cc", ["cc"], 0x1 /* 9 vars */) = -1 ENOENT (No such file or directory)',
                    '11 execve("/usr/bin/cc", ["cc"], 0x1 /* 9 vars */ <unfinished ...>',
                    '12 openat(AT_FDCWD, "/usr/lib/crt1.o", O_RDONLY <unfinished ...>',
                    "11 <... execve resumed>) = 0",
                    "12 <... openat resumed>) = 4",
                    '12 openat(AT_FDCWD, "/usr/lib/libm.so", O_RDONLY) = 5',
                    '12 openat(AT_FDCWD, "/usr/lib/libz.a", O_RDONLY) = -1 ENOENT (No such file or directory)',
                ]
            )
        )
        self.assertEqual(trace["executed"], ["/home/bin/baml", "/usr/bin/cc"])
        self.assertEqual(trace["attempted"], ["/bin/cc"])
        self.assertEqual(trace["opened"], ["/usr/lib/crt1.o", "/usr/lib/libm.so"])

    def test_a_call_that_never_returned_counts_as_made(self):
        trace = matrix.parse_strace('7 execve("/usr/bin/cc", ["cc"], 0x1 <unfinished ...>')
        self.assertEqual(trace["executed"], ["/usr/bin/cc"])

    def test_only_paths_outside_the_toolchain_are_strays(self):
        paths = ["/w/home/bin/baml", "/w/home-other/bin/cc", "/usr/bin/cc", "relative.o"]
        self.assertEqual(matrix.outside(paths, ["/w/home"]), ["/w/home-other/bin/cc", "/usr/bin/cc"])

    def test_windows_events_follow_only_the_builds_own_children(self):
        events = [
            {"pid": 5, "parent": 1, "program": "baml.exe"},
            {"pid": 6, "parent": 5, "program": "baml-cli.exe"},
            {"pid": 7, "parent": 2, "program": "unrelated.exe"},
            {"pid": 8, "parent": 6, "program": "link.exe"},
        ]
        self.assertEqual(matrix.descendants(events, 5), ["baml-cli.exe", "baml.exe", "link.exe"])

    def test_windows_device_paths_become_drive_paths(self):
        devices = {r"\Device\HarddiskVolume5": "D:", r"\Device\HarddiskVolume50": "E:"}
        self.assertEqual(matrix.drive_path(r"\Device\HarddiskVolume50\w\baml.exe", devices), r"E:\w\baml.exe")
        self.assertEqual(matrix.drive_path(r"C:\VS\link.exe", devices), r"C:\VS\link.exe")


class BinaryTests(unittest.TestCase):
    def test_headers_name_the_target(self):
        elf = b"\x7fELF".ljust(18, b"\0") + struct.pack("<H", 0xB7) + b"\0" * 8
        self.assertEqual(matrix.binary_target(elf + b"/lib/ld-linux-aarch64.so.1\0"), "aarch64-unknown-linux-gnu")
        self.assertEqual(matrix.binary_target(elf), "aarch64-unknown-linux-other")
        macho = b"\xcf\xfa\xed\xfe" + struct.pack("<I", 0x01000007) + b"\0" * 24
        self.assertEqual(matrix.binary_target(macho), "x86_64-apple-darwin")
        pe = b"MZ".ljust(0x3C, b"\0") + struct.pack("<I", 0x40) + b"PE\0\0" + struct.pack("<H", 0xAA64)
        self.assertEqual(matrix.binary_target(pe), "aarch64-pc-windows-msvc")
        self.assertEqual(matrix.binary_target(b"#!/bin/sh"), "not a known executable")

    def test_redistributable_dlls_are_found_and_windows_ones_are_not(self):
        data = b"\0VCRUNTIME140.dll\0KERNEL32.dll\0vcruntime140_1.dll\0ucrtbase.dll\0"
        self.assertEqual(matrix.redistributables(data), ["VCRUNTIME140.DLL", "VCRUNTIME140_1.DLL"])


class SignatureTests(unittest.TestCase):
    def problem(self, target, code, message):
        done = subprocess.CompletedProcess([], code, "", f"/w/pure: {message}\n")
        with mock.patch.object(matrix.subprocess, "run", return_value=done):
            return matrix.signature_problem(Path("/w/pure"), target)

    def test_only_intel_programs_may_be_unsigned(self):
        unsigned = "code object is not signed at all\nIn architecture: x86_64"
        self.assertEqual(self.problem("x86_64-apple-darwin", 1, unsigned), "")
        self.assertIn("not signed at all", self.problem("aarch64-apple-darwin", 1, unsigned))
        self.assertEqual(self.problem("aarch64-apple-darwin", 0, ""), "")

    def test_a_broken_signature_fails_on_both(self):
        for target in ("x86_64-apple-darwin", "aarch64-apple-darwin"):
            self.assertIn(
                "invalid signature", self.problem(target, 1, "invalid signature (code or signature modified)")
            )


class SummaryTests(unittest.TestCase):
    def summarize(self, change=None):
        """The summary of a matrix where every pair passes, after `change` has
        edited the {host: build} and {target: run} reports."""
        builds = {}
        runs = {target: {"target": target, "environments": {}, "runs": []} for target in matrix.TARGETS}
        for host in matrix.HOSTS.values():
            entries = []
            for target in matrix.TARGETS:
                for program in matrix.PROGRAMS:
                    sha = f"{host}/{target}/{program}"
                    entries.append(
                        {
                            "target": target,
                            "program": program,
                            "built": True,
                            "clean": True,
                            "exit": 0,
                            "output": "",
                            "outside_toolchain": [],
                            "needs_redistributable": [],
                            "sha256": sha,
                        }
                    )
                    for name in matrix.RUN_ENVIRONMENTS[target]:
                        run = {"host": host, "program": program, "sha256": sha, "environment": name}
                        runs[target]["runs"].append({**run, "ok": True, "problem": ""})
            clean_host = {"watch": "watched"}
            about = {"host": host, "version": "1", "wrapper": "w", "system": "s", "clean_host": clean_host}
            about["install"] = {"ok": True, "output": ""}
            builds[host] = {**about, "builds": entries}
        if change:
            change(builds, runs)
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            for host, report in builds.items():
                matrix.write_json(root / host / "cross-link-build.json", report)
            for target, report in runs.items():
                matrix.write_json(root / "runs" / f"cross-link-run-{target}.json", report)
            return matrix.summarize(root)

    def statuses(self, change):
        summary = self.summarize(change)
        odd = {(p["host"], p["target"]): p["status"] for p in summary["pairs"] if p["status"] != "pass"}
        self.assertEqual(summary["passed"], 18 - len(odd))
        return odd

    def test_every_pair_passes(self):
        summary = self.summarize()
        self.assertEqual((summary["passed"], summary["total"]), (18, 18))
        self.assertIn("18 of 18 pairs pass", matrix.markdown(summary))

    def test_a_linked_binary_nobody_ran_is_not_a_pass(self):
        def change(_, runs):
            del runs["aarch64-pc-windows-msvc"]

        odd = self.statuses(change)
        self.assertEqual(odd, {(h, "aarch64-pc-windows-msvc"): "not_executed" for h in matrix.HOSTS.values()})

    def test_linux_must_run_on_the_oldest_glibc_too(self):
        def change(_, runs):
            runs[LINUX]["runs"] = [r for r in runs[LINUX]["runs"] if r["environment"] != "centos:7"]

        self.assertEqual(set(self.statuses(change).values()), {"not_executed"})

    def test_a_run_of_another_binary_does_not_count(self):
        def change(builds, _):
            builds[LINUX]["builds"][0]["sha256"] = "rebuilt"

        self.assertEqual(self.statuses(change), {(LINUX, matrix.TARGETS[0]): "not_executed"})

    def test_a_build_that_used_a_host_compiler_does_not_count(self):
        def change(builds, _):
            builds[LINUX]["builds"][1].update(clean=False, outside_toolchain=["/usr/bin/cc"])

        self.assertEqual(self.statuses(change), {(LINUX, matrix.TARGETS[0]): "not_clean"})

    def test_nothing_passes_from_a_host_the_installer_failed_on(self):
        def change(builds, _):
            builds[LINUX]["install"] = {"ok": False, "output": "error: no wrapper"}

        self.assertEqual(self.statuses(change), {(LINUX, t): "install_failed" for t in matrix.TARGETS})
        self.assertIn("error: no wrapper", matrix.markdown(self.summarize(change)))

    def test_failures_are_reported_with_their_own_words(self):
        def change(builds, runs):
            crash = "Compiling\n\nthread 'main' (1) panicked at backend.rs:1:\nnot implemented: X\nnote: more"
            builds[LINUX]["builds"][0].update(built=False, exit=101, output=crash)
            wrong = runs["x86_64-apple-darwin"]["runs"][0]
            wrong.update(ok=False, problem="exit 1")

        summary = self.summarize(change)
        table = matrix.markdown(summary)
        self.assertIn("(pure): thread 'main' panicked at backend.rs:1: not implemented: X", table)
        self.assertIn("(pure): native: exit 1", table)
        self.assertEqual(summary["passed"], 16)

    def test_a_host_that_reported_nothing_is_missing(self):
        def change(builds, _):
            del builds["x86_64-pc-windows-msvc"]

        odd = self.statuses(change)
        self.assertEqual(set(odd.values()), {"missing"})
        self.assertEqual(len(odd), 6)


class WorkflowTests(unittest.TestCase):
    def test_every_host_and_target_has_a_job(self):
        text = WORKFLOW.read_text(encoding="utf-8")
        build = text.split("\n  cross-link-build:")[1].split("\n  cross-link-run:")
        run = build[1].split("\n  cross-link-summary:")[0]
        self.assertEqual(dict(re.findall(r"system: (\w+), host: ([\w-]+)", build[0])), matrix.HOSTS)
        self.assertEqual(re.findall(r"\{ target: ([\w-]+)", run), matrix.TARGETS)
        self.assertEqual(sorted(matrix.RUN_ENVIRONMENTS), sorted(matrix.TARGETS))


if __name__ == "__main__":
    unittest.main()
