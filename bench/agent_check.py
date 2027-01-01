"""Compare batched Larp checks using the same inputs and a fresh server per run."""
import argparse
import ctypes as ct
import json
from pathlib import Path
from statistics import median
import subprocess as sp
from time import perf_counter_ns

from compare import ROOT, LARP, get_cycles, peak_memory
from race import BASE, pin, round_order, schedule


FILES = ["hello", "copy", "lines", "scale", "sieve", "sum"]


def measure(compiler, payload, count, *, minimal=False):
    start = perf_counter_ns()
    with sp.Popen([compiler, "serve"], stdin=sp.PIPE, stdout=sp.PIPE, stderr=sp.PIPE) as p:
        stdout, stderr = p.communicate(payload, timeout=30)
        wall_ms = (perf_counter_ns() - start) / 1e6
        cycles = ct.c_uint64()
        if not get_cycles(int(p._handle), ct.byref(cycles)):
            raise ct.WinError(ct.get_last_error())
        memory = peak_memory(int(p._handle))
    rows = stdout.splitlines()
    if p.returncode or stderr or len(rows) != count:
        raise RuntimeError(f"server error {p.returncode}, {len(rows)} replies, {stderr!r}")
    for i, line in enumerate(rows):
        reply = json.loads(line)
        valid = reply == {"id": i, "ok": True} if minimal else (
            reply.get("id") == i and reply["ok"] and reply["result"]["functions"])
        if not valid:
            raise RuntimeError(f"incorrect reply for request {i}")
    return {"cycles": cycles.value, "wall_ms": round(wall_ms, 4),
            "response_bytes": len(stdout), **memory}


def run(args):
    cpus = args.cpus or [args.cpu]
    pin(cpus[0])
    programs = [(ROOT / "examples" / f"{stem}.larp").read_text(encoding="utf-8") for stem in FILES]
    payload = b"".join(
        (json.dumps({"op": "check", "source": programs[i % len(FILES)], "id": i}) + "\n").encode()
        for i in range(args.requests)
    )
    tools = {"base": BASE, "larp": LARP}
    out = {"logical_processors": cpus, "rounds": args.rounds, "warmups": 1,
           "order": "alternate starting compiler on each visit", "examples": FILES, "requests": args.requests,
           "input_bytes": len(payload), "compilers": {}}
    for lang, compiler in tools.items():
        out["compilers"][lang] = {
            "version": sp.check_output([compiler, "--version"], text=True).strip(), "samples": []}
        measure(compiler, payload, args.requests)
    for trial in range(args.rounds):
        for lang in round_order(trial, cpus, list(tools)):
            out["compilers"][lang]["samples"].append(measure(tools[lang], payload, args.requests))
    for row in out["compilers"].values():
        row["median"] = {k: median(s[k] for s in row["samples"]) for k in row["samples"][0]}
        print(row["version"], row["median"])
    args.output.parent.mkdir(exist_ok=True, parents=True)
    args.output.write_text(json.dumps(out, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    cli = argparse.ArgumentParser()
    cli.add_argument("--requests", default=2046, type=int)
    cli.add_argument("--rounds", default=12, type=int)
    schedule(cli)
    cli.add_argument("--output", type=Path, default=ROOT / "out/compare/agent.json")
    opts = cli.parse_args()
    if opts.requests < 1 or opts.rounds < 1:
        cli.error("requests and rounds must be positive")
    run(opts)
