"""Small random edits of real programs, such as a model might get wrong.

    python tools/mutate.py --count 20000 --seed 3
    python tools/mutate.py --count 20000 --old path/to/older/larp.exe

Most of them do not compile any more. The compiler must survive all of them and
say what is wrong. Programs that still compile must print the same in the
evaluator, as generated code and in the model. With --old, both compilers must
also agree on the first diagnostic. Programs that touch the system are left out.
"""
import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import copy
import json
import os
from pathlib import Path
import random
import re
import subprocess as sp
import tempfile

from fuzz import ROOT, Backends, Generator
import reference

FUEL = 100_000
TOKEN = re.compile(r"\"(?:[^\"\\]|\\.)*\"|;[^\n]*|[()]|'(?:\\.|[^\\])'|[^\s()\";]+|\s+")
SPARE = """0 1 -1 2.5 300 18446744073709551615 true x b "a" 'a' u8 i32 u64 f64 bool void text T main + get put set let var
           (ro u8) (ro (box P)) (rw u8) (list u8) (!) (buf q u8 4) (list q u8) (dict d 3) (print 1) (ints) (lines) (len b) (break)
           (return) (return 1) (slice b 0 2) (do) (chunks 3) (read b) (if true 1 2) (f32 1)"""


def parse(source):
    stack = [[]]
    for t in TOKEN.findall(source):
        if t == "(":
            stack.append([])
        elif t == ")":
            last = stack.pop()
            stack[-1].append(last)
        elif t.strip() and t[0] != ";":
            stack[-1].append(t)
    return stack[0]


def show(n):
    return "(" + " ".join(map(show, n)) + ")" if isinstance(n, list) else n


def lists(n):
    """Every list that is not empty, outer ones first."""
    return [n] * bool(n) + [x for child in n if isinstance(child, list) for x in lists(child)]


def sources(compiler):
    """Programs that only read, write and take arguments."""
    found = [p.read_text(encoding="utf-8") for folder in ("examples", "bench", "bench/kernels")
             for p in sorted((ROOT / folder).glob("*.larp"))]
    for path in sorted((ROOT / "tests").glob("*.rs")):
        for m in re.finditer(r'"((?:[^"\\]|\\.)*)"', path.read_text(encoding="utf-8")):
            text = re.sub(r"\\\n\s*", "", m[1]).replace('\\"', '"').replace("\\\\", "\\")
            if text.startswith("(") and text.count("(") == text.count(")"):
                found.append(text)
    requests = "\n".join(json.dumps({"op": "check", "source": s}) for s in found)
    out = sp.run([compiler, "serve"], input=requests.encode(), capture_output=True, check=True).stdout
    for source, reply in zip(found, map(json.loads, out.splitlines()), strict=True):
        if reply["ok"]:
            effects = {e for f in reply["result"]["functions"] for e in f["effects"]}
            if effects <= {"in", "out", "args"}:
                yield parse(source)


def mutate(r, tree, spare):
    fresh = lambda items: copy.deepcopy(r.choice(items))
    for _ in range(r.choice((1, 1, 1, 2))):
        if not (places := lists(tree)):
            break
        n = r.choice(places)
        i, what = r.randrange(len(n)), r.random()
        if what < .25:
            del n[i]
        elif what < .5:
            n[i] = fresh(spare)
        elif what < .6:
            n.insert(i, fresh(spare))
        elif what < .7:
            n.insert(i, n[i])
        elif what < .85:
            n[i] = fresh(r.choice(places))
        else:
            j = r.randrange(len(n))
            n[i], n[j] = n[j], n[i]
    return " ".join(map(show, tree))


def main():
    cli = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    cli.add_argument("--count", type=int, default=5000)
    cli.add_argument("--seed", type=int, default=1)
    cli.add_argument("--jobs", type=int, default=os.cpu_count() // 2)
    cli.add_argument("--old", type=Path, help="another compiler that should give the same diagnostics")
    cli.add_argument("--compiler", type=Path, default=ROOT / ("larp.exe" if os.name == "nt" else "target/release/larp"))
    opt = cli.parse_args()
    trees, spare = list(sources(opt.compiler.resolve())), parse(SPARE)
    seen, bad = Counter(), []

    def check(seed):
        r = random.Random(seed)
        source, g = mutate(r, copy.deepcopy(r.choice(trees)), spare), Generator(seed)
        stdin, args = g.stdin(), g.args()
        got = {"eval": backends.eval(source, stdin, args, fuel=FUEL)}
        if opt.old:
            got["old"] = old.eval(source, stdin, args, fuel=FUEL)
        kind = got["eval"][0]
        if kind == "rejected":
            seen["rejected " + got["eval"][1]["code"]] += 1
            got = {k: (v[0], v[1]["code"], v[1]["start"]) if v[0] == "rejected" else v for k, v in got.items()}
        elif isinstance(kind, str):
            seen[kind] += 1
            return
        else:
            got["fast"] = backends.run("fast", source, stdin, args)
            try:
                got["model"] = reference.run(source, stdin, args, FUEL)
            except reference.Unsupported:
                seen["model declined"] += 1
            if os.name == "posix":
                got = {k: (v[0] & 255, *v[1:]) for k, v in got.items()}
            seen["equal"] += 1
        if len(set(got.values())) > 1:
            bad.append((source, stdin, args, got))

    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as folder:
        backends = Backends(opt.compiler.resolve(), folder)
        old = opt.old and Backends(opt.old.resolve(), folder)
        with ThreadPoolExecutor(opt.jobs) as pool:
            list(pool.map(check, range(opt.seed, opt.seed + opt.count)))
    for key, n in seen.most_common():
        print(f"{n:7}  {key}")
    for source, stdin, args, got in sorted(bad, key=lambda b: len(b[0]))[:5]:
        print(f"\n{source}\nstdin {stdin!r} args {args}", *(f"{k}: {v}" for k, v in got.items()), sep="\n")
    if bad:
        raise SystemExit(f"{len(bad)} disagreements")


if __name__ == "__main__":
    main()
