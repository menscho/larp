"""Programs that models wrote, changed at random and compared with CPython.

    python tools/remix.py --count 5000 --seed 1

Each program comes from the recorded pilots in bench/agents and gets a few
random edits of its syntax tree, so it looks like code that people write but
nobody has tested. Larp may reject a program with an error before it starts,
and the summary counts the reasons. If it runs one, it must print what CPython
prints and end the same way. Spends no tokens.
"""
import argparse
import ast
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import copy
import json
import os
from pathlib import Path
import random
import re
import subprocess as sp
import sys
import tempfile

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "bench/agents"))
from heldout import HELDOUT  # noqa: E402
from tasks import TASKS  # noqa: E402

NUMBERS = [0, 1, 2, 3, -1, 7, 10, 255, 1000, 0.5, 2.0, 1e9]
TEXTS = ["", " ", "a", ",", "\n", "0", "12", "ab c"]
ORDER = [ast.Lt, ast.LtE, ast.Gt, ast.GtE, ast.Eq, ast.NotEq]
ARITH = [ast.Add, ast.Sub, ast.Mult, ast.FloorDiv, ast.Mod, ast.BitAnd, ast.BitXor]


def programs():
    tasks = {t.name: t for t in (*TASKS, *HELDOUT)}
    found = {}
    for file in sorted((ROOT / "bench/agents").glob("*.json")):
        for run in json.loads(file.read_text(encoding="utf-8")).get("runs", []):
            for log in run.get("log", []):
                if run["lang"] in ("python", "larp") and not log["source"].lstrip().startswith(("(", ";")):
                    t = tasks[run["task"]]
                    cases = (t.then[2] + t.then[3]) if run["stage"] else (t.examples + t.hidden)
                    try:
                        found[log["source"]] = ast.parse(log["source"]), [c for c in cases if len(c) < 3000]
                    except SyntaxError:
                        pass
    return list(found.values())


def edit(r, tree, pool):
    """One small change somewhere in the tree."""
    nodes = [n for n in ast.walk(tree) if not isinstance(n, (ast.Import, ast.ImportFrom, ast.alias))]
    for _ in range(50):
        n, k = r.choice(nodes), r.random()
        if isinstance(n, ast.Constant) and type(n.value) in (int, float, str):
            n.value = r.choice(NUMBERS) if type(n.value) is not str else r.choice(TEXTS)
        elif isinstance(n, ast.Compare) and type(n.ops[0]) in ORDER:
            n.ops[0] = r.choice(ORDER)()
        elif isinstance(n, (ast.BinOp, ast.AugAssign)) and k < .5:
            n.op = r.choice(ARITH)()
        elif isinstance(n, ast.BinOp):
            n.left, n.right = n.right, n.left
        elif isinstance(n, ast.BoolOp):
            n.op = ast.And() if isinstance(n.op, ast.Or) else ast.Or()
        elif isinstance(n, ast.If) and n.orelse and k < .5:
            n.body, n.orelse = n.orelse, n.body
        elif isinstance(n, (ast.If, ast.While, ast.IfExp)) and not isinstance(n, ast.While):
            n.test = ast.UnaryOp(ast.Not(), n.test)
        elif isinstance(n, ast.Name) and isinstance(n.ctx, ast.Load):
            names = [x.id for x in nodes if isinstance(x, ast.Name) and isinstance(x.ctx, ast.Store)]
            if not names:
                continue
            n.id = r.choice(names)
        elif isinstance(body := getattr(n, "body", None), list) and len(body) > 1:
            i, j = r.randrange(len(body)), r.randrange(len(body))
            if k < .3:
                del body[i]
            elif k < .6:
                body.insert(i, copy.deepcopy(body[j]))
            elif k < .8:
                body[i], body[j] = body[j], body[i]
            else:
                other = [x for x in ast.walk(r.choice(pool)[0]) if isinstance(x, (ast.Assign, ast.Expr, ast.For, ast.If))]
                body.insert(i, copy.deepcopy(r.choice(other)))
        else:
            continue
        return


def run(command, data):
    try:
        p = sp.run(command, input=data, capture_output=True, timeout=5)
    except sp.TimeoutExpired:
        return None
    return p.returncode, p.stdout.replace(b"\r\n", b"\n"), p.stderr.decode("utf-8", "replace").strip()


def plain(text):
    # On Windows only CPython turns a line feed into two bytes, and only in text.
    return text.replace(b"\r", b"") if os.name == "nt" else text


def main():
    cli = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    cli.add_argument("--count", type=int, default=1000)
    cli.add_argument("--seed", type=int, default=1)
    cli.add_argument("--jobs", type=int, default=4)
    cli.add_argument("--edits", type=int, default=2, help="the most changes to one program")
    cli.add_argument("--compiler", type=Path, default=ROOT / ("larp.exe" if os.name == "nt" else "larp"))
    opt = cli.parse_args()
    larp, pool, seen, why, bad = opt.compiler.resolve(), programs(), Counter(), Counter(), []

    def one(seed):
        r = random.Random(seed)
        tree, cases = copy.deepcopy(r.choice(pool))
        for _ in range(r.randint(0, opt.edits)):
            edit(r, tree, pool)
        source, data = ast.unparse(tree), r.choice(cases or [b""])
        file, script = Path(folder) / f"{seed}.larp", Path(folder) / f"{seed}.py"
        file.write_text(source, encoding="utf-8", newline="\n")
        got = run([larp, "run", file], data)
        if got and got[0] == 1 and (e := re.search(r"  (E_\w+)  (.*)", got[2])):
            seen["rejected"] += 1
            why[e[1] + " " + re.sub(r"\d+", "_", e[2])[:80]] += 1
            return
        script.write_text(source, encoding="utf-8", newline="\n")
        want = run([sys.executable, "-I", "-S", "-X", "utf8", script], data)
        file.unlink(missing_ok=True)
        script.unlink(missing_ok=True)
        if want is None:
            seen["CPython takes too long"] += 1
        elif got is None:
            bad.append((seed, source, data, want, got))
        elif "R_OVERFLOW" in got[2] or "R_MEMORY" in got[2] or "R_STACK" in got[2]:
            seen["beyond the limits of Larp"] += 1
        elif re.search(r"NameError: name '(sys|math|deque|Counter|defaultdict|\w*heap\w*)' is", want[2]):
            seen["Larp needs no import"] += 1
        elif (got[0] == 0) == (want[0] == 0) and plain(got[1]) == plain(want[1]):
            seen["equal" if got[0] == 0 else "equal, both fail"] += 1
        else:
            bad.append((seed, source, data, want, got))

    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as folder, ThreadPoolExecutor(opt.jobs) as jobs:
        list(jobs.map(one, range(opt.seed, opt.seed + opt.count)))
    for key, n in seen.most_common():
        print(f"{n:6}  {key}")
    for key, n in why.most_common(25):
        print(f"{n:10}  {key}")
    for seed, source, data, want, got in sorted(bad, key=lambda b: len(b[1]))[:6]:
        print(f"\nseed {seed}, stdin {data[:200]!r}\n{source}\nwant {str(want)[-600:]}\ngot  {str(got)[-600:]}")
    if bad:
        raise SystemExit(f"{len(bad)} differ: {sorted(b[0] for b in bad)[:60]}")


if __name__ == "__main__":
    main()
