"""Measure ripgrep 16's non-doc tests against generated BAML, never Rust-only passes.

Usage: python3 port_rg_coverage.py path/to/baml-cli path/to/ripgrep report.json
Requires the native runtime and the port driver's pinned nightly with rustc-dev.
Run only on trusted sources. Exits nonzero until every enabled test passes.
The report distinguishes translated tests (baml), tests of the packed binary
(cli), upstream ignores, lowering blockers, build errors and test failures.
"""

import argparse
from collections import Counter
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile


def run(args, cwd, **env):
    return subprocess.run(
        args, cwd=cwd, env={**os.environ, **env}, capture_output=True,
        text=True, errors="replace",
    )


def checked(args, cwd):
    proc = run(args, cwd)
    if proc.returncode:
        raise RuntimeError(f"{args}: {proc.stderr}")
    return proc.stdout


def inventory(src):
    cargo = ["cargo", "+nightly-2026-09-11"]
    metadata = json.loads(checked(cargo + [
        "metadata", "--locked", "--no-deps", "--format-version", "1",
    ], src))
    packages = {p["id"]: p["name"] for p in metadata["packages"]}
    output = checked(cargo + [
        "test", "--locked", "--workspace", "--lib", "--bins", "--tests",
        "--no-run", "--message-format=json",
    ], src)
    for line in output.splitlines():
        artifact = json.loads(line)
        exe = artifact.get("executable")
        if not exe or not artifact["profile"]["test"]:
            continue
        target = artifact["target"]
        cases = {}
        for ignored in (False, True):
            listing = checked([exe, "--list"] + (["--ignored"] if ignored else []), src)
            for row in listing.splitlines():
                if row.endswith(": test"):
                    cases[row[:-6]] = ("ignored" if ignored else "unverified", "")
        if cases:
            yield packages[artifact["package_id"]], target["kind"][0], target["name"], exe, cases


def verify_batch(command, src, names, cases):
    """Batch compatible tests, but never let one compile error mask its siblings."""
    if not names:
        return
    with tempfile.TemporaryDirectory() as tmp:
        project = Path(tmp) / "project"
        flags = [arg for name in names for arg in ("--test-case", name)]
        proc = run(command + flags + ["--out-dir", project], src)
        if not proc.returncode:
            proc = run([command[0], "test", "--native", "--output-format", "json"], project)
            try:
                tests = json.loads(proc.stdout)["tests"]
            except (ValueError, KeyError):
                tests = []
            ids = {"root::" + name.replace("::", "."): name for name in names}
            complete = len(tests) == len(names) and {t["id"] for t in tests} == set(ids)
            if complete and (not proc.returncode or any(t["status"] != "pass" for t in tests)):
                for test in tests:
                    name = ids[test["id"]]
                    if test["status"] == "pass":
                        cases[name] = ("baml", "")
                    else:
                        cases[name] = ("failed", test["status"])
                return
        if len(names) == 1:
            cases[names[0]] = ("build-error", proc.stderr or proc.stdout)
            return
    mid = len(names) // 2
    verify_batch(command, src, names[:mid], cases)
    verify_batch(command, src, names[mid:], cases)


def verify_cli(cli, src, exe, cases):
    with tempfile.TemporaryDirectory() as tmp:
        project = Path(tmp) / "project"
        binary = Path(tmp) / "rg"
        checked([cli, "port", src, "--bin", "rg", "--function", "main", "--out-dir", project], src)
        checked([cli, "pack", "main", "--native", "-o", binary], project)
        proc = run([exe, "--test-threads", "4"], src, CARGO_BIN_EXE_rg=str(binary))
        for name, result in re.findall(r"^test (\S+) \.\.\. (ok|FAILED)$", proc.stdout, re.M):
            if name not in cases:
                raise RuntimeError(f"unknown CLI test: {name}")
            cases[name] = ("cli", "") if result == "ok" else ("failed", "CLI assertion")
        if proc.returncode:
            print(proc.stdout, proc.stderr)
            if all(status in ("cli", "ignored") for status, _ in cases.values()):
                raise RuntimeError("CLI harness exited unsuccessfully after reporting all passes")


def measure(cli, src, report):
    rows = []
    for package, kind, target, exe, cases in inventory(src):
        if (package, kind, target) == ("ripgrep", "test", "integration"):
            verify_cli(cli, src, exe, cases)
        else:
            command = [cli, "port", src, "-p", package, "--tests"]
            if kind in ("test", "bin"):
                command += ["--test-target" if kind == "test" else "--bin", target]
            probe = checked(command + ["--probe-tests"], src)
            lines = probe.splitlines()
            results = dict(row.split("\t", 1) for row in lines)
            if len(lines) != len(results) or results.keys() != cases.keys():
                raise RuntimeError(f"{package}/{target}: test inventory differs: {results.keys() ^ cases.keys()}")
            ready = []
            for name, reason in results.items():
                if cases[name][0] != "ignored":
                    if reason:
                        cases[name] = ("blocked", reason)
                    else:
                        ready.append(name)
            verify_batch(command, src, ready, cases)
        print(f"{package}/{target}: {dict(Counter(s for s, _ in cases.values()))}", flush=True)
        for name, (status, reason) in cases.items():
            rows.append(dict(package=package, kind=kind, target=target, test=name,
                             status=status, reason=reason))
    report.write_text(json.dumps(rows, indent=2) + "\n")
    totals = Counter(row["status"] for row in rows)
    passed = totals["baml"] + totals["cli"]
    enabled = len(rows) - totals["ignored"]
    if not enabled:
        raise RuntimeError("no enabled tests")
    print(f"{passed}/{enabled} enabled ({passed / enabled:.2%}); "
          f"{passed}/{len(rows)} listed ({passed / len(rows):.2%}); {totals['ignored']} ignored")
    blockers = Counter(row["reason"].split("unsupported ")[-1] for row in rows if row["status"] == "blocked")
    for reason, n in blockers.most_common(10):
        print(f"{n:4}  {reason}")
    return passed == enabled


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path)
    parser.add_argument("src", type=Path)
    parser.add_argument("report", type=Path)
    args = parser.parse_args()
    os.environ.update(BAML_CLI_ALLOW_DIRECT="1", BAML_TELEMETRY="off")
    os.environ.pop("RIPGREP_CONFIG_PATH", None)
    raise SystemExit(0 if measure(args.cli.resolve(), args.src.resolve(), args.report) else 1)
