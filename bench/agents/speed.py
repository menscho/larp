"""Speed and size of programs that models wrote. Spends no tokens.

    python bench/agents/speed.py bench/agents/heldout-1.json

Takes the accepted programs of each language for a task, runs all of them on the
largest case of the task, and compares the median of cycles and peak memory. The
Python programs also run as Larp, since the plain form reads the same syntax.
Ratios below 1 mean that Larp needs less than Rust.
"""
import argparse
import ctypes as ct
import json
import os
from pathlib import Path
from statistics import geometric_mean, median
import subprocess as sp
import sys
import tempfile

from heldout import HELDOUT
from run import ROOT, Larp, Python, Rust, trial
from tasks import TASKS

sys.path.insert(0, str(ROOT / "bench"))
from compare import get_cycles, peak_memory  # noqa: E402


def sample(command, data):
    with tempfile.TemporaryFile() as src:
        src.write(data)
        src.seek(0)
        with sp.Popen(command, stdin=src, stdout=sp.DEVNULL, stderr=sp.DEVNULL) as p:
            p.wait()
            n = ct.c_uint64()
            get_cycles(int(p._handle), ct.byref(n))
            return n.value / 1e6, peak_memory(int(p._handle))["peak_commit_bytes"] / 2**20


def main():
    cli = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    cli.add_argument("files", nargs="+", type=Path)
    cli.add_argument("--compiler", type=Path, default=ROOT / "larp.exe")
    cli.add_argument("--tasks", nargs="+")
    cli.add_argument("--rounds", type=int, default=5)
    opt = cli.parse_args()
    found = {}
    for file in opt.files:
        for run in json.loads(file.read_text(encoding="utf-8"))["runs"]:
            if run.get("accepted") and not run["log"][-1]["source"].lstrip().startswith(("(", ";")):
                lang = {"python": "larp"}.get(run["lang"], run["lang"])
                found.setdefault((run["task"], run["stage"]), {}).setdefault(lang, set()).add(run["log"][-1]["source"])
    tasks = {t.name: t for t in (*TASKS, *HELDOUT)}
    tools = {"larp": Larp(opt.compiler.resolve(), ""), "rust": Rust(), "python": Python()}
    ratios = []
    print(f"{'Mcycles':16}{'Larp':>9}{'Rust':>9}{'CPython':>9}{'ratio':>7}   MiB{'Larp':>7}{'Rust':>7}{'CPython':>9}   KiB  Larp  Rust")
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as work:
        for (name, stage), sources in found.items():
            if opt.tasks and name not in opt.tasks or not {"larp", "rust"} <= sources.keys():
                continue
            t = tasks[name]
            oracle, cases = (t.then[1], t.then[2] + t.then[3]) if stage else (t.model, t.examples + t.hidden)
            data = max((c for c in cases if oracle(c) is not None), key=len)
            sources["python"] = sources["larp"]
            row = {}
            for lang, texts in sources.items():
                for i, text in enumerate(sorted(texts)):
                    (place := Path(work) / f"{name}{stage}{lang}{i}").mkdir()
                    built, _, exe = tools[lang].build(place, text)
                    if not built or trial(exe, data, oracle(data)):
                        continue
                    runs = [sample(exe, data) for _ in range(opt.rounds)]
                    size = 0 if lang == "python" else os.path.getsize(exe) / 1024
                    row.setdefault(lang, []).append((median(r[0] for r in runs), median(r[1] for r in runs), size))
            if len(row) < 3:
                print(f"{name}/{stage}: no program runs in {sorted(tools.keys() - row.keys())}")
                continue
            (a, am, asize), (b, bm, bsize), (c, cm, _) = ([median(v) for v in zip(*row[k])] for k in ("larp", "rust", "python"))
            ratios.append((a / b, a / c, am / bm))
            print(f"{name + '/' + str(stage):16}{a:9.1f}{b:9.1f}{c:9.1f}{a / b:7.2f}{am:13.1f}{bm:7.1f}{cm:9.1f}{asize:12.0f}{bsize:6.0f}")
    print("geometric mean: cycles {:.2f} of Rust and {:.3f} of CPython, memory {:.2f} of Rust".format(
        *map(geometric_mean, zip(*ratios))))


if __name__ == "__main__":
    main()
