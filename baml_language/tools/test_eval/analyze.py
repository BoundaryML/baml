#!/usr/bin/env python3
"""Every number the evaluation reports, from results/ (any finished prefix).

    analyze.py [RESULTS_DIR]          writes RESULTS_DIR/report.html, prints the status line
    analyze.py --check-repro [DIR]    reproduce `baml testquality` from graph.json exactly

Inputs in RESULTS_DIR: edits.jsonl (run_edits.py), baseline.jsonl, coverage.json,
graph.json (`baml testquality --dump-graph`), testquality.json
(`baml testquality --all --output-format json`).
"""
import html
import json
import math
import os
import random
import statistics
import sys
from collections import defaultdict

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, ".."))
from test_order_sim import simulate  # noqa: E402

ALPHA, ITERATIONS, TOLERANCE, UNSHADOWED = 0.85, 50, 2.0, 0.2
SLOTS = 4  # matches run_edits.py --max-concurrency
RATIOS = (0.1, 0.25, 0.5, 0.75)
# Modal Functions list price (2026-12): per physical core-second, per GiB-second.
MODAL_CORE_S, MODAL_GIB_S = 0.0000131, 0.00000222


# --- loading ----------------------------------------------------------------

def load_edits(path):
    if not os.path.exists(path):
        return []
    recs = {}
    for line in open(path):
        if line.strip():
            r = json.loads(line)
            recs[r["id"]] = r  # a rerun replaces
    return list(recs.values())


def load(results, name, default=None):
    p = os.path.join(results, name)
    return json.load(open(p)) if os.path.exists(p) else default


def baseline_durations(results):
    """Median duration per test over the baseline runs, in ms."""
    p = os.path.join(results, "baseline.jsonl")
    if not os.path.exists(p):
        return {}
    per = defaultdict(list)
    runs = [json.loads(l) for l in open(p) if l.strip()]
    # One platform only (the first recorded): timings never mix across platforms.
    plat = os.environ.get("TEST_EVAL_SIM_PLATFORM") or runs[0].get("platform")
    for run in runs:
        if run.get("platform") != plat:
            continue
        for tid, _, ms, _ in run["results"]:
            if ms is not None:
                per[tid].append(ms)
    return {t: statistics.median(v) for t, v in per.items()}


# --- coverage ---------------------------------------------------------------

def test_id(t):
    return "::".join([t["owner"], *t["path"]])


def coverage_map(graph, executed, project):
    """test id -> sorted declaration keys it executed (dump_executed.py)."""
    def rel(f):
        f = os.path.relpath(f, project) if os.path.isabs(f) else f
        return f[2:] if f.startswith("./") else f

    nodes = defaultdict(list)
    for n in graph["nodes"]:
        nodes[n["file"]].append(n)
    tests = defaultdict(list)
    for t in graph["tests"]:
        tests[t["file"]].append(t)

    def innermost(items, file, off):
        inside = [x for x in items.get(file, []) if x["start"] <= off < x["end"]]
        return min(inside, key=lambda x: x["end"] - x["start"]) if inside else None

    out, unmatched = {}, []
    for rec in executed:
        roots = [(rel(f), o) for f, o in rec["root"] if f not in ("registrar", "unlocated")]
        t = next((innermost(tests, f, o) for f, o in roots if innermost(tests, f, o)), None)
        if t is None:
            unmatched.append(rec["lambda"])
            continue
        decls = out.setdefault(test_id(t), set())
        for e in rec["executed"]:
            for f, o in e["at"]:
                n = innermost(nodes, rel(f), o) if f not in ("registrar", "unlocated") else None
                if n is not None and n["kind"] not in ("test", "testset"):
                    decls.add(n["key"])
    return {k: sorted(v) for k, v in out.items()}, unmatched


# --- reach models (a port of baml_compiler2_metrics::shadow) -----------------

