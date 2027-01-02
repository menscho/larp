"""Regrade the saved second pilot's first attempts with the current evaluator."""
import argparse
import json
import os
from pathlib import Path
import subprocess as sp

from tasks import TASKS

ROOT = Path(__file__).resolve().parents[2]
LARP = ROOT / ("larp.exe" if os.name == "nt" else "target/release/larp")


def grade(server, source, task, stage):
    oracle, examples, hidden = task.then[1:4] if stage else (task.model, task.examples, task.hidden)
    for i, data in enumerate(examples + hidden):
        run = {"stdin": data.decode("latin-1"), "encoding": "latin-1",
               "max_output": 16 << 20, "fuel": 10_000_000_000}
        request = {"op": "run", "source": source, "run": run}
        server.stdin.write(json.dumps(request).encode() + b"\n")
        server.stdin.flush()
        reply = json.loads(server.stdout.readline())
        if not reply["ok"]:
            return reply["diagnostics"][0]["code"]
        row = reply["result"]
        if row["status"] != "exited":
            return row["status"]
        want = oracle(data)
        if want is None:
            if row["exit"]:
                continue
        elif not row["exit"] and row["stdout"].encode("latin-1").replace(b"\r\n", b"\n") == want:
            continue
        return f"case {i}"
    return None


def repair(source):
    p = sp.run([LARP, "fix", "-", "--json"], input=source.encode(), capture_output=True, timeout=30)
    if p.returncode not in (0, 1):
        p.check_returncode()
    result = json.loads(p.stdout)
    return result["source"] if result["ok"] else source


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--fix", action="store_true", help="also grade one automatic repair before any case feedback")
    opt = cli.parse_args()
    pilot = json.loads(Path(__file__).with_name("haiku-2-larp.json").read_text(encoding="utf-8"))
    tasks = {t.name: t for t in TASKS}
    rows = pilot["runs"]
    expected = {(name, sample, stage) for name, task in tasks.items()
                for sample in range(pilot["samples"]) for stage in range(1 + bool(task.then))}
    assert len(rows) == len(expected) and {(r["task"], r["sample"], r["stage"]) for r in rows} == expected
    passed = changes = repaired = 0
    with sp.Popen([LARP, "serve"], stdin=sp.PIPE, stdout=sp.PIPE) as server:
        for r in rows:
            source = r["log"][0]["source"]
            fixed = repair(source) if opt.fix else source
            problem = grade(server, source, tasks[r["task"]], r["stage"])
            passed += problem is None
            if problem or not r["first_correct"]:
                print(r["task"], r["sample"], r["stage"], problem or "now passes", flush=True)
            if fixed != source:
                changes += 1
                problem = grade(server, fixed, tasks[r["task"]], r["stage"])
                print("after fix", r["task"], r["sample"], r["stage"], problem or "passes", flush=True)
            repaired += problem is None
    assert server.returncode == 0
    print("first attempts", passed, "of", len(rows), "on current cases")
    if opt.fix:
        print("after automatic repair", repaired, "of", len(rows), "with", changes, "changed sources")
