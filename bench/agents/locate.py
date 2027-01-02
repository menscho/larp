"""Measure discovery, edit and verification on the five fixed editing tasks."""
import argparse
import subprocess as sp
import sys
from pathlib import Path

from edits import LARP, ROOT, TASKS, ask

# These are fixed hints. An agent may need more than one query.
QUERIES = {"words": "(min ", "maze": "'#'", "route": "(connect ", "stats": "(fixed ", "index": "(letter "}


def measure(server, task, method):
    name, _, edits, public, hidden = task
    source = (ROOT / f"examples/{name}.larp").read_text(encoding="utf-8")
    trace = []

    def request(**fields):
        reply, _ = ask(server, trace, **fields)
        assert reply["ok"], (name, reply)
        return reply["result"]

    rev = request(op="open", source=source, reply="brief")["rev"]
    if method == "find":
        page = request(op="find", base=rev, text=QUERIES[name])
        assert page["rev"] == rev and "next" not in page
        context = [m["text"] for m in page["matches"]]
    else:
        # Use the existing named lookup where the edit is inside a function.
        context = [request(op="get", **({"name": "feed"} if name == "index" else {}))["source"]]
    assert all(any(old in line for line in context) for old, _ in edits), (name, context)
    result = request(op="apply", base=rev, edits=[{"replace": pair} for pair in edits], cases=public)
    assert result["cases"]["passed"] == len(public)
    assert request(op="run", cases=hidden)["passed"] == len(hidden)
    return trace


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--compiler", type=Path, default=LARP)
    cli.add_argument("--tokens", action="store_true", help="also count JSON Lines with o200k_base")
    opt = cli.parse_args()
    metrics = {"bytes": len}
    if opt.tokens:
        sys.path.insert(0, str(ROOT / "bench"))
        from release06 import counter
        count = counter()
        if count("test") is None:
            cli.error("the optional tokenizer is unavailable")
        metrics["JSON text tokens"] = lambda line: count(line.decode())
    with sp.Popen([opt.compiler.resolve(), "serve"], stdin=sp.PIPE, stdout=sp.PIPE) as server:
        for method in ("get", "find"):
            traces = [measure(server, t, method) for t in TASKS]
            for label, size in metrics.items():
                cold = sum(size(line) for trace in traces for line in trace)
                warm = sum(size(line) for trace in traces for line in trace[2:])
                print(method, len(traces), "passed,", label, "including open", cold, "already open", warm)
    assert server.returncode == 0