class Graph:
    def __init__(self, g):
        self.nodes = g["nodes"]
        self.n = len(self.nodes)
        self.callees = [[] for _ in range(self.n)]
        self.callers = [[] for _ in range(self.n)]
        for a, b, w in g["edges"]:
            self.callees[a].append((b, w))
            if self.nodes[a]["kind"] != "test":
                self.callers[b].append(a)
        self.tests = g["tests"]

    def ppr(self, targets):
        """shadow.rs `Graph::reach`, operation for operation."""
        if not targets:
            return []
        start = 1.0 / len(targets)
        r = defaultdict(float)
        for t in targets:
            r[t] = start
        active = list(targets)
        for _ in range(ITERATIONS):
            nxt = defaultdict(float)
            touched = []
            back = 0.0
            for f in active:
                mass = r[f]
                out = self.callees[f]
                total = sum(w for _, w in out)
                if not out or total <= 0.0:
                    back += mass
                    continue
                back += (1.0 - ALPHA) * mass
                for g, w in out:
                    if nxt[g] == 0.0:
                        touched.append(g)
                    nxt[g] += ALPHA * mass * w / total
            for t in targets:
                if nxt[t] == 0.0:
                    touched.append(t)
                nxt[t] += back * start
            r, active = nxt, touched
        return sorted((f, r[f]) for f in set(active) if r[f] > 1e-9)

    def decay(self, targets, gamma=0.5):
        """Distance decay: gamma^(d-1), d = links from the targets (targets d=1)."""
        dist = {t: 1 for t in targets}
        frontier = list(targets)
        while frontier:
            nxt = []
            for f in frontier:
                for g, _ in self.callees[f]:
                    if g not in dist:
                        dist[g] = dist[f] + 1
                        nxt.append(g)
            frontier = nxt
        return sorted((f, gamma ** (d - 1)) for f, d in dist.items())


def score(graph, reach_of, tolerance=TOLERANCE, soft_union=False, binary=False):
    """shadow.rs `test_shadowing` for any reach model. `reach_of(test index)` ->
    sparse [(f, r)]. Returns one dict per test (dump order)."""
    tests = graph.tests
    groups, group_of = [], []
    by_targets = {}
    for i, t in enumerate(tests):
        key = tuple(t["targets"])
        if key not in by_targets:
            by_targets[key] = len(groups)
            groups.append({"reach": reach_of(i), "first": i, "size": 0})
        g = by_targets[key]
        groups[g]["size"] += 1
        group_of.append(g)
    top = [[(0.0, -1), (0.0, -1)] for _ in range(graph.n)]
    total_r = [0.0] * graph.n
    direct = [[] for _ in range(graph.n)]
    reached_by = [0] * graph.n
    for g, grp in enumerate(groups):
        for f, r in grp["reach"]:
            reached_by[f] += grp["size"]
            total_r[f] += r * grp["size"]
            slot = top[f]
            if r > slot[0][0]:
                slot[1] = slot[0]
                slot[0] = (r, g)
            elif r > slot[1][0]:
                slot[1] = (r, g)
        for f in tests[grp["first"]]["targets"]:
            direct[f].append(g)

    def other(f, g):
        return top[f][1] if top[f][0][1] == g else top[f][0]

    cx = [n["complexity"] for n in graph.nodes]
    out = []
    for i, t in enumerate(tests):
        g = group_of[i]
        grp = groups[g]
        total = sum(r for _, r in grp["reach"])
        shadowed = superfluous = 0.0
        for f, r in grp["reach"]:
            if soft_union:
                o = total_r[f] - r * grp["size"]
            else:
                o = other(f, g)[0]
            s = 1.0 if (binary and o > 0) else min(tolerance * o / r, 1.0)
            if s == 0.0:
                continue
            if any(d != g for d in direct[f]):
                diversity = 0.0
            else:
                sites = sum(1 for c in graph.callers[f] if other(c, g)[0] > 0.0)
                diversity = 1.0 / (1.0 + sites)
            justified = 1.0 - (1.0 - cx[f]) * (1.0 - diversity)
            shadowed += r * s
            superfluous += r * s * (1.0 - justified)
        primary = None
        best = -1.0
        for f, r in grp["reach"]:  # Rust max_by keeps the last maximum
            if r >= best:
                primary, best = f, r
        shadow = shadowed / total if total > 0 else 0.0
        out.append({
            "id": test_id(t), "test": " / ".join(t["path"]), "file": t["file"],
            "shadow": shadow,
            "superfluity": superfluous / total if total > 0 else 0.0,
            "target": graph.nodes[primary]["name"] if primary is not None else None,
            "shadowers": (reached_by[primary] - grp["size"]) if primary is not None else 0,
            "siblings": grp["size"] - 1,
            "coverage_gap": shadow < UNSHADOWED and primary is not None
            and bool(graph.callers[primary]),
            "no_prod_callers": primary is not None and not graph.callers[primary],
            "reach_size": len(grp["reach"]),
            "reach": grp["reach"],
        })
    return out


