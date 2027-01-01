"""Verify recorded samples and pool matched repetitions for agents or reports."""
import argparse
import hashlib
import json
from pathlib import Path
from statistics import median, quantiles


HERE = Path(__file__).resolve().parent
CASES = ("steps_batch", "lines", "lines_fast", "sieve_words", "sum_fast")
LANGUAGES = ("larp", "rust", "blood")


def load(directory, name):
    return json.loads((directory / f"windows-{name}.json").read_text(encoding="utf-8"))


def verify(row, rounds):
    samples = row["samples"]
    if len(samples) != rounds:
        raise ValueError(f"expected {rounds} samples")
    for metric, recorded in row["median"].items():
        if recorded != median(s[metric] for s in samples):
            raise ValueError(f"inconsistent median for {metric}")


def summarize(samples):
    values = {k: [row[k] for row in samples] for k in samples[0]}
    q1, _, q3 = quantiles(values["cycles"], method="inclusive")
    return {"median": {k: median(v) for k, v in values.items()}, "cycles_iqr": [q1, q3]}


def paired(larp, peer):
    ratios = [a["cycles"] / b["cycles"] for a, b in zip(larp, peer, strict=True)]
    return {"larp_lower_cycles": sum(x < 1 for x in ratios),
            "median_larp_cycle_change_pct": 100 * (median(ratios) - 1)}


def report(directory, binaries):
    original, tuned, repeat, buffer, agent = [load(directory, name) for name in
                                              ("original", "tuned", "repeat", "buffer", "agent")]
    for doc in (original, tuned, repeat, buffer):
        for field in ("cpu", "os", "logical_processors"):
            if doc[field] != repeat[field]:
                raise ValueError(f"different {field} across runs")
        for name, version in repeat["versions"].items():
            if doc["versions"][name] != version:
                raise ValueError(f"different {name} versions")
        for case, results in doc["cases"].items():
            for lang, row in results["builds"].items():
                verify(row, doc["rounds"])
                if binaries:
                    data = (binaries / f"{case}-{lang}.exe").read_bytes()
                    if len(data) != row["binary_bytes"] or hashlib.sha256(data).hexdigest() != row["sha256"]:
                        raise ValueError(f"binary changed for {case} {lang}")
    output = {"cpu": repeat["cpu"], "versions": repeat["versions"], "cases": {}}
    for case in CASES:
        batches = [buffer] if case == "lines_fast" else [original if case == "lines" else tuned, repeat]
        results = [doc["cases"][case] for doc in batches]
        if len({(x["input_bytes"], x["expected"]) for x in results}) != 1:
            raise ValueError(f"workload changed for {case}")
        runs = {}
        summary = {"builds": {}, "paired": {}}
        for lang in LANGUAGES:
            builds = [item["builds"][lang] for item in results]
            if len({(x["sha256"], x["binary_bytes"]) for x in builds}) != 1:
                raise ValueError(f"unmatched builds for {case} {lang}")
            runs[lang] = [row for build in builds for row in build["samples"]]
            summary["builds"][lang] = {**summarize(runs[lang]), "binary_bytes": builds[0]["binary_bytes"]}
        summary["rounds"] = len(runs["larp"])
        for lang in ("rust", "blood"):
            summary["paired"][lang] = paired(runs["larp"], runs[lang])
        output["cases"][case] = summary
    for entry in agent["compilers"].values():
        verify(entry, agent["rounds"])
    output["agent"] = {
        "rounds": agent["rounds"], "requests": agent["requests"],
        "builds": {k: summarize(v["samples"]) for k, v in agent["compilers"].items()},
        "paired": paired(agent["compilers"]["larp"]["samples"], agent["compilers"]["base"]["samples"]),
    }
    return output


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--directory", type=Path, default=HERE, help="directory with the five result files")
    cli.add_argument("--binaries", type=Path, help="also verify local executable sizes and hashes")
    args = cli.parse_args()
    print(json.dumps(report(args.directory, args.binaries), indent=2))
