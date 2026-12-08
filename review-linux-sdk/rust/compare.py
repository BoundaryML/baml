#!/usr/bin/env python3
"""compare.py <old prefix: old_after/<fx>> <new work dir>: the four numbers
(passed / not available / failed / not compiled) and every test whose group
changed, with the new reason."""
import json, re, sys
old_pre, new = sys.argv[1], sys.argv[2]

def groups(summary, log):
    g = {}
    for n, st in re.findall(r"^test (\S+) \.\.\. (ok|FAILED|ignored)", log, re.M):
        if st == "ok":
            g[n] = "passed"
    for n in summary["unavailable"]:
        g[n] = "not available"
    for n in summary["failed_other"]:
        g[n] = "failed"
    for n in summary.get("crashed", []):
        g[n] = "crashed (process killed)"
    for key in summary["left_out_tests"]:
        f, name = key.split("::", 1)
        if name.startswith("helper "):
            continue
        mod = f[:-3].replace("/", "_")
        g[f"{mod}::{name}"] = "not compiled"
    return g

def load(summary_path, log_path):
    s = json.load(open(summary_path)); log = open(log_path).read()
    return s, groups(s, log)

os_, og = load(old_pre + ".summary.json", old_pre + ".test.log")
ns, ng = load(new + "/summary.json", new + "/test.log")

def norm(n):  # module path inside the test binary differs by nesting only
    return n.split("::")[-1]

def counts(s, g):
    c = {k: 0 for k in ["passed", "not available", "failed", "not compiled", "crashed (process killed)"]}
    for v in g.values():
        c[v] += 1
    return c

oc, nc = counts(os_, og), counts(ns, ng)
print(f"{ns['fixture']}: old {oc['passed']} / {oc['not available']} / {oc['failed']} / {oc['not compiled']}"
      f" (+ files left out: {list(os_['left_out_files'])});"
      f" new {nc['passed']} / {nc['not available']} / {nc['failed']} / {nc['not compiled']}"
      f" (+ files left out: {list(ns['left_out_files'])}; crashed: {nc['crashed (process killed)']})")
print(f"  as the old report counted (dropped helpers included in not compiled): old {oc['passed']} / {oc['not available']} / {oc['failed']} / {len(os_['left_out_tests'])};"
      f" new {nc['passed']} / {nc['not available']} / {nc['failed']} / {len(ns['left_out_tests'])}")
oby = {norm(k): (k, v) for k, v in og.items()}
nby = {norm(k): (k, v) for k, v in ng.items()}
for t in sorted(set(oby) | set(nby)):
    o = oby.get(t, (None, "absent"))[1]; n = nby.get(t, (None, "absent"))[1]
    if o != n:
        key = nby.get(t, oby.get(t))[0]
        why = ns["reasons"].get(key, "")
        if not why:
            for k, v in ns["left_out_tests"].items():
                if k.endswith("::" + t):
                    why = v
        print(f"  {t}: {o} -> {n}  {why[:220]}")
