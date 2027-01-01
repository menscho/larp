"""The edit loop of Larp 0.6 against an older compiler, on Windows x64.

Every edited program is checked with the inputs T-1, T, T and T+1, so an
executable left over from another threshold always fails. The new compiler also
runs as a second copy of itself. Its difference from the first copy is noise.
"""
import argparse
import json
import os
from pathlib import Path
import platform
import random
import shutil
from statistics import median
import subprocess as sp
import tempfile
from time import perf_counter_ns
import zipfile

from agent_check import FILES, measure
from compare import LARP, ROOT
from race import pin

EXAMPLES = [(ROOT / f"examples/{stem}.larp").read_text(encoding="utf-8") for stem in FILES]


def p95(values):
    return sorted(values)[min(len(values) - 1, int(len(values) * .95))]


def compare(a, b):
    """Median ratio b/a of paired samples with a bootstrap interval."""
    rng = random.Random(1)
    ratios = [y / x for x, y in zip(a, b)]
    medians = sorted(median(rng.choices(ratios, k=len(ratios))) for _ in range(2000))
    return {"ratio": round(median(ratios), 4), "low": round(medians[50], 4), "high": round(medians[1949], 4)}


def summary(rows, base="old"):
    out = {k: {"median": round(median(v), 4), "p95": round(p95(v), 4), "samples": [round(x, 4) for x in v]}
           for k, v in rows.items() if v}
    if rows.get(base) and rows.get("new"):
        out["new_over_old"] = compare(rows[base], rows["new"])
    if rows.get("again") and rows.get("new"):
        out["same_binary"] = compare(rows["new"], rows["again"])
    return out


def processes(compilers, folder, rounds, cpu):
    """Fresh processes: milliseconds from launch to exit."""
    env = dict(os.environ, LARP_CACHE_DIR=str(folder / "index"))
    env.pop("LARP_ZIG", None)
    check = ROOT / "examples/sieve.larp"

    def timed(cmd, text=None, want=None):
        start = perf_counter_ns()
        out = sp.run(cmd, input=text, capture_output=True, cwd=folder, env=env, timeout=60)
        took = (perf_counter_ns() - start) / 1e6
        assert out.returncode == 0, (cmd, out)
        assert want is None or out.stdout == want, (cmd, out.stdout, want)
        return took, out.stdout

    def threshold(key, i, *flags):
        t = 200 + i
        source = f"(print (count x (ints) (>= x {t})))\n".encode()
        exe = folder / f"edit-{key}{len(flags)}.exe"
        took, out = timed([compilers[key], "build", "-", "--json", "-o", exe, *flags], source)
        assert not json.loads(out)["up_to_date"]
        numbers = f"{t - 1} {t} {t} {t + 1}".encode()
        assert sp.run([exe], input=numbers, capture_output=True).stdout == b"3\n", "stale output"
        return took, [compilers[key], "build", "-", "--json", "-o", exe, *flags], source, numbers

    rows = {}

    def add(name, key, value):
        rows.setdefault(name, {}).setdefault(key, []).append(value)

    for i in range(-1, rounds):
        order = list(compilers)
        order = order[i % len(order):] + order[:i % len(order)]
        for key in order:
            add_if = (lambda *a: None) if i < 0 else add
            add_if("start", key, timed([compilers[key], "--version"])[0])
            add_if("check", key, timed([compilers[key], "check", check])[0])
            took, command, source, numbers = threshold(key, i)
            add_if("edit_optimized", key, took)
            took, out = timed(command, source)
            assert json.loads(out)["up_to_date"]
            add_if("unchanged_build", key, took)
            file = folder / f"{key}.larp"
            file.write_bytes(source.replace(b"count", b"  count"))
            add_if("edit_and_run", key, timed([compilers[key], "run", file], numbers, b"3\n")[0])
            if key != "old":
                add_if("edit_fast", key, threshold(key, i, "--backend", "fast")[0])
                add_if("edit_and_eval", key, timed([compilers[key], "eval", file], numbers, b"3\n")[0])
    return {"logical_processor": cpu, "milliseconds": {k: summary(v) for k, v in rows.items()}}


class Server:
    def __init__(self, compiler):
        self.p = sp.Popen([compiler, "serve"], stdin=sp.PIPE, stdout=sp.PIPE)

    def ask(self, **request):
        data = json.dumps(request).encode() + b"\n"
        start = perf_counter_ns()
        self.p.stdin.write(data)
        self.p.stdin.flush()
        line = self.p.stdout.readline()
        took = (perf_counter_ns() - start) / 1e6
        reply = json.loads(line)
        assert reply["ok"], reply
        return took, line.decode(), reply

    def close(self):
        self.p.stdin.close()
        self.p.wait(10)


def program(n):
    fns = [f"(fn step{i} ((x u64) (y u64)) u64 (if (> x y) (- x y) (+ (* x {i + 3}) y)))" for i in range(n)]
    return "\n".join(fns) + f"\n(print (count x (ints) (>= (step{n - 1} x 0) 200)))\n"


