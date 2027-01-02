"""Summarize race.py results: paired cycle ratios with bootstrap intervals.

    python bench/peers.py bench/windows-peers-0.6.json bench/windows-peers-0.6-repeat.json

A ratio is peer / Larp within one round. Above 1 the peer needed more cycles.
"""
import json
from pathlib import Path
import random
from statistics import median
import sys


def ratio(larp, peer):
    rng = random.Random(1)
    rows = [b["cycles"] / a["cycles"] for a, b in zip(larp, peer, strict=True)]
    boot = sorted(median(rng.choices(rows, k=len(rows))) for _ in range(2000))
    return median(rows), boot[50], boot[1949]


def main(paths):
    runs = [json.loads(Path(p).read_text(encoding="utf-8")) for p in paths]
    print("| Program | " + " | ".join(f"{peer}, run {i + 1}" for peer in ("Rust", "Zig", "Blood")
                                      for i in range(len(runs))) + " |")
    print("| --- |" + " ---: |" * (3 * len(runs)))
    for name in dict.fromkeys(name for run in runs for name in run["cases"]):
        cells = []
        for peer in ("rust", "zig", "blood"):
            for run in runs:
                case = run["cases"].get(name)
                if case is None or peer not in case["builds"] or "larp" not in case["builds"]:
                    cells.append("")
                    continue
                builds = case["builds"]
                mid, low, high = ratio(builds["larp"]["samples"], builds[peer]["samples"])
                cells.append(f"{mid:.2f} ({low:.2f} to {high:.2f})")
        print(f"| {name} | " + " | ".join(cells) + " |")


if __name__ == "__main__":
    main(sys.argv[1:])
