"""Measure the two 0.4 CLI profiles using the same serve workload as release04."""
import argparse
import json
from pathlib import Path
from statistics import median
import subprocess as sp

from agent_check import FILES, measure
from compare import ROOT
from race import round_order


def run(args):
    compilers = {"release": ROOT / "larp.exe", "small": ROOT / "target/small/larp.exe"}
    spec = json.loads((ROOT / "docs/spec.json").read_bytes())
    for path in compilers.values():
        assert json.loads(sp.check_output([path, "spec"])) == spec
    programs = [(ROOT / "examples" / f"{stem}.larp").read_text(encoding="utf-8") for stem in FILES]
    rows = {}
    count = 2046
    for op in ("check", "validate"):
        payload = b"".join(
            (json.dumps({"id": i, "op": op, "source": f"; request {i}\n" + programs[i % len(programs)]})
             + "\n").encode() for i in range(count)
        )
        results = {name: [] for name in compilers}
        for i in range(-1, args.rounds):
            for name in round_order(max(0, i), args.cpus, list(compilers)):
                result = measure(compilers[name], payload, count, minimal=op == "validate")
                if i >= 0:
                    results[name].append(result["cycles"])
        rows[op] = {name: {"compiler_bytes": compilers[name].stat().st_size,
                           "median_cycles": median(samples), "cycles": samples}
                    for name, samples in results.items()}
        print(op, {name: result["median_cycles"] for name, result in rows[op].items()})
    return rows


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--rounds", type=int, default=12)
    cli.add_argument("--cpus", nargs="+", type=int, default=[0, 2, 4, 6, 8, 10])
    cli.add_argument("--output", type=Path, default=ROOT / "out/compare/profiles04.json")
    args = cli.parse_args()
    if args.rounds < 1:
        cli.error("rounds must be positive")
    result = run(args)
    args.output.parent.mkdir(exist_ok=True, parents=True)
    args.output.write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