def check_repro(results):
    """Our port must give `baml testquality`'s scores exactly."""
    graph = Graph(load(results, "graph.json"))
    shipped = load(results, "testquality.json")["tests"]
    ours = {(s["file"], s["test"]): s for s in score(graph, lambda i: graph.ppr(graph.tests[i]["targets"]))}
    worst, bad = 0.0, []
    for row in shipped:
        o = ours.get((row["file"], row["test"]))
        if o is None:
            bad.append(("missing", row["test"]))
            continue
        for k in ("shadow", "superfluity"):
            d = abs(o[k] - row[k])
            worst = max(worst, d)
            if d > 1e-9:
                bad.append((k, row["test"], row[k], o[k]))
        for k in ("target", "shadowers", "siblings", "coverage_gap"):
            if o[k] != row[k]:
                bad.append((k, row["test"], row[k], o[k]))
    return len(shipped), worst, bad


# --- the kill matrix and the rankings ----------------------------------------

def kill_matrix(records):
    """{mutant id: set of failing test ids} over S edits that ran."""
    km = {}
    for r in records:
        if r["kind"] == "S" and r.get("status") == "ok":
            km[r["id"]] = {tid for tid, st, _, _ in r["kill"]["results"] if st == "fail"}
    return km


def labels(km, tests):
    killable = {m: k for m, k in km.items() if k}
    unique = {t: 0 for t in tests}
    kills = {t: 0 for t in tests}
    for k in killable.values():
        for t in k:
            if t in kills:
                kills[t] += 1
        if len(k) == 1:
            (t,) = k
            if t in unique:
                unique[t] += 1
    # Greedy minimal set: repeatedly take the test killing most still-alive mutants.
    alive, chosen = set(killable), []
    by_test = defaultdict(set)
    for m, k in killable.items():
        for t in k:
            by_test[t].add(m)
    while alive:
        t = max(by_test, key=lambda t: (len(by_test[t] & alive), -len(chosen)))
        gain = by_test[t] & alive
        if not gain:
            break
        chosen.append(t)
        alive -= gain
    return killable, unique, kills, chosen


def deletion_curve(order, killable, durations):
    """Mutation score after removing tests in `order`, one at a time."""
    alive_by = {m: set(k) for m, k in killable.items()}
    total = len(killable) or 1
    dead = 0
    pts, runtime = [(0, 0.0, 1.0)], 0.0
    for i, t in enumerate(order, 1):
        runtime += durations.get(t, 0.0)
        for m, k in alive_by.items():
            if t in k:
                k.discard(t)
                if not k:
                    dead += 1
        pts.append((i, runtime, 1.0 - dead / total))
    return pts


def curve_summary(pts, durations):
    n = len(pts) - 1 or 1
    auc = sum(p[2] for p in pts[1:]) / n
    removable = max((p[0] for p in pts if p[2] >= 0.99), default=0)
    saved = max((p[1] for p in pts if p[2] >= 0.99), default=0.0)
    total = sum(durations.values()) or 1
    return {"auc": auc, "removable_1pct": removable, "runtime_saved_1pct": saved / total}


def roc_auc(scores, positive):
    """P(score of a random positive > a random negative), ties half."""
    pos = [s for t, s in scores.items() if positive[t]]
    neg = [s for t, s in scores.items() if not positive[t]]
    if not pos or not neg:
        return float("nan")
    ranked = sorted((s, p) for p, ss in ((1, pos), (0, neg)) for s in ss)
    # Mann-Whitney U with average ranks.
    ranks, i = {}, 0
    vals = [s for s, _ in ranked]
    while i < len(vals):
        j = i
        while j < len(vals) and vals[j] == vals[i]:
            j += 1
        for k in range(i, j):
            ranks.setdefault(k, (i + j + 1) / 2)
        i = j
    rsum = sum(ranks[k] for k, (_, p) in enumerate(ranked) if p == 1)
    return (rsum - len(pos) * (len(pos) + 1) / 2) / (len(pos) * len(neg))


