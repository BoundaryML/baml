"""Summarises a results.jsonl: passed / not available / failed (+ skipped, xfail,
collection errors), the not-available tests by reason group, and the failures.
usage: classify.py <results.jsonl> [--list]"""
import collections, json, re, sys

recs = [json.loads(l) for l in open(sys.argv[1])]
final = {}
for r in recs:
    final[r["test"]] = r          # the last record of a test wins (call after setup)
by = collections.defaultdict(list)
for t, r in final.items():
    by[r["status"]].append(r)

def group(why):
    w = why
    # A function type that is not exact names no cause; the fixture's own
    # names tell: json callbacks and nested function values.
    if "function type must be exact" in w:
        return "json (recursive alias)" if "json" in w else "function values in other positions"
    if re.search(r"type parameter|generic class|is generic", w): return "generics"
    if re.search(r"not package|project's own functions", w): return "functions of other packages"
    if re.search(r"recursive alias", w):
        return "json (recursive alias)" if "baml.json.json" in w else "other recursive aliases"
    if re.search(r"media|BamlImage|BamlPdf|BamlAudio|BamlVideo", w): return "media"
    if re.search(r"LLM", w): return "LLM functions"
    if re.search(r"not export|does not export|not a function of this program|pack left it out|did not compile natively", w): return "not in the library"
    if re.search(r"function value|function type|optional param|named", w): return "function values in other positions"
    return "other: " + w[:120]

def fn_of(why):
    m = re.search(r"`([^`]+)`", why)
    return m.group(1) if m else "?"

passed = len(by["passed"]); unav = len(by["unavailable"]); failed = len(by["failed"])
print(f"passed {passed} / not available {unav} / failed {failed}  "
      f"(skipped {len(by['skipped'])}, xfail {len(by['xfail'])}, collection errors {len(by['collection_error'])})")
g = collections.defaultdict(list)
for r in by["unavailable"]:
    g[group(r["why"])].append(r)
for k, rs in sorted(g.items(), key=lambda x: -len(x[1])):
    fns = collections.Counter(fn_of(r["why"]) for r in rs)
    print(f"  {k}: {len(rs)}  " + ", ".join(f"{f} ({n})" for f, n in fns.most_common(8)))
if "--list" in sys.argv:
    for st in ("failed", "collection_error", "skipped", "xfail"):
        for r in by[st]:
            print(f"{st}: {r['test']} :: {r['why'][-300:]!r}")
    for r in by["unavailable"]:
        print(f"unavailable: {r['test']} :: {group(r['why'])} :: {r['why'][:200]}")
