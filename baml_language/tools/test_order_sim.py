#!/usr/bin/env python3
"""Replay a `baml test` run under different start orders and `--fail-fast` cutoffs.

For tuning `baml test --since REV --fail-fast`: how soon does the first failure
show, how soon does the run stop, and how many genuinely failing tests does
the cutoff skip?

Inputs, both from the same checkout:

    baml test --since REV --list --output-format json > list.json
    baml test --since REV --output-format json > run.json

`list.json` gives registration order and each test's priority; `run.json`
gives each test's duration and outcome from a full run (no `--fail-fast`).

Usage: test_order_sim.py LIST RUN [--slots N] [--ratios 0.25,0.5,0.75]

Simplifications: each test runs for its recorded duration in one of N slots;
testset expansion, runner middleware, and the rule that a failure inside a
runner testset signals only through the testset's verdict are not modeled.
"""
import argparse
import heapq
import json
import sys


def load(path):
    with open(path) as f:
        text = f.read().strip()
    # `--output-format json` writes one document; tolerate JSONL too.
    try:
        return json.loads(text)
    except json.JSONDecodeError:
        tests = [json.loads(line) for line in text.splitlines() if line.strip()]
        return {"tests": [t for t in tests if "id" in t]}


def simulate(order, duration, failed, priority, slots, mode, ratio):
    """Start tests in `order` as slots free; returns (first failure, stop, skipped failures)."""
    cutoff = -1.0
    clock = 0.0
    running = []  # (finish time, id)
    first_failure = None
    skipped_failures = 0
    pending = list(order)
    while pending or running:
        # Start whatever fits now, skipping tests the cutoff has passed.
        while pending and len(running) < slots:
            test = pending.pop(0)
            if priority[test] <= cutoff:
                skipped_failures += test in failed
                continue
            heapq.heappush(running, (clock + duration[test], test))
        if not running:
            break
        clock, test = heapq.heappop(running)
        if test in failed:
            if first_failure is None:
                first_failure = clock
            if mode == "immediate" or not any(priority.values()):
                cutoff = 2.0
            elif mode == "tiered":
                cutoff = max(cutoff, ratio * priority[test])
    return first_failure, clock, skipped_failures


def fmt(ms):
    return "-" if ms is None else f"{ms / 1000:.1f}s"


def main():
    parser = argparse.ArgumentParser(
        description="Replay a `baml test` run under different start orders and cutoffs."
    )
    parser.add_argument("list")
    parser.add_argument("run")
    parser.add_argument("--slots", type=int, default=16)
    parser.add_argument("--ratios", default="0.25,0.5,0.75")
    args = parser.parse_args()

    listed = load(args.list)["tests"]
    ran = {t["id"]: t for t in load(args.run)["tests"]}
    order = [t["id"] for t in listed if t["id"] in ran]
    if not order:
        sys.exit("no test appears in both inputs")
    priority = {t["id"]: t.get("priority", 0.0) for t in listed}
    duration = {i: float(ran[i].get("duration_ms") or 0) for i in order}
    failed = {i for i in order if ran[i].get("status") == "fail"}
    by_priority = sorted(order, key=lambda i: -priority[i])  # stable

    rows = []
    for name, sequence in [("registration", order), ("priority", by_priority)]:
        first, full, _ = simulate(sequence, duration, failed, priority, args.slots, "off", 0)
        rows.append((name, "off", fmt(first), fmt(full), "0"))
        first, stop, skipped = simulate(
            sequence, duration, failed, priority, args.slots, "immediate", 0
        )
        rows.append((name, "immediate", fmt(first), fmt(stop), str(skipped)))
        for ratio in [float(r) for r in args.ratios.split(",")]:
            first, stop, skipped = simulate(
                sequence, duration, failed, priority, args.slots, "tiered", ratio
            )
            rows.append((name, f"tiered {ratio:g}", fmt(first), fmt(stop), str(skipped)))

    print(f"{len(order)} tests, {len(failed)} failing, {args.slots} slots\n")
    headers = ("order", "fail-fast", "first failure", "stops", "failing tests skipped")
    print("| " + " | ".join(headers) + " |")
    print("|" + " --- |" * len(headers))
    for row in rows:
        print("| " + " | ".join(row) + " |")


if __name__ == "__main__":
    main()