def spearman(xs, ys):
    def rank(v):
        order = sorted(range(len(v)), key=lambda i: v[i])
        r = [0.0] * len(v)
        i = 0
        while i < len(v):
            j = i
            while j < len(v) and v[order[j]] == v[order[i]]:
                j += 1
            for k in range(i, j):
                r[order[k]] = (i + j - 1) / 2
            i = j
        return r
    rx, ry = rank(xs), rank(ys)
    try:
        return statistics.correlation(rx, ry)
    except statistics.StatisticsError:
        return float("nan")


def greedy_additional(sets):
    """Classic greedy additional coverage; returns tests, least useful first."""
    covered, picked, left = set(), [], dict(sets)
    while left:
        t = max(left, key=lambda t: (len(left[t] - covered), -len(left[t]), t))
        picked.append(t)
        covered |= left.pop(t)
    return picked[::-1]


def static_scores(results, coverage):
    """The reach-model scores; they depend only on graph.json and coverage.json,
    so they are computed once (~1 min) and cached in scores_cache.json."""
    cache = os.path.join(results, "scores_cache.json")
    inputs = [os.path.join(results, n) for n in ("graph.json", "coverage.json")]
    stamp = [os.path.getmtime(p) if os.path.exists(p) else 0 for p in inputs]
    if os.path.exists(cache):
        c = json.load(open(cache))
        if c["stamp"] == stamp:
            return c["scores"]
    graph = Graph(load(results, "graph.json"))
    ids = [test_id(t) for t in graph.tests]
    index = {n["key"]: i for i, n in enumerate(graph.nodes)}
    reach = [graph.ppr(t["targets"]) for t in graph.tests]
    scores = {
        "ppr": score(graph, lambda i: reach[i]),
        "decay": score(graph, lambda i: graph.decay(graph.tests[i]["targets"])),
        "soft": score(graph, lambda i: reach[i], soft_union=True),
        "dyn": score(graph, lambda i: [(index[k], 1.0) for k in coverage.get(ids[i], [])
                                       if k in index], binary=True),
    }
    json.dump({"stamp": stamp, "scores": scores}, open(cache, "w"))
    return scores


def rankings(results, km, durations, coverage):
    """name -> test ids, most removable first."""
    s = static_scores(results, coverage)
    ppr, dec, soft, dyn = s["ppr"], s["decay"], s["soft"], s["dyn"]
    ids = [r["id"] for r in ppr]
    shipped = {(r["file"], r["test"]): r for r in load(results, "testquality.json")["tests"]}

    def by(rows, key):
        return [r["id"] for r in sorted(rows, key=lambda r: (-key(r), r["id"]))]

    killable, unique, kills, chosen = labels(km, ids)
    outside = [t for t in ids if t not in chosen]
    oracle = sorted(outside, key=lambda t: (kills[t], t)) + chosen[::-1]
    static_sets = {r["id"]: {f for f, _ in r["reach"]} for r in ppr}
    dyn_sets = {t: set(coverage.get(t, [])) for t in ids}
    penal = [dict(r, s2=(r["superfluity"] + (1 - r["superfluity"]) * 0.5
                         if r["no_prod_callers"] else r["superfluity"])) for r in ppr]
    out = {
        "oracle": oracle,
        "shipped superfluity": by(ppr, lambda r: shipped.get((r["file"], r["test"]),
                                                             {}).get("superfluity", r["superfluity"])),
        "shadow (PPR)": by(ppr, lambda r: r["shadow"]),
        "shadow (decay)": by(dec, lambda r: r["shadow"]),
        "shadow (soft-union)": by(soft, lambda r: r["shadow"]),
        "shadow (dynamic)": by(dyn, lambda r: r["shadow"]),
        "superfluity + no-prod-callers": by(penal, lambda r: r["s2"]),
        "reach size": by(ppr, lambda r: -r["reach_size"]),
        "greedy additional (static)": greedy_additional(static_sets),
        "greedy additional (dynamic)": greedy_additional(dyn_sets),
    }
    out["reverse superfluity"] = out["shipped superfluity"][::-1]
    scores = {name: {t: -i for i, t in enumerate(order)} for name, order in out.items()}
    return out, scores, (killable, unique, kills, chosen), ids


