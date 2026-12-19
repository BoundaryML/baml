#!/usr/bin/env python3

import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent / "src"))

from speedtest.loader import load_workloads  # noqa: E402


def main() -> int:
    workloads_dir = sys.argv[1] if len(sys.argv) > 1 else None
    workloads = load_workloads(workloads_dir)
    out = [
        {"name": w["name"], "category": w["category"], "baml": w["baml"]}
        for w in workloads
    ]
    json.dump(out, sys.stdout)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
