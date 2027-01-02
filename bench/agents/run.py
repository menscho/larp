"""A small pilot: can a model solve the tasks in Larp, Rust, Zig and Blood?

    python bench/agents/run.py --model haiku --langs larp rust zig blood

Each run is a minimal agent loop without tools. The model sees the brief, one
language card, its last program and the compiler's or the public examples'
complaint. It has one submission and at most four repairs. Hidden cases decide,
and their content is never shown. This calls the `claude` command and spends
tokens of its account. Generated programs run on this computer with a time limit.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import re
import subprocess as sp
import sys
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "bench"))
from race import BLOOD, ZIG_PEER, blood_env, rust_env  # noqa: E402
from tasks import TASKS  # noqa: E402

GUIDE = Path.home() / ".claude/skills/blood/SKILL.md"
RULES = ("You write complete small programs in {lang}. Answer with exactly one code block that holds the whole "
         "program, and nothing else. No explanation.")


def blood_card():
    text = GUIDE.read_text(encoding="utf-8")
    start, end = text.index("## Write this"), text.index("<!-- END GENERATED")
    pitfalls = text[text.index("## Pitfalls"):text.index("## The CLI")]
    return ("The program is one file main.blood that begins with `namespace task.main`. Its entry is `pub fn main()`. "
            "It is compiled with Blood 0.0.28.\n\n" + text[start:end] + "\n" + pitfalls)


class Larp:
    name, block = "Larp", "larp"

    def __init__(self, compiler, card):
        self.compiler, self.card = compiler, card

    def build(self, folder, source):
        file, exe = folder / "main.larp", folder / "main.exe"
        file.write_text(source, encoding="utf-8")
        p = sp.run([self.compiler, "check", file], capture_output=True, timeout=60)
        if p.returncode == 0:
            p = sp.run([self.compiler, "build", file, "-o", exe], capture_output=True, timeout=120)
        return p.returncode == 0, p.stdout + p.stderr, exe


class Rust:
    name, block = "Rust", "rust"
    card = "Rust 1.101, edition 2024, standard library only, one file with `fn main`."

    def build(self, folder, source):
        file, exe = folder / "main.rs", folder / "main.exe"
        file.write_text(source, encoding="utf-8")
        p = sp.run(["rustc", "--edition", "2024", "-O", "-A", "warnings", "-o", exe, file],
                   capture_output=True, timeout=120, env=rust_env(), cwd=folder)
        return p.returncode == 0, p.stderr, exe


class Zig:
    name, block = "Zig", "zig"
    card = (Path(__file__).parent / "zig.md").read_text(encoding="utf-8")

    def build(self, folder, source):
        file, exe = folder / "main.zig", folder / "main.exe"
        file.write_text(source, encoding="utf-8")
        p = sp.run([ZIG_PEER, "build-exe", file, "-O", "ReleaseSafe", f"-femit-bin={exe}", "--color", "off",
                    "--cache-dir", folder / "cache"], capture_output=True, timeout=180, cwd=folder)
        return p.returncode == 0, p.stderr, exe


class Blood:
    name, block = "Blood", "blood"

    def __init__(self):
        self.card = blood_card()

    def build(self, folder, source):
        exe = folder / "main.exe"
        (folder / "package.blood").write_text('Package {\n    name: "task"\n    ffi: Ffi {}\n    entry: "task.main.main"\n}\n')
        (folder / "main.blood").write_text(source, encoding="utf-8")
        p = sp.run([BLOOD, "build", "task.main.main", "--release", "-o", exe],
                   capture_output=True, timeout=180, cwd=folder, env=blood_env())
        return p.returncode == 0, p.stdout + p.stderr, exe


class Python:
    """No rival, but the floor: a language that needs no card and no types."""
    name, block = "Python", "python"
    card = "Python 3, standard library only, one file."

    def build(self, folder, source):
        file = folder / "main.py"
        file.write_text(source, encoding="utf-8")
        p = sp.run([sys.executable, "-m", "py_compile", file], capture_output=True, timeout=60)
        return p.returncode == 0, p.stderr, [sys.executable, "-X", "utf8", file]


CARDS = {"full": "docs/prefix.md", "short": "bench/agents/short.md", "plain": "docs/card.md"}


def languages(names, old, card="full"):
    guide = ROOT / CARDS[card]
    make = {"larp": lambda: Larp(ROOT / "larp.exe", guide.read_text(encoding="utf-8")),
            "larp05": lambda: Larp(old, sp.check_output([old, "spec"], text=True, encoding="utf-8")),
            "rust": Rust, "zig": Zig, "blood": Blood, "python": Python}
    return {n: make[n]() for n in names}


def trial(exe, data, want):
    """None if the program behaves like the model, else a short complaint."""
    for wait in (.1, .4, 2, 0):
        try:
            p = sp.run(exe if isinstance(exe, list) else [exe], input=data, capture_output=True, timeout=10)
            break
        except sp.TimeoutExpired:
            return "no result within 10 seconds"
        except PermissionError:  # A virus scanner can hold a new file for a moment.
            if not wait:
                raise
            time.sleep(wait)
    if want is None:
        return None if p.returncode else f"expected a non-zero exit status, got 0 and the output {p.stdout[:200]!r}"
    if p.returncode:
        return f"expected the output {want[:200]!r}, got exit status {p.returncode} and {(p.stdout + p.stderr)[:300]!r}"
    got = p.stdout.replace(b"\r\n", b"\n")
    return None if got == want else f"expected the output {want[:200]!r}, got {got[:200]!r}"


class Model:
    def __init__(self, name, folder):
        self.name, self.folder = name, folder

    def ask(self, system, prompt):
        for attempt in range(4):
            p = sp.run(["claude", "-p", "--model", self.name, "--system-prompt", system, "--tools", "",
                        "--strict-mcp-config", "--setting-sources", "", "--no-session-persistence",
                        "--output-format", "json"], input=prompt.encode(), capture_output=True, timeout=600,
                       cwd=self.folder)
            try:
                r = json.loads(p.stdout)
                if not r["is_error"]:
                    u = r["usage"]
                    tokens = {"input": u["input_tokens"] + u["cache_creation_input_tokens"] + u["cache_read_input_tokens"],
                              "output": u["output_tokens"],
                              "thinking": u.get("output_tokens_details", {}).get("thinking_tokens", 0)}
                    return r["result"], tokens, r["total_cost_usd"], next(iter(r["modelUsage"]))
            except (ValueError, KeyError):
                pass
            time.sleep(5 * 2 ** attempt)
        raise RuntimeError(f"no answer: {p.stdout[:300]!r} {p.stderr[:300]!r}")


def code(answer):
    found = re.findall(r"```[a-z]*\r?\n(.*?)```", answer, re.S)
    return max(found, key=len) if found else answer


def example(data, model):
    want = model(data)
    return f"Input {data.decode()!r} gives " + ("a non-zero exit status." if want is None else f"{want.decode()!r}.")


def solve(model, lang, task, folder, repairs):
    """Run one task with its follow-up change. Returns one row per stage."""
    system = RULES.format(lang=lang.name) + "\n\n" + lang.card
    rows, source = [], None
    stages = [(task.brief, task.model, task.examples, task.hidden)]
    if task.then:
        stages.append(task.then[:4])
    for stage, (brief, oracle, examples, hidden) in enumerate(stages):
        ask = f"Task:\n{brief}\n\nExamples:\n" + "\n".join(example(e, oracle) for e in examples)
        if stage:
            ask = f"This program works:\n```\n{source}\n```\n\n{ask}"
        row = {"task": task.name, "kind": task.kind, "stage": stage, "input": 0, "output": 0, "thinking": 0, "usd": 0.0,
               "attempts": 0, "first_builds": False, "first_correct": False, "accepted": False, "log": []}
        rows.append(row)
        try:
            prompt = ask
            for attempt in range(repairs + 1):
                answer, tokens, usd, full = model.ask(system, prompt)
                row["model"] = full
                row["attempts"] += 1
                row["usd"] += usd
                for k, v in tokens.items():
                    row[k] += v
                source = code(answer)
                work = folder / f"{stage}-{attempt}"
                work.mkdir()
                built, text, exe = lang.build(work, source)
                complaint = None
                if built:
                    for data in examples:
                        if problem := trial(exe, data, oracle(data)):
                            complaint = f"For the input {data[:200]!r}: {problem}"
                            break
                    hidden_bad = None if complaint else next(
                        (i for i, d in enumerate(hidden) if trial(exe, d, oracle(d))), None)
                    good = complaint is None and hidden_bad is None
                    row["log"].append({"source": source, "problem": complaint or (None if good else f"hidden case {hidden_bad}")})
                else:
                    complaint = "It does not compile:\n" + text.decode("utf-8", "replace").replace(str(work), "")[:3000]
                    good = False
                    row["log"].append({"source": source, "problem": complaint[:600]})
                if attempt == 0:
                    row["first_builds"], row["first_correct"] = built, good
                if good:
                    row["accepted"] = True
                if complaint is None:
                    break
                prompt = f"{ask}\n\nYour last program:\n```\n{source}\n```\n\n{complaint}\n\nCorrect the program."
        except (OSError, RuntimeError, sp.SubprocessError, ValueError) as error:
            row["error"] = repr(error)
            break
        if not row["accepted"]:
            break
    return rows


def summary(rows, stages):
    done = sum(r["accepted"] for r in rows)
    inputs, outputs = (sum(r[key] for r in rows) for key in ("input", "output"))
    return {"stages": stages, "accepted": done, "first_correct": sum(r["first_correct"] for r in rows),
            "first_builds": sum(r["first_builds"] for r in rows), "attempts": sum(r["attempts"] for r in rows),
            "repaired": sum(r["accepted"] and not r["first_correct"] for r in rows),
            "total_tokens": inputs + outputs, "input_tokens": inputs, "output_tokens": outputs,
            "thinking_tokens": sum(r.get("thinking", 0) for r in rows),
            "tokens_per_accepted": round((inputs + outputs) / done) if done else None,
            "usd": round(sum(r["usd"] for r in rows), 4),
            "errors": sum("error" in r for r in rows), "skipped": stages - len(rows)}


def main():
    cli = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    cli.add_argument("--model", default="haiku")
    cli.add_argument("--langs", nargs="+", default=["larp", "rust", "zig", "blood"],
                     choices=["larp", "larp05", "rust", "zig", "blood", "python"])
    cli.add_argument("--suite", choices=["pilot", "extended", "heldout"], default="pilot",
                     help="nobody tunes for the tasks of heldout")
    cli.add_argument("--card", choices=CARDS, default="full")
    cli.add_argument("--tasks", nargs="+")
    cli.add_argument("--samples", type=int, default=1)
    cli.add_argument("--repairs", type=int, default=4)
    cli.add_argument("--jobs", type=int, default=4, choices=range(1,5))
    cli.add_argument("--old", type=Path, help="compiler for larp05")
    cli.add_argument("--output", type=Path, required=True)
    opt = cli.parse_args()
    suite = TASKS
    if opt.suite == "extended":
        from extended import TASKS as suite, verify
        verify()
    if opt.suite == "heldout":
        from heldout import HELDOUT as suite
    names = {t.name for t in suite}
    if opt.tasks and not set(opt.tasks) <= names:
        cli.error("unknown tasks " + str(set(opt.tasks) - names))
    opt.tasks = opt.tasks or sorted(names)
    if opt.samples < 1 or opt.repairs < 0:
        cli.error("samples must be positive and repairs cannot be negative")
    langs = languages(opt.langs, opt.old, opt.card)
    lock, rows = threading.Lock(), []
    with tempfile.TemporaryDirectory(dir=ROOT / "target") as work:
        empty = Path(work) / "model"
        empty.mkdir()
        model = Model(opt.model, empty)

        def one(job):
            n, name, task = job
            folder = Path(work) / f"{name}-{task.name}-{n}"
            folder.mkdir()
            got = solve(model, langs[name], task, folder, opt.repairs)
            with lock:
                for r in got:
                    rows.append({"lang": name, "sample": n, **r})
                    print(name, task.name, r["stage"], r.get("error") or
                          f"accepted={r['accepted']} attempts={r['attempts']} in={r['input']} out={r['output']}", flush=True)
        jobs = [(n, name, task) for n in range(opt.samples) for task in suite if task.name in opt.tasks for name in langs]
        with ThreadPoolExecutor(opt.jobs) as pool:
            list(pool.map(one, jobs))
    stages = sum(1 + bool(t.then) for t in suite if t.name in opt.tasks) * opt.samples
    table = {name: summary([r for r in rows if r["lang"] == name], stages) for name in langs}
    for name in langs:
        print(name, json.dumps(table[name]))
    opt.output.write_text(json.dumps({"model": opt.model, "suite": opt.suite, "card": opt.card, "date": time.strftime("%Y-%m-%d"), "samples": opt.samples,
                                      "repairs": opt.repairs, "summary": table, "runs": rows}, indent=1) + "\n",
                          encoding="utf-8")


if __name__ == "__main__":
    main()