def random_curve(ids, killable, durations, n=100):
    rng = random.Random(0)
    aucs, rem = [], []
    for _ in range(n):
        o = ids[:]
        rng.shuffle(o)
        s = curve_summary(deletion_curve(o, killable, durations), durations)
        aucs.append(s["auc"])
        rem.append(s["removable_1pct"])
    return {"auc": statistics.mean(aucs), "removable_1pct": statistics.mean(rem),
            "runtime_saved_1pct": float("nan")}


# --- the flags ---------------------------------------------------------------

def edit_flags(r, durations):
    """Per-edit flag metrics from a finished record (simulated where untimed)."""
    # A crashed `--since --list` has no list: fall back to the kill row's
    # tests (registration order unknown, so no ordering metrics), flagged.
    prio_error = r["priorities"]["exit"] != 0
    reg = [t for t, _ in r["priorities"]["tests"]] or [x[0] for x in r["kill"]["results"]]
    prio = {t: (p or 0.0) for t, p in r["priorities"]["tests"]}
    prio.update({t: 0.0 for t in reg if t not in prio})
    failed = {t for t, st, _, _ in r["kill"]["results"] if st == "fail"}
    sel = r["selection"]
    # A crashed analysis (nonzero exit) selects nothing by accident: an error,
    # reported on its own, never a miss or a saving.
    sel_error = sel["exit"] != 0
    selected = set(reg) if (sel["fallback"] or sel_error) else {t for t, _ in sel["tests"]}
    n = len(reg) or 1
    m = {"failed": len(failed), "fallback": sel["fallback"], "sel_error": sel_error or prio_error,
         "selected_frac": len(selected) / n,
         "missed": sorted(failed - selected)}
    if failed and durations and not prio_error:
        dur = {t: durations.get(t, 0.0) for t in reg}
        by_p = sorted(reg, key=lambda t: -prio[t])
        pos = lambda order: next(i for i, t in enumerate(order, 1) if t in failed)  # noqa: E731
        m["apfd_P"] = 1 - pos(by_p) / n + 1 / (2 * n)
        m["apfd_B0"] = 1 - pos(reg) / n + 1 / (2 * n)
        f_b0, full_b0, _ = simulate(reg, dur, failed, prio, SLOTS, "off", 0)
        f_p, _, _ = simulate(by_p, dur, failed, prio, SLOTS, "off", 0)
        _, stop_b1, _ = simulate(reg, dur, failed, prio, SLOTS, "immediate", 0)
        m["ttff_P_over_B0"] = (f_p / f_b0) if f_b0 else float("nan")
        for ratio in RATIOS:
            _, stop, skipped = simulate(by_p, dur, failed, prio, SLOTS, "tiered", ratio)
            m[f"tiered{ratio}_recall"] = 1 - skipped / len(failed)
            m[f"tiered{ratio}_stop_over_B1"] = stop / stop_b1 if stop_b1 else float("nan")
            m[f"tiered{ratio}_stop_over_B0"] = stop / full_b0 if full_b0 else float("nan")
    return m


def mean_ci(xs, n=1000):
    xs = [x for x in xs if not (isinstance(x, float) and math.isnan(x))]
    if not xs:
        return None
    if len(xs) == 1:
        return xs[0], 0.0
    rng = random.Random(1)
    boots = sorted(statistics.mean(rng.choices(xs, k=len(xs))) for _ in range(n))
    return statistics.mean(xs), (boots[int(0.975 * n)] - boots[int(0.025 * n)]) / 2


def fmt_ci(c, signed=False):
    if c is None:
        return "-"
    return f"{c[0]:+.2f}±{c[1]:.2f}" if signed else f"{c[0]:.2f}±{c[1]:.2f}"


# --- status line, tripwires, report -------------------------------------------

def cost_estimate(records, cores=4, gib=8):
    secs = sum(r.get("edit_s", 0) for r in records if r.get("platform", "").startswith("modal"))
    return secs * (cores * MODAL_CORE_S + gib * MODAL_GIB_S)


