"""Run the programs that models wrote in earlier pilots again. Spends no tokens.

    python bench/agents/replay_plain.py bench/agents/heldout-1.json

Every recorded first submission in Python or the plain form goes through the
current compiler and the cases of its task. Programs that CPython runs
correctly count as the goal. Tasks seen here are no longer held out.
"""
import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import re
import tempfile

from heldout import HELDOUT
from run import ROOT, Larp, Python, trial
from tasks import TASKS


def main():
    cli = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    cli.add_argument("files", nargs="+", type=Path)
    cli.add_argument("--compiler", type=Path, default=ROOT / "larp.exe")
    cli.add_argument("--all", action="store_true", help="repairs too, not only first submissions")
    cli.add_argument("--jobs", type=int, default=4)
    cli.add_argument("--keep", type=Path, help="folder for the programs that fail")
    opt = cli.parse_args()
    tasks = {t.name: t for t in (*TASKS, *HELDOUT)}
    programs = {}
    for file in opt.files:
        for run in json.loads(file.read_text(encoding="utf-8"))["runs"]:
            for log in run.get("log", [])[:None if opt.all else 1]:
                if run["lang"] in ("larp", "python") and not log["source"].lstrip().startswith(("(", ";")):
                    programs[log["source"], run["task"], run["stage"]] = run["lang"]
    larp, python, seen, rows = Larp(opt.compiler.resolve(), ""), Python(), Counter(), []

    def one(job):
        n, ((source, name, stage), lang) = job
        t = tasks[name]
        oracle, cases = (t.then[1], t.then[2] + t.then[3]) if stage else (t.model, t.examples + t.hidden)
        folder = Path(work) / str(n)
        verdict = []
        for tool in (larp, python):
            (place := folder / tool.name).mkdir(parents=True)
            built, text, exe = tool.build(place, source)
            verdict.append(next(filter(None, (trial(exe, d, oracle(d)) for d in cases)), None) if built
                           else "does not compile: " + re.sub(r"^.*?larp:", "", text.decode("utf-8", "replace").strip()))
        mine, theirs = verdict
        seen[lang, "both right" if not mine and not theirs else "only Larp" if not mine else
             "only CPython" if not theirs else "both wrong"] += 1
        if mine and not theirs:
            rows.append((mine.splitlines()[0][:230], lang, name, stage, source))

    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as work:
        with ThreadPoolExecutor(opt.jobs) as pool:
            list(pool.map(one, enumerate(programs.items())))
    for why, lang, name, stage, _ in sorted(rows, key=lambda r: r[0].split("E_")[-1]):
        print(f"{name}/{stage} ({lang}): {why}")
    for key, n in sorted(seen.items()):
        print(f"{n:5}  {' '.join(key)}")
    if opt.keep:
        opt.keep.mkdir(parents=True, exist_ok=True)
        for i, (why, lang, name, stage, source) in enumerate(rows):
            (opt.keep / f"{name}-{stage}-{i}.larp").write_text(f"{source}\n# {why}\n", encoding="utf-8")


if __name__ == "__main__":
    main()
