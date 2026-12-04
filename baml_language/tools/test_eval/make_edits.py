#!/usr/bin/env python3
"""Build edits.jsonl: replays first, then synthetic mutants in an order where
every prefix is a stratified sample (round-robin over namespace x operator,
each stratum shuffled with a fixed seed).

    make_edits.py SITES.jsonl --n 250 [--seed 0] > edits.jsonl

Also writes, next to stdout's file when --timed-out/--full-out are given, the
ids for the timed sample (all R edits plus the first --timed S mutants) and the
full-run coverage check (the first --full S mutants).
"""
import argparse
import json
import random
from collections import defaultdict

# Small fixups whose production hunks, reversed onto HEAD, reintroduce a bug.
R1 = ["4d74f9010", "6d45c79a5", "4ee37fe8b", "af21c4fa2", "fa29114c4", "0aa4e47e0",
      "40e1b3fc2", "1c3aed384", "16ad12dda", "a12564fb7", "b43adb0cd", "19e6682ca",
      "32ac97e2a", "6cea39208"]
# Small speed/refactor/fixup commits, replayed forward from their parent.
R2 = ["0dd4a0dd0", "e2e26df85", "7662e369d", "371f2e1f8", "4fc0a3440", "b1230bc7b",
      "18b8b6e21", "32cafe295", "a917f19b5", "6dcb66803", "58302d533", "4433dc09e",
      "a1dc07f10", "888211ce0", "af15598d6", "7c3fe05ca"]


def namespace(path):
    parts = path.split("/")
    return parts[1] if len(parts) > 2 and parts[1].startswith("ns_") else "root"


def main():
    p = argparse.ArgumentParser()
    p.add_argument("sites")
    p.add_argument("--n", type=int, default=250)
    p.add_argument("--seed", type=int, default=0)
    p.add_argument("--timed", type=int, default=40)
    p.add_argument("--full", type=int, default=15)
    p.add_argument("--timed-out")
    p.add_argument("--full-out")
    a = p.parse_args()

    strata = defaultdict(list)
    for line in open(a.sites):
        s = json.loads(line)
        strata[(namespace(s["file"]), s["op"])].append(s)
    rng = random.Random(a.seed)
    keys = sorted(strata)
    for k in keys:
        rng.shuffle(strata[k])
    rng.shuffle(keys)
    picked = []
    while len(picked) < a.n and any(strata[k] for k in keys):
        for k in keys:
            if strata[k] and len(picked) < a.n:
                picked.append(strata[k].pop())

    edits = [{"id": f"R1-{c}", "kind": "R1", "commit": c} for c in R1]
    edits += [{"id": f"R2-{c}", "kind": "R2", "commit": c} for c in R2]
    edits += [{"id": f"S-{s['id']}", "kind": "S", "site": s} for s in picked]
    for e in edits:
        print(json.dumps(e))
    s_ids = [e["id"] for e in edits if e["kind"] == "S"]
    if a.timed_out:
        r_ids = [e["id"] for e in edits if e["kind"] != "S"]
        open(a.timed_out, "w").write("\n".join(r_ids + s_ids[:a.timed]) + "\n")
    if a.full_out:
        open(a.full_out, "w").write("\n".join(s_ids[:a.full]) + "\n")


if __name__ == "__main__":
    main()