def status_line(records, total, results=None):
    results = results or os.path.join(HERE, "results")
    durations = baseline_durations(results)
    ok = [r for r in records if r.get("status") == "ok"]
    kinds = defaultdict(int)
    for r in records:
        kinds[r["kind"]] += 1
    fl = [edit_flags(r, durations) for r in ok if "selection" in r]
    misses = sum(1 for m in fl if m["missed"])
    sel_errors = sum(1 for m in fl if m["sel_error"])
    fallback = sum(1 for m in fl if m["fallback"]) / (len(fl) or 1)
    sel = mean_ci([m["selected_frac"] for m in fl])
    apfd = mean_ci([m["apfd_P"] - m["apfd_B0"] for m in fl if "apfd_P" in m])
    ttff = mean_ci([m["ttff_P_over_B0"] for m in fl if "ttff_P_over_B0" in m])
    rec = mean_ci([m["tiered0.5_recall"] for m in fl if "tiered0.5_recall" in m])
    stop = mean_ci([m["tiered0.5_stop_over_B1"] for m in fl if "tiered0.5_stop_over_B1" in m])
    dropped = sum(1 for r in records if r.get("status") in ("nocheck", "noapply"))
    plat = ",".join(sorted({r.get("platform", "?") for r in records}))
    line = (f"[{len(records)}/{total} {' '.join(f'{k}{v}' for k, v in sorted(kinds.items()))}"
            f" | {plat} | ${cost_estimate(records):.2f} est | {dropped} dropped]"
            f" incr misses={misses} errors={sel_errors} fallback={fallback:.0%} sel={fmt_ci(sel)}"
            f" | APFD P-B0 {fmt_ci(apfd, True)} | TTFF P/B0 {fmt_ci(ttff)}"
            f" | tiered.5 recall {fmt_ci(rec)} stop/B1 {fmt_ci(stop)}")
    km = kill_matrix(records)
    if len(km) >= 10 and load(results, "graph.json") and load(results, "testquality.json"):
        try:
            cov = load(results, "coverage.json", {"tests": {}})["tests"]
            orders, _, (killable, unique, _, _), ids = rankings(results, km, durations, cov)
            red = {t: unique[t] == 0 for t in ids}
            p = lambda o: sum(red[t] for t in o[:20]) / 20  # noqa: E731
            line += (f" | tq prec@20 {p(orders['shipped superfluity']):.2f}"
                     f" (rand {sum(red.values()) / len(red):.2f},"
                     f" greedy {p(orders['greedy additional (static)']):.2f})"
                     f" killable {len(killable)}/{len(km)}")
        except Exception as e:  # the status line must never stop the run
            line += f" | tq: {type(e).__name__}"
    return line


def parse_duration_ms(text):
    if not text:
        return None
    units = {"ms": 1, "s": 1000, "m": 60_000, "h": 3_600_000}
    for u in ("ms", "s", "m", "h"):
        if text.endswith(u) and text[:-len(u)].isdigit():
            return int(text[:-len(u)]) * units[u]
    return None


def timed_out(rec, run):
    """A test that failed at (about) the timeout: a timeout, not a kill."""
    limit = parse_duration_ms(rec.get("test_timeout")) or 480_000
    return any(st == "fail" and (ms or 0) >= 0.98 * limit for _, st, ms, _ in run.get("results", []))


def tripwires(rec, records):
    """(level, message) for anything that needs a human: pause or warn."""
    out = []
    if rec.get("status") == "ok" and "selection" in rec:
        m = edit_flags(rec, {})
        if m["sel_error"]:
            out.append(("warn", f"--incremental analysis crashed on {rec['id']} "
                                f"(exit {rec['selection']['exit']}); see its stderr"))
        if m["missed"]:
            out.append(("pause", f"--incremental missed {len(m['missed'])} failing test(s) "
                                 f"on {rec['id']}: {m['missed'][:3]}"))
    if rec.get("status") == "ok":
        for name, run in [("kill", rec["kill"]), *rec.get("timing", {}).items()]:
            if timed_out(rec, run):
                out.append(("warn", f"{rec['id']} {name}: a test hit the timeout"))
                break
    est = cost_estimate(records)
    done = len(records) or 1
    if est > 0 and est / done * max(done, 310) > 100:
        out.append(("warn", f"projected Modal cost ${est / done * 310:.0f} > $100"))
    return out


