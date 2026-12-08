#!/usr/bin/env python3
"""End-to-end run of one sdk_tests fixture on the Rust native back end.

e2e.py <fixture> <reduced baml_src> <work dir>

1. `baml generate` with `backend = "native"` (the real CLI path).
2. `baml pack --native --shared` of the same project.
3. The fixture's existing Rust test suite (the files TEST_MODS enables for the
   bridge back end) compiled against the generated crate. A test file that
   does not compile (it names a symbol the native SDK skipped, or a
   bridge-only API) is left out and reported with the first error.
4. `cargo test`, results counted per test.
"""
import json, os, re, shutil, subprocess, sys

fixture, src, work = sys.argv[1], sys.argv[2], sys.argv[3]
pack_src = sys.argv[4] if len(sys.argv) > 4 else src
# Generate from the whole fixture (functions the library lacks fail at run
# time with "the library has no function", counted as not available).
REPO = os.environ.get("E2E_REPO", os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "baml_language")))
FULL = os.environ.get("E2E_FULL") == "1"
if FULL:
    src = f"{REPO}/sdk_tests/fixtures/{fixture}/baml_src"
CLI = f"{REPO}/target/debug/baml-cli"
# The new `pack --shared` takes the boundary and std archives by flag.
PACK_LIBS = ["--boundary-lib", os.environ["BAML_BOUNDARY_LIB"], "--std-lib-dir", os.environ["BAML_NATIVE_STD_LIB_DIR"]]
# The SDK can come from another CLI (the step A one, for the before run);
# the library is always packed by the tip, so before and after share it.
GEN_CLI = os.environ.get("E2E_CLI", CLI)
NATIVE = os.environ.get("E2E_NATIVE", f"{REPO}/sdks/rust/bridge_native")
SUITES = f"{REPO}/sdk_tests/crates/rust/{fixture}/customizable"
ENV = dict(os.environ, BAML_CLI_ALLOW_DIRECT="1", DO_NOT_TRACK="1", BAML_TELEMETRY="off",
           DEV_BAML_CLI_DISABLE_AGENT_DETECTION="1")

def run(cmd, cwd, env=ENV, check=True):
    r = subprocess.run(cmd, cwd=cwd, env=env, capture_output=True, text=True)
    if check and r.returncode != 0:
        print(r.stdout[-4000:], r.stderr[-4000:])
        raise SystemExit(f"failed: {' '.join(cmd)}")
    return r

proj = os.path.join(work, "project")
shutil.rmtree(proj, ignore_errors=True)
os.makedirs(proj)
shutil.copytree(src, os.path.join(proj, "baml_src"))
open(os.path.join(proj, "baml.toml"), "w").write(f"""[package]
name = "{fixture}"

[generator.rust]
output_type = "rust"
naming_convention = "preserve-case"
backend = "native"
output_dir = "sdk"
""")
r = run([GEN_CLI, "generate", "--project-dir", proj, "--show-all-skips"], proj)
skips = [l for l in (r.stdout + r.stderr).splitlines() if "skip" in l.lower() or "native back end" in l]
open(os.path.join(work, "generate.log"), "w").write(r.stdout + r.stderr)
lib = os.path.join(work, "libbaml_sdk.so")
pproj = os.path.join(work, "packproj")
shutil.rmtree(pproj, ignore_errors=True)
os.makedirs(pproj)
shutil.copytree(pack_src, os.path.join(pproj, "baml_src"))
open(os.path.join(pproj, "baml.toml"), "w").write(f'[package]\nname = "{fixture}"\n')
r = run([CLI, "pack", "--native", "--shared", "--project-dir", pproj, "-o", lib] + PACK_LIBS, pproj)
open(os.path.join(work, "pack.log"), "w").write(r.stdout + r.stderr)

crate = os.path.join(proj, "sdk", "baml_sdk")
cargo_toml = open(os.path.join(crate, "Cargo.toml")).read()
# The CLI pins the runtime by version (it is not published yet): point it at
# the checkout, and add the test suite's dev-dependencies.
cargo_toml = re.sub(r'baml_bridge = \{ package = "baml_native", version = "[^"]*" \}',
                    f'baml_bridge = {{ package = "baml_native", path = "{NATIVE}" }}', cargo_toml)
