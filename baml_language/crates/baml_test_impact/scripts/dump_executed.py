"""Dump, per test lambda, the user functions executed under it, located in source.

A function the compiler synthesizes without a span (a tagged-template thunk, a
client-shorthand lambda) is located at the nearest enclosing function that has
one. A file's `$init_test` registrar has no span and no parent; it runs at
registration, never under a test, and is reported as `registrar`.
"""
import json, sqlite3, sys
from collections import defaultdict
db = sqlite3.connect(sys.argv[1]); out = sys.argv[2]
rows = defaultdict(set)
for fqn, f, a, b, parent, lpath in db.execute(
    "select fqn, source_file, source_start, source_end, parent_function_key, lambda_path "
    "from function_def where package='user' and source_file is not null"):
    rows[fqn].add((f, a or 0, b or 0, parent or '', lpath or ''))

def locate(fqn, depth=0):
    """Source locations (file, offset) of fqn, through parents for empty spans."""
    found = set()
    for f, a, b, parent, _ in rows.get(fqn, ()):
        if b > a:
            found.add((f, a))
        elif parent.startswith('function:') and depth < 20:
            found |= locate(parent[len('function:'):], depth + 1)
        elif '$init_test_' in fqn or fqn.split('.')[-1].startswith('$init'):
            found.add(('registrar', 0))
        else:
            found.add(('unlocated', 0))
    return found

children = defaultdict(list); name = {}
for pid, nid, par, fn in db.execute("select process_id, node_id, parent_node_id, function_name from profile_node"):
    children[(pid, par)].append(nid); name[(pid, nid)] = fn
def is_test_lambda(fn):
    return any('$init_test_' in r[4] for r in rows.get(fn, ()))
records = []
for (pid, nid), fn in name.items():
    if fn is None or not is_test_lambda(fn): continue
    executed = set(); stack = [nid]
    while stack:
        n = stack.pop()
        for c in children[(pid, n)]:
            stack.append(c)
            cf = name[(pid, c)]
            if cf in rows:
                executed.add((cf, tuple(sorted(locate(cf)))))
            elif cf is None:
                executed.add(('<unknown>', (('unlocated', 0),)))
    records.append({"lambda": fn, "root": [list(x) for x in sorted(locate(fn))],
                    "executed": [{"fqn": f, "at": [list(x) for x in at]} for f, at in sorted(executed)]})
json.dump(records, open(out, 'w'))
flat = [e for r in records for e in r["executed"]]
print(len(records), "test lambdas;", len(flat), "executed entries;",
      sum(1 for r in records if len(r["root"]) != 1), "ambiguous roots;",
      sum(1 for e in flat if any(a[0] == 'unlocated' for a in e["at"])), "unlocated;",
      sum(1 for e in flat if any(a[0] == 'registrar' for a in e["at"])), "registrar")