def svg_series(points, w=520, h=140, label=""):
    """A small line chart of (x, mean, halfwidth) with its CI band."""
    if not points:
        return "<p>no data yet</p>"
    xs = [p[0] for p in points]
    lo = min(p[1] - p[2] for p in points)
    hi = max(p[1] + p[2] for p in points)
    if hi == lo:
        hi = lo + 1
    sx = lambda x: 40 + (x - min(xs)) / ((max(xs) - min(xs)) or 1) * (w - 50)  # noqa: E731
    sy = lambda y: h - 20 - (y - lo) / (hi - lo) * (h - 30)  # noqa: E731
    band = " ".join(f"{sx(x):.1f},{sy(m + d):.1f}" for x, m, d in points) + " " + " ".join(
        f"{sx(x):.1f},{sy(m - d):.1f}" for x, m, d in reversed(points))
    line = " ".join(f"{sx(x):.1f},{sy(m):.1f}" for x, m, _ in points)
    return (f'<svg width="{w}" height="{h}" role="img" aria-label="{html.escape(label)}">'
            f'<polygon points="{band}" fill="#4c78a833"/>'
            f'<polyline points="{line}" fill="none" stroke="#4c78a8" stroke-width="2"/>'
            f'<text x="2" y="12" font-size="11">{hi:.2f}</text>'
            f'<text x="2" y="{h - 22}" font-size="11">{lo:.2f}</text>'
            f'<text x="40" y="{h - 4}" font-size="11">edits: {min(xs)}..{max(xs)}</text></svg>')


def table(rows, header):
    th = "".join(f"<th>{html.escape(str(h))}</th>" for h in header)
    trs = "".join("<tr>" + "".join(f"<td>{html.escape(str(c))}</td>" for c in r) + "</tr>"
                  for r in rows)
    return f"<table><tr>{th}</tr>{trs}</table>"