cargo_toml += """
[dev-dependencies]
tokio = { version = "1", features = ["rt", "macros", "time", "sync", "rt-multi-thread"] }
"""
open(os.path.join(crate, "Cargo.toml"), "w").write(cargo_toml)
shutil.copytree(SUITES, os.path.join(crate, "customizable"), dirs_exist_ok=True)

rust_rs = open(f"{REPO}/sdk_tests/codegen/src/rust.rs").read()
mods = [(f, g) for fx, f, g in re.findall(r'\(\s*"(\w+)",\s*"([^"]+)",\s*Gate::(Now|Later)', rust_rs) if fx == fixture]
enabled = [f for f, g in mods if g == "Now"]
later = [f for f, g in mods if g == "Later"]
left_out = {}

def write_main(files):
    os.makedirs(os.path.join(crate, "tests"), exist_ok=True)
    lines = ["use baml_sdk as _;"]
    for f in sorted(files):
        name = f[:-3].replace("/", "_")
        lines.append(f'#[path = "../customizable/{f}"]\nmod {name};')
    open(os.path.join(crate, "tests", "main.rs"), "w").write("\n".join(lines) + "\n")

left_out_tests = {}
dropped_imports = {}

def drop_imports(path, lineno, names):
    """Removes the unresolved `names` (paths) from the `use` statement at
    `lineno`; the whole statement when a name is a module path prefix or the
    statement imports nothing else. False when the line is not a `use`."""
    lines = open(path).read().split("\n")
    start = lineno - 1
    while start > 0 and not lines[start].lstrip().startswith("use ") and not lines[start].startswith("}"):
        start -= 1
    if not lines[start].lstrip().startswith("use "):
        return False
    end = start
    while end < len(lines) and ";" not in lines[end]:
        end += 1
    stmt = "\n".join(lines[start:end + 1])
    new = stmt
    if "{" not in stmt:
        # `use a::b::C;` or `use a::b as c;`: the one name is the statement.
        new = ""
        names = names or ["?"]
    for path_name in (names if new else []):
        # The longest suffix of the path written in the statement goes
        # whole (`baml::sys::collect_garbage_sync,` inside `{...}`).
        parts = path_name.split("::")
        cut = False
        for k in range(1, len(parts) - 1):
            suffix = "::".join(parts[k:])
            if re.search(r"(?<![\w:])" + re.escape(suffix) + r"\b", new):
                new = re.sub(r"(?<![\w:])" + re.escape(suffix) + r"\b(\s+as\s+\w+)?\s*,?", "", new, count=1)
                cut = True
                break
        if cut:
            continue
        leaf = path_name.split("::")[-1]
        # A module subtree (`experimental::{...}`): only that group goes.
        m = re.search(r"(?<![\w:])" + re.escape(leaf) + r"\s*::\s*\{", new)
        if m:
            depth, j = 0, m.end() - 1
            while j < len(new):
                depth += {"{": 1, "}": -1}.get(new[j], 0)
                if depth == 0:
                    break
                j += 1
            close = j + 1
            tail = re.match(r"\s*,?", new[close:])
            new = new[:m.start()] + new[close + (tail.end() if tail else 0):]
            continue
        if re.search(r"\b" + re.escape(leaf) + r"\s*::", new) or re.match(r"^\s*use [\w:]*\b" + re.escape(leaf) + r"\s*;", new):
            new = ""
            break
        new = re.sub(r"\b" + re.escape(leaf) + r"\b(\s+as\s+\w+)?\s*,?", "", new, count=1)
    if new and not re.search(r"\{[^{}]*\w[^{}]*\}", new) and "{" in new:
        new = ""
    if not names or new == stmt:
        return False
    lines[start:end + 1] = [new]
    open(path, "w").write("\n".join(lines))
    return True

