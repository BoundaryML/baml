import json, sys, collections
res = {}
out = collections.defaultdict(list)
for line in open(sys.argv[1]):
    try: e = json.loads(line)
    except Exception: print("RAW", line.rstrip()); continue
    t = e.get("Test")
    if not t: 
        if e.get("Action") == "output": print("PKG", e["Output"].rstrip())
        continue
    if e["Action"] in ("pass","fail","skip"): res[t] = e["Action"]
    if e["Action"] == "output": out[t].append(e["Output"])
top = {t:a for t,a in res.items() if "/" not in t}
c = collections.Counter(top.values())
pruned = [l.rstrip("\n").split("\t") for l in open(sys.argv[2])] if len(sys.argv) > 2 else []
ptests = [p for p in pruned if p[1].startswith("Test")]
print(f"top-level tests: pass {c['pass']}, fail {c['fail']}, skip {c['skip']}; pruned (not compiled) tests {len(ptests)}, other pruned decls {len(pruned)-len(ptests)}")
for t,a in sorted(top.items()):
    if a == "fail":
        print("FAIL", t)
        for o in out[t][-8:]: print("   ", o.rstrip()[:300])