def write_report(results):
    records = load_edits(os.path.join(results, "edits.jsonl"))
    durations = baseline_durations(results)
    ok = [r for r in records if r.get("status") == "ok"]
    fl = [(r, edit_flags(r, durations)) for r in ok if "selection" in r]
    parts = [f"<h1>Test selection eval</h1><p>{html.escape(status_line(records, len(records), results))}</p>"]

    # Convergence: each headline metric against edits done.
    series = {"APFD P - B0": lambda m: m.get("apfd_P", float("nan")) - m.get("apfd_B0", float("nan")),
              "TTFF P / B0": lambda m: m.get("ttff_P_over_B0", float("nan")),
              "tiered 0.5 recall": lambda m: m.get("tiered0.5_recall", float("nan")),
              "selected fraction (incremental)": lambda m: m["selected_frac"]}
    parts.append("<h2>Convergence</h2><p>Mean and 95% CI over the first N edits.</p>")
    for name, f in series.items():
        pts = []
        for k in range(5, len(fl) + 1, 5):
            c = mean_ci([f(m) for _, m in fl[:k]], n=300)
            if c:
                pts.append((k, c[0], c[1]))
        parts.append(f"<h3>{html.escape(name)}</h3>{svg_series(pts, label=name)}")

    # Per kind.
    rows = []
    for kind in ("S", "R1", "R2", "X"):
        ms = [m for r, m in fl if r["kind"] == kind]
        if ms:
            rows.append([kind, len(ms), sum(1 for m in ms if m["failed"]),
                         sum(1 for m in ms if m["missed"]), sum(1 for m in ms if m["sel_error"]),
                         f"{statistics.mean(m['selected_frac'] for m in ms):.2f}",
                         f"{sum(m['fallback'] for m in ms) / len(ms):.0%}"])
    parts.append("<h2>By edit kind</h2>" + table(rows, ["kind", "edits", "with failures",
                                                         "incr misses", "incr crashes", "mean selected", "fallback"]))

    # Fail-fast ratio sweep.
    rows = []
    for ratio in RATIOS:
        rc = mean_ci([m[f"tiered{ratio}_recall"] for _, m in fl if f"tiered{ratio}_recall" in m], 300)
        st = mean_ci([m[f"tiered{ratio}_stop_over_B1"] for _, m in fl
                      if f"tiered{ratio}_stop_over_B1" in m], 300)
        s0 = mean_ci([m[f"tiered{ratio}_stop_over_B0"] for _, m in fl
                      if f"tiered{ratio}_stop_over_B0" in m], 300)
        rows.append([ratio, fmt_ci(rc), fmt_ci(st), fmt_ci(s0)])
    parts.append("<h2>Tiered fail-fast (simulated, priority order)</h2>" +
                 table(rows, ["ratio", "failure recall", "stop / B1", "stop / B0"]))

    # Real timed runs, where present.
    rows = []
    for r in ok:
        t = r.get("timing")
        if t:
            b0 = t["B0"]["wall_s"] or 1
            rows.append([r["id"], r["kind"]] + [f"{t[c]['wall_s'] / b0:.2f}" for c in t])
    if rows:
        parts.append("<h2>Timed runs (wall / B0)</h2>" +
                     table(rows, ["edit", "kind"] + list(next(r["timing"] for r in ok if r.get("timing")))))

    # Missed failures, always listed in full.
    misses = [[r["id"], r["kind"], ", ".join(m["missed"][:5])] for r, m in fl if m["missed"]]
    parts.append("<h2>Incremental misses</h2>" + (table(misses, ["edit", "kind", "missed tests"])
                                                   if misses else "<p>none</p>"))

    # Test quality.
    km = kill_matrix(records)
    if len(km) >= 10 and load(results, "graph.json") and load(results, "testquality.json"):
        cov = load(results, "coverage.json", {"tests": {}})["tests"]
        orders, scores, (killable, unique, kills, chosen), ids = rankings(results, km, durations, cov)
        red = {t: unique[t] == 0 for t in ids}
        rows = []
        for name, order in orders.items():
            s = curve_summary(deletion_curve(order, killable, durations), durations)
            p = lambda k: sum(red[t] for t in order[:k]) / k  # noqa: E731
            rows.append([name, f"{s['auc']:.3f}", s["removable_1pct"], f"{s['runtime_saved_1pct']:.0%}",
                         f"{roc_auc(scores[name], red):.2f}", f"{p(10):.2f}", f"{p(20):.2f}", f"{p(50):.2f}",
                         f"{spearman([scores[name][t] for t in ids], [-unique[t] for t in ids]):.2f}"])
        rnd = random_curve(ids, killable, durations)
        rows.append(["random (mean of 100)", f"{rnd['auc']:.3f}", f"{rnd['removable_1pct']:.0f}",
                     "-", "0.50", *[f"{sum(red.values()) / len(red):.2f}"] * 3, "0"])
        parts.append(f"<h2>Test quality</h2><p>{len(killable)} killable of {len(km)} mutants; "
                     f"{sum(red.values())} of {len(ids)} tests have no unique kill; "
                     f"greedy minimal set {len(chosen)} tests.</p>" +
                     table(rows, ["ranking", "deletion AUC", "removable ≤1%", "runtime saved ≤1%",
                                  "AUC(no unique kill)", "P@10", "P@20", "P@50", "ρ vs unique kills"]))
        order = orders["shipped superfluity"]
        fp = [[t, unique[t], kills[t]] for t in order[:50] if not red[t]][:10]
        fn = [[t, kills[t]] for t in order[::-1][:200] if red[t]][:10]
        parts.append("<h3>Top false positives (flagged, but holds unique kills)</h3>" +
                     table(fp, ["test", "unique kills", "kills"]))
        parts.append("<h3>Top false negatives (ranked keep, but redundant)</h3>" +
                     table(fn, ["test", "kills"]))

    page = ("<!DOCTYPE html><html><head><meta charset='utf-8'><meta http-equiv='refresh' content='60'>"
            "<title>Test selection eval</title><style>body{font:14px system-ui;margin:2em;max-width:1100px}"
            "table{border-collapse:collapse;margin:.5em 0}td,th{border:1px solid #ccc;padding:2px 6px;"
            "text-align:left}th{background:#f4f4f4}</style></head><body>" + "".join(parts) + "</body></html>")
    with open(os.path.join(results, "report.html"), "w") as f:
        f.write(page)


def main():
    args = sys.argv[1:]
    if args and args[0] == "--check-repro":
        results = args[1] if len(args) > 1 else os.path.join(HERE, "results")
        n, worst, bad = check_repro(results)
        print(f"{n} tests; worst |diff| {worst:.2e}; {len(bad)} mismatches")
        for b in bad[:20]:
            print("  ", b)
        sys.exit(1 if bad else 0)
    results = args[0] if args else os.path.join(HERE, "results")
    records = load_edits(os.path.join(results, "edits.jsonl"))
    print(status_line(records, len(records), results))
    write_report(results)


if __name__ == "__main__":
    main()
