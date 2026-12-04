"""Predict each timed config's wall time for an edit, before running it.

    python3 predict.py EDIT_ID... [--v3 results/v3] > predictions.json

Order: the `--list` output (registration order, with priorities); a
prioritized run starts tests by priority, highest first, ties in
registration order. Durations and failures: the edit's own kill row (a full
Modal run with the edit applied). Fixed costs: the analysis time of the
matching `--list` run, plus one startup cost every run pays (STARTUP_S). All three
are fitted on v3t's short runs (measured minus simulated stop, where
run-to-run noise is small); on full-length runs the residual is ~0 median
but +-60-110 s of noise.

Run-to-run noise sets the floor: the same edit's full run varies ~4% within
a container and ~8-10% across containers (up to 26% / 51%), so judge the
prediction by median ratios over several edits, not per edit.
"""
import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, ".."))
import analyze as A  # noqa: E402
from test_order_sim import simulate  # noqa: E402

SLOTS = 4
RATIO = 0.5
STARTUP_S = 0.5


def predict(r3, r2):
    """r3: the v3 (new config) record; r2: the v2 record with real timings."""
    dur = {t: (ms or 0) for t, _, ms, _ in r3["kill"]["results"]}
    failed = {t for t, st, _, _ in r3["kill"]["results"] if st == "fail"}
    reg = [t for t, _ in r3["priorities"]["tests"]]
    prio = dict(r3["priorities"]["tests"])
    sel = [t for t, _ in r3["selection"]["tests"]]
    by_prio = lambda ts: sorted(ts, key=lambda t: -prio.get(t, 0))  # noqa: E731 - stable
    p = {t: prio.get(t, 0) for t in reg}

    def run(order, mode):
        _, stop, _ = simulate(order, dur, failed, p, SLOTS, mode, RATIO)
        return stop / 1000

    sim = {"B0": run(reg, "none"), "B1": run(reg, "immediate"),
           "FI": run(by_prio(reg), "immediate"), "I0": run(sel, "none"),
           "I": run(by_prio(sel), "none"), "IFT": run(by_prio(sel), "tiered")}
    o_sel, o_prio = 6.0, 4.7  # `--incremental` / `--since` analysis, fitted
    extra = {"B0": 0, "B1": 0, "FI": o_prio, "I0": o_sel, "I": o_sel, "IFT": o_sel}
    return {c: round(sim[c] + STARTUP_S + extra[c], 1) for c in sim}


def main():
    args = sys.argv[1:]
    v3_dir = os.path.join(HERE, "results", "v3")
    if "--v3" in args:
        i = args.index("--v3")
        v3_dir = args[i + 1]
        del args[i:i + 2]
    v3 = {r["id"]: r for r in A.load_edits(os.path.join(v3_dir, "edits.jsonl"))}
    v2 = {r["id"]: r for r in A.load_edits(os.path.join(HERE, "results", "edits.jsonl"))}
    out = {}
    for eid in args:
        pred = predict(v3[eid], v2[eid])
        out[eid] = {"predicted": pred,
                    "v2_actual": {c: round(t["wall_s"], 1) for c, t in v2[eid]["timing"].items()}}
    json.dump(out, sys.stdout, indent=1)


if __name__ == "__main__":
    main()
