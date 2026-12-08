"""Packs the largest part of a fixture project that compiles natively.

usage: reduce.py <proj dir>   (proj/baml_src, proj/baml.toml; writes proj/lib.so)
env: CLI, BOUNDARY, STD as prep.sh.

Loop: pack; on "native compilation failed: unsupported MIR in `ns.f`" remove
function `f`; on a compile error at file:line remove the top-level item
(function, class, enum, type alias) around that line. The SDK is generated
from the full fixture before this runs, so a test of a removed function sees
"not available" (not in the library). Removed items are listed in
proj/removed.txt.
"""
import os, re, subprocess, sys

proj = sys.argv[1]
src = os.path.join(proj, "baml_src")
cli, boundary, std = os.environ["CLI"], os.environ["BOUNDARY"], os.environ["STD"]
env = dict(os.environ, BAML_CLI_ALLOW_DIRECT="1", DEV_BAML_CLI_DISABLE_AGENT_DETECTION="1",
           DO_NOT_TRACK="1", BAML_TELEMETRY="off")
removed = []

def files():
    for d, _, fs in os.walk(src):
        for f in fs:
            if f.endswith(".baml"):
                yield os.path.join(d, f)

ITEM = re.compile(r"^(?:function|class|enum|type|interface|client|test|template_string)\b[^\n]*", re.M)

def item_span(text, start):
    """End offset of the item starting at `start` (brace matched, or the line for `type X = ...`)."""
    i = text.find("{", start)
    nl = text.find("\n", start)
    if text.startswith("type ", start) and (i == -1 or (nl != -1 and nl < i)):
        return nl + 1 if nl != -1 else len(text)
    depth = 0
    j = i
    while j < len(text):
        c = text[j]
        if c == "{":
            depth += 1
        elif c == "}":
            depth -= 1
            if depth == 0:
                return j + 1
        elif c == '"':
            j = text.find('"', j + 1)
        j += 1
    return len(text)

def remove_at(path, offset, why):
    text = open(path).read()
    starts = [m.start() for m in ITEM.finditer(text) if m.start() <= offset]
    if not starts:
        return False
    s = starts[-1]
    e = item_span(text, s)
    head = text[s:text.find("\n", s)]
    removed.append(f"{os.path.relpath(path, src)}: {head.strip()[:100]}  ({why})")
    open(path, "w").write(text[:s] + text[e:])
    return True

def remove_function(name, why):
    pat = re.compile(r"^function\s+" + re.escape(name) + r"\b", re.M)
    for p in files():
        t = open(p).read()
        m = pat.search(t)
        if m:
            return remove_at(p, m.start(), why)
    return False

for attempt in range(400):
    r = subprocess.run([cli, "pack", "--agent-skill-check", "off", "--native", "--shared", "--project-dir", proj,
                        "-o", os.path.join(proj, "lib.so"), "--boundary-lib", boundary, "--std-lib-dir", std],
                       capture_output=True, text=True, env=env)
    out = r.stdout + r.stderr
    if r.returncode == 0:
        open(os.path.join(proj, "removed.txt"), "w").write("\n".join(removed) + "\n")
        print(f"packed after removing {len(removed)} items")
        sys.exit(0)
    m = re.search(r"unsupported MIR in `([^`]+)`[^\n]*?: ([^\n]*)", out)
    if m:
        name = m.group(1).split(".")[-1].split("@")[0]
        if remove_function(name, "native: " + m.group(2)[:120]):
            continue
    m = re.search(r"^([\w/.\-]+\.baml):(\d+):\d+[^\n]*error[^\n]*", out, re.M)
    if m:
        path = os.path.join(proj, m.group(1)) if not os.path.isabs(m.group(1)) else m.group(1)
        if not os.path.exists(path):
            path = os.path.join(src, m.group(1).split("baml_src/", 1)[-1])
        lines = open(path).read().split("\n")
        off = sum(len(l) + 1 for l in lines[: int(m.group(2)) - 1])
        if remove_at(path, off, "compile error: " + m.group(0).split("error", 1)[-1][:120]):
            continue
    print("cannot reduce further:\n" + out[-3000:])
    sys.exit(1)