def code_of(line):
    """A line without its string and char literals and its `//` comment, so
    braces inside them do not count."""
    out, i, n = [], 0, len(line)
    while i < n:
        c = line[i]
        if c == "/" and line[i:i + 2] == "//":
            break
        if c == '"':
            i += 1
            while i < n and line[i] != '"':
                i += 2 if line[i] == "\\" else 1
            i += 1
            continue
        if c == "'" and i + 2 < n and (line[i + 2] == "'" or (line[i + 1] == "\\" and i + 3 < n and line[i + 3] == "'")):
            i += 4 if line[i + 1] == "\\" else 3
            continue
        out.append(c)
        i += 1
    return "".join(out)

def fn_spans(path):
    """Every function item in the file, at any indentation (inside `mod`
    blocks too): (first line, last line, name), the first line taking its
    doc comments and attributes, a test named by itself and any other
    function as `helper <name>`."""
    lines = open(path).read().split("\n")
    out = []
    for k, line in enumerate(lines):
        m = re.match(r"^\s*(?:pub(?:\(crate\))? )?(?:async )?fn (\w+)", line)
        if not m:
            continue
        depth, end, opened = 0, None, False
        for j in range(k, len(lines)):
            code = code_of(lines[j])
            depth += code.count("{") - code.count("}")
            opened = opened or "{" in code
            if depth == 0 and opened:
                end = j
                break
        if end is None:
            continue
        start = k
        is_test = False
        while start > 0 and re.match(r"^\s*(///|//|#\[)", lines[start - 1]):
            start -= 1
            if re.match(r"^\s*#\[(tokio::)?test", lines[start]):
                is_test = True
        out.append((start, end, m.group(1) if is_test else "helper " + m.group(1)))
    return out

def test_fn_at(path, lineno):
    """The innermost function item holding line `lineno` (1-based)."""
    i = lineno - 1
    holding = [sp for sp in fn_spans(path) if sp[0] <= i <= sp[1]]
    return min(holding, key=lambda sp: sp[1] - sp[0]) if holding else None

def item_fn_at(path, lineno):
    return None

target = os.path.join(work, "target")
cenv = dict(ENV, CARGO_TARGET_DIR=target)
files = list(enabled)
for _ in range(60):
    write_main(files)
    r = run(["cargo", "test", "--all-features", "--no-run", "--message-format", "short"], crate, cenv, check=False)
    if r.returncode == 0:
        break
    out = r.stdout + r.stderr
    bad = {}
    fn_errors = {}
    imports_dropped_now = False
    # One import edit per file per round: an edit moves the line numbers
    # the other errors of that file point at.
    edited = set()
    for line in out.splitlines():
        m = re.match(r"^(?:\./)?(?:tests/\.\./)?customizable/([^:]+\.rs):(\d+):\d+: error(.*)$", line)
        if not m or m.group(1) not in files:
            continue
        f, lineno, full = m.group(1), int(m.group(2)), m.group(3).strip()
        why = full[:200]
        if f in edited:
            continue
        on_use = re.match(r"^\s*use ", open(os.path.join(crate, "customizable", f)).read().split("\n")[lineno - 1] or "")
        if "unresolved import" in why or (on_use and why.startswith("[E0433]")):
            listed = re.search(r"unresolved imports? ((?:`[^`]+`(?:, )?)+)", full)
            names = re.findall(r"`([^`]+)`", listed.group(1)) if listed else []
            if not names and on_use:
                # `cannot find X in Y` on a `use` line: the statement goes.
                names = re.findall(r"`([^`]+)`", full)[:1]
            open(os.path.join(work, "trace.log"), "a").write(f"IMPORT {f} line {lineno} {names}\n")
            if drop_imports(os.path.join(crate, "customizable", f), lineno, names):
                dropped_imports.setdefault(f, []).extend(names)
                imports_dropped_now = True
                edited.add(f)
                fn_errors.pop(f, None)
                continue
        span = test_fn_at(os.path.join(crate, "customizable", f), lineno) or item_fn_at(
            os.path.join(crate, "customizable", f), lineno
        )
        if span:
            fn_errors.setdefault(f, {})[span] = why
        elif f not in bad:
            bad[f] = why
    if not bad and not fn_errors and not imports_dropped_now:
        print(out[-6000:])
        raise SystemExit("compile failed outside the test files")
    for f, why in bad.items():
        open(os.path.join(work, "trace.log"), "a").write(f"BAD {f} {why}\n")
        files.remove(f)
        left_out[f] = why
    for f, spans in fn_errors.items():
        if f in bad:
            continue
        path = os.path.join(crate, "customizable", f)
        lines = open(path).read().split("\n")
        # A span inside another (an inner `fn`) goes with the outer one:
        # deleting both would cut the outer at a stale end.
        outer = {sp: why for sp, why in spans.items()
                 if not any(o != sp and o[0] <= sp[0] and sp[1] <= o[1] for o in spans)}
        for (start, end, name), why in sorted(outer.items(), reverse=True):
            open(os.path.join(work, "trace.log"), "a").write(f"DEL {f} {start}-{end} {name}\n")
            del lines[start:end + 1]
            left_out_tests[f"{f}::{name}"] = why
        open(path, "w").write("\n".join(lines))
