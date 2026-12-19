#!/usr/bin/env python3
import argparse
import heapq
import json
import sys


def load(path):
    with open(path) as f:
        text = f.read().strip()
    try:
        return json.loads(text)
    except json.JSONDecodeError:
        tests = [json.loads(line) for line in text.splitlines() if line.strip()]
        return {"tests": [t for t in tests if "id" in t]}


def simulate(order, duration, failed, priority, slots, mode, ratio):
    cutoff = -1.0
    clock = 0.0
    running = []
    first_failure = None
    skipped_failures = 0
    pending = list(order)
    while pending or running:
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
    by_priority = sorted(order, key=lambda i: -priority[i])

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