def server(compilers, rounds, tokens):
    """One function changes in a document that stays open."""
    out = {}
    for n in (1, 10, 100, 1000):
        rows, size = {}, {}
        text = program(n)
        old, new = Server(compilers["old"]), Server(compilers["new"])
        old.ask(id=0, op="open", source=text)
        rev = new.ask(id=0, op="open", source=text, reply="brief")[2]["result"]["rev"]
        for i in range(rounds + 20):
            # Distinct results, so that an edit which did nothing would show.
            edit = f"(fn step{n - 1} ((x u64) (y u64)) u64 (if (> x y) (+ x {i}) y))"
            numbers = f"{199 - min(i, 199)} {200 - min(i, 200)} {500}"
            want = f"{sum(int(v) > 0 and int(v) + i >= 200 for v in numbers.split())}\n"
            samples = {"old_patch": old.ask(id=i, op="patch", source=edit)}
            samples["apply"] = new.ask(id=i, op="apply", base=rev, edits=[{"put": edit}])
            rev = samples["apply"][2]["result"]["rev"]
            again = edit.replace("(> x y)", "(!= x y)")
            samples["apply_run"] = new.ask(id=i, op="apply", base=rev, edits=[{"put": again}], run={"stdin": numbers})
            result = samples["apply_run"][2]["result"]
            rev = result["rev"]
            assert result["run"]["stdout"] == want, (result, want)
            samples["validate"] = new.ask(id=i, op="validate", source=text)
            samples["old_validate"] = old.ask(id=i, op="validate", source=text)
            for k, (took, line, _) in samples.items():
                if i >= 20:
                    rows.setdefault(k, []).append(took)
                size[k] = tokens(line)
        old.close()
        new.close()
        out[str(n)] = {k: {"median_ms": round(median(v), 4), "p95_ms": round(p95(v), 4), "reply_tokens": size[k]}
                       for k, v in rows.items()}
        print(n, out[str(n)], flush=True)
    return out


def throughput(compilers, rounds, cpus):
    rows = {k: [] for k in compilers}
    payload = b"".join((json.dumps({"id": i, "op": "validate", "source": EXAMPLES[i % len(FILES)]}) + "\n").encode()
                       for i in range(2046))
    for i in range(-1, rounds):
        pin(cpus[i % len(cpus)])
        order = list(compilers)
        for key in order[i % 3:] + order[:i % 3]:
            r = measure(compilers[key], payload, 2046, minimal=True)
            if i >= 0:
                rows[key].append(r["cycles"] / 1e6)
    return summary(rows)


def counter():
    try:
        import tiktoken
        return lambda text, e=tiktoken.get_encoding("o200k_base"): len(e.encode(text))
    except ImportError:
        return lambda text: None


def main():
    cli = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    cli.add_argument("--rounds", type=int, default=30)
    cli.add_argument("--cpus", nargs="+", type=int, default=[2, 4, 6, 8])
    cli.add_argument("--compiler", type=Path, default=LARP)
    cli.add_argument("--original", type=Path, default=ROOT / "out/larp-0.5.0-cli-windows-x64.zip")
    cli.add_argument("--output", type=Path, default=ROOT / "bench/windows-edits.json")
    opt = cli.parse_args()
    with tempfile.TemporaryDirectory() as work:
        work = Path(work)
        with zipfile.ZipFile(opt.original) as archive:
            old = Path(archive.extract("larp.exe", work / "old"))
        # The folder of an executable changes its start time, so all share one.
        compilers = {"old": work / "old.exe", "new": work / "new.exe", "again": work / "again.exe"}
        for key, path in compilers.items():
            shutil.copyfile(old if key == "old" else opt.compiler, path)
        result = {"platform": platform.platform(), "processor": platform.processor(), "rounds": opt.rounds,
                  "versions": {k: sp.check_output([v, "--version"], text=True).strip() for k, v in compilers.items()},
                  "compiler_bytes": {k: v.stat().st_size for k, v in compilers.items() if k != "again"}}
        # Affinity can only be set for this process, so the free run comes first.
        for name, cpu in (("unpinned", None), ("pinned", opt.cpus[0])):
            pin(cpu)
            folder = work / name
            folder.mkdir()
            result[name] = processes(compilers, folder, opt.rounds, cpu)
            for k, v in result[name]["milliseconds"].items():
                print(f"{name:9} {k:16}", {a: b.get("median", b) for a, b in v.items()}, flush=True)
            left = [f for f in folder.rglob(".larp-*")]
            assert not left, left
        result["server"] = server(compilers, max(opt.rounds, 100), counter())
        result["validate_mcycles"] = throughput(compilers, opt.rounds, opt.cpus)
        print({k: v.get("median", v) for k, v in result["validate_mcycles"].items()})
    opt.output.write_text(json.dumps(result, indent=1) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
