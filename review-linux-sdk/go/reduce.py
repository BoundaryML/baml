"""Item-by-item reducer: the largest part of a fixture that `baml pack --native
--shared` accepts. Usage: reduce.py <fixture baml_src> <out project dir>
Pass 1: top-level entries (dirs, files). Pass 2: files of rejected dirs.
Pass 3: each rejected file item by item (types first, then functions)."""
import os, re, shutil, subprocess, sys
src, out = sys.argv[1], sys.argv[2]
PACK = os.path.join(os.path.dirname(os.path.abspath(__file__)), "pack.sh")
tmp = out + ".try"

def files_of(rel):
    p = os.path.join(src, rel)
    if os.path.isfile(p): return [rel]
    return sorted(os.path.relpath(os.path.join(dp, f), src) for dp, _, fs in os.walk(p) for f in fs if f.endswith(".baml"))

def text(f, edits):
    return edits[f] if f in edits else open(os.path.join(src, f)).read()

def try_pack(files, edits):
    shutil.rmtree(tmp, ignore_errors=True)
    for f in files:
        d = os.path.join(tmp, "baml_src", os.path.dirname(f)); os.makedirs(d, exist_ok=True)
        open(os.path.join(tmp, "baml_src", f), "w").write(text(f, edits))
    open(os.path.join(tmp, "baml.toml"), "w").write('[package]\nname = "reduced"\n')
    r = subprocess.run([PACK, tmp, os.path.join(tmp, "lib.so")], capture_output=True, text=True)
    err = [l for l in (r.stdout + r.stderr).splitlines() if l.startswith("error")]
    return r.returncode == 0, (err[0] if err else (r.stdout + r.stderr)[-300:])

def items(body):
    """(name, kind, text) for each top-level item; comments/blank lines stick to the next item."""
    lines = body.split("\n"); res = []; cur = []; i = 0
    while i < len(lines):
        l = lines[i]
        m = re.match(r"^(?:\w+\s+)*?(class|enum|function|type|interface|client|test|template_string|retry_policy|generator)\b\s*([\w.]*)", l)
        if m and not l.startswith((" ", "\t", "}", "//")):
            block = cur + [l]; cur = []
            depth = l.count("{") - l.count("}")
            opened = "{" in l
            i += 1
            while i < len(lines) and (depth > 0 or (not opened and m.group(1) != "type")):
                block.append(lines[i]); depth += lines[i].count("{") - lines[i].count("}")
                if "{" in lines[i]: opened = True
                i += 1
                if opened and depth <= 0: break
            res.append((m.group(2), m.group(1), "\n".join(block)))
            continue
        cur.append(l); i += 1
    if cur: res.append(("", "trailer", "\n".join(cur)))
    return res

edits, removed = {}, []
top = sorted(os.listdir(src), key=lambda e: (e != "main.baml", not e.endswith(".baml"), e))
kept, rejected_dirs, rejected_files = [], [], []
for e in top:
    ok, err = try_pack(kept + files_of(e), edits)
    print(("KEEP " if ok else "DROP ") + e + ("" if ok else "  " + err[:200]), flush=True)
    if ok: kept += files_of(e)
    elif os.path.isdir(os.path.join(src, e)): rejected_dirs.append(e)
    else: rejected_files.append(e)
for d in rejected_dirs:
    for f in files_of(d):
        ok, err = try_pack(kept + [f], edits)
        print(("KEEP " if ok else "DROP ") + f + ("" if ok else "  " + err[:200]), flush=True)
        if ok: kept.append(f)
        else: rejected_files.append(f)
for f in rejected_files:
    its = items(text(f, edits))
    order = [x for x in its if x[1] != "function"] + [x for x in its if x[1] == "function"]
    chosen = []
    for it in order:
        trial = chosen + [it]
        body = "\n\n".join(x[2] for x in its if x in trial)
        ok, err = try_pack(kept + [f], {**edits, f: body})
        if ok: chosen = trial
        else: removed.append((f, it[0] or it[1])); print(f"  drop {f}:{it[0]} ({it[1]})  {err[:160]}", flush=True)
    if chosen:
        edits[f] = "\n\n".join(x[2] for x in its if x in chosen); kept.append(f)
        print(f"KEEP {f} with {len(chosen)}/{len(its)} items", flush=True)
    else:
        print(f"DROP {f} (no item packs)", flush=True)
ok, err = try_pack(kept, edits)
assert ok, err
shutil.rmtree(out, ignore_errors=True); shutil.move(tmp, out)
open(os.path.join(out, "REMOVED.txt"), "w").write("".join(f"{f}\t{g}\n" for f, g in removed))
print("KEPT", len(kept), "files; removed items:", len(removed))