else:
    raise SystemExit("gating did not converge")

r = run(["cargo", "test", "--all-features", "--", "--test-threads", "8"], crate,
        dict(cenv, BAML_SDK_LIBRARY=lib), check=False)
out = r.stdout + r.stderr
# A test that kills the process (a crash in the library) takes the tests
# still running with it: rerun each test left without a result alone, so a
# crash costs only its own test ("crashed").
crashed = []
if "signal:" in out:
    m = re.search(r"process didn't exit successfully: `(\S+) --test-threads", out)
    if m:
        binary = m.group(1)
        listed = run([binary, "--list"], crate, dict(cenv, BAML_SDK_LIBRARY=lib), check=False).stdout
        names = re.findall(r"^(\S+): test$", listed, re.M)
        done = set(re.findall(r"^test (\S+) \.\.\. ", out, re.M))
        for name in names:
            if name in done:
                continue
            one = subprocess.run(["perl", "-e", "alarm 300; exec @ARGV", binary, "--exact", name, "--test-threads", "1"],
                                 cwd=crate, env=dict(cenv, BAML_SDK_LIBRARY=lib), capture_output=True, text=True)
            text = one.stdout + one.stderr
            out += f"\n# rerun alone: {name} (exit {one.returncode})\n" + text
            if not re.search(r"^test " + re.escape(name) + r" \.\.\. (ok|FAILED|ignored)", text, re.M):
                crashed.append(name)
open(os.path.join(work, "test.log"), "w").write(out)
results = re.findall(r"^test (\S+) \.\.\. (ok|FAILED|ignored)", out, re.M)
# Each failure's panic text: "not available" when the library lacks the
# function the test calls (the SDK was generated from the whole fixture).
reasons = {}
for name, body in re.findall(r"^---- (\S+) stdout ----\n(.*?)(?=^---- |^failures:\n\s*\n|\Z)", out, re.M | re.S):
    lines = [l for l in body.splitlines() if l.strip() and not l.startswith("note:")]
    text = " ".join(lines[1:3]) if len(lines) > 1 else " ".join(lines)
    reasons[name] = text[:400]
unavailable = [n for n, s in results if s == "FAILED" and ("has no function" in reasons.get(n, "") or "cannot be called" in reasons.get(n, "") or "not available natively" in reasons.get(n, ""))]
summary = {
    "fixture": fixture,
    "unavailable": unavailable,
    "failed_other": [n for n, s in results if s == "FAILED" and n not in unavailable],
    "crashed": crashed,
    "reasons": reasons,
    "compiled_files": sorted(files),
    "left_out_files": left_out,
    "left_out_tests": left_out_tests,
    "dropped_imports": dropped_imports,
    "later_files": later,
    "passed": sum(1 for _, s in results if s == "ok"),
    "failed": [n for n, s in results if s == "FAILED"],
    "ignored": sum(1 for _, s in results if s == "ignored"),
    "skip_lines": len(skips),
}
json.dump(summary, open(os.path.join(work, "summary.json"), "w"), indent=1)
print(json.dumps(summary, indent=1))
