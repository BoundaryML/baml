"""Self-checks for gcbench's latency arithmetic: python3 -m unittest tools/gcbench/test_gcbench.py"""

import random
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import gcbench  # noqa: E402

MS = 1_000_000


def mmu_brute(pauses, total, window, step):
    """Every window start on a `step` grid, counting each paused unit once
    (pauses may overlap)."""
    window = min(window, total)
    paused = {t for s, n in pauses for t in range(max(0, s), min(total, s + n))}
    worst = 1.0
    for a in range(0, total - window + 1, step):
        busy = sum(1 for t in range(a, a + window) if t in paused)
        worst = min(worst, 1 - busy / window)
    return worst


class Mmu(unittest.TestCase):
    def test_no_pauses(self):
        self.assertEqual(gcbench.mmu([], 100 * MS, 10 * MS), 1.0)

    def test_pause_longer_than_window(self):
        self.assertEqual(gcbench.mmu([(20 * MS, 30 * MS)], 100 * MS, 10 * MS), 0.0)

    def test_two_pauses_in_one_window(self):
        # 2 ms + 3 ms, 4 ms apart: a 10 ms window holds both.
        self.assertAlmostEqual(gcbench.mmu([(10 * MS, 2 * MS), (16 * MS, 3 * MS)], 100 * MS, 10 * MS), 0.5)

    def test_window_longer_than_run(self):
        self.assertAlmostEqual(gcbench.mmu([(0, 5 * MS)], 20 * MS, 100 * MS), 0.75)

    def test_matches_brute_force(self):
        rng = random.Random(7)
        for _ in range(200):
            total = rng.randrange(50, 400)
            pauses = [(rng.randrange(-5, total), rng.randrange(0, 20)) for _ in range(rng.randrange(0, 8))]
            window = rng.randrange(1, total + 20)
            self.assertAlmostEqual(gcbench.mmu(pauses, total, window), mmu_brute(pauses, total, window, 1),
                                   msg=f"{pauses=} {total=} {window=}")


class Parse(unittest.TestCase):
    def test_bex2_lines(self):
        stderr = "\n".join([
            "[bex2-gc #1 minor] live=0.10M (old=0.00M/0.00M los=0.00M) promoted=0.00M cards=0 defrag_blks=0 "
            "ext_live=0.00M dead_drop=0 pause=0.05ms setup_ns=1000 roots_ns=2000 cards_ns=3000 trace_ns=40000 "
            "final_ns=10 sweep_ns=0 defrag_ns=0 start_ns=1000 ttsp_ns=20 stw_ns=60000 collect_ns=50000",
            "program output on stderr",
            "[bex2-gc #2 MAJOR] live=1.00M (old=1.00M/2.00M los=0.00M) promoted=0.10M cards=3 defrag_blks=0 "
            "ext_live=0.00M dead_drop=1 pause=0.40ms start_ns=900000 ttsp_ns=30 stw_ns=410000 collect_ns=400000",
            "[bex2-gc-summary] pauses=2 collections=2 minor=1 major=1 barrier_executed=12 barrier_dirtied=3",
        ])
        events, summary = gcbench.parse_bex2_stats(stderr)
        self.assertEqual(events, [
            {"start_ns": 1000, "pause_ns": 60000, "ttsp_ns": 20, "major": False, "live_mb": 0.10,
             "phases": {"setup": 1000, "roots": 2000, "cards": 3000, "trace": 40000, "final": 10, "sweep": 0,
                        "defrag": 0}},
            {"start_ns": 900000, "pause_ns": 410000, "ttsp_ns": 30, "major": True},
        ])
        self.assertEqual(summary, {"pauses": 2, "collections": 2, "minor": 1, "major": 1,
                                   "barrier_executed": 12, "barrier_dirtied": 3})
        s = gcbench.gc_summary(events, 2 * MS)
        self.assertEqual((s["collections"], s["minor"], s["major"], s["pause_ns_max"]), (2, 1, 1, 410000))
        # Only the minor line has phases, so only it gets a breakdown.
        self.assertEqual(list(s["breakdown"]), ["minor"])
        self.assertEqual(s["breakdown"]["minor"]["phases"]["trace"], 40000)
        self.assertEqual(s["breakdown"]["minor"]["ttsp_ns"], 20)

    def test_rfc3339(self):
        self.assertEqual(gcbench.rfc3339_ns("1970-01-01T00:00:01.000000123Z"), 1_000_000_123)
        self.assertEqual(gcbench.rfc3339_ns("1970-01-01T00:00:01Z"), 1_000_000_000)


if __name__ == "__main__":
    unittest.main()
