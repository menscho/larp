"""Grade changes to real programs in serve. By default run fixed answers offline."""
import argparse
import json
import os
from pathlib import Path
import subprocess as sp
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
LARP = ROOT / ("larp.exe" if os.name == "nt" else "target/release/larp")

# File, brief, fixed answer, public examples, cases withheld from the prompt.
TASKS = [
    ("words", "Print only the two most frequent words. Keep first occurrence as the tie-break.",
     [("(min 10 (len d))", "(min 2 (len d))")],
     [{"stdin": "a c b b b c", "stdout": "b 3\nc 2\n"}],
     [{"stdin": "", "stdout": ""}, {"stdin": "d b a", "stdout": "d 1\nb 1\n"},
      {"stdin": "a a", "stdout": "a 2\n"}]),
    ("maze", "Also treat X as a wall. Keep the # walls and all other behavior.",
     [("(== (get cells next) '#')", "(or (== (get cells next) '#') (== (get cells next) 'X'))")],
     [{"stdin": "SXE", "stdout": "no way\n", "exit": 1}],
     [{"stdin": "S#E", "stdout": "no way\n", "exit": 1},
      {"stdin": "S E", "stdout": "S.E\n2 steps, 3 cells reached\n"},
      {"stdin": "S\nX\nE", "stdout": "no way\n", "exit": 1}]),
    ("route", "Make edges directed from the first place to the second. Keep all other behavior.",
     [("(connect edges first b a (unwrap cost))", "(while (<= (len first) b) (push first none))")],
     [{"stdin": "a b 3", "args": ["b", "a"], "stdout": "no route\n", "exit": 1}],
     [{"stdin": "a b 5\nb c 3\na c 12", "args": ["a", "c"], "stdout": "a - b - c: 8\n"},
      {"stdin": "a b 1\nc b 2", "args": ["a", "c"], "stdout": "no route\n", "exit": 1},
      {"stdin": "a b 7\nb a 9", "args": ["b", "a"], "stdout": "b - a: 9\n"}]),
    ("stats", "Report the mean and deviation with two decimal places. Preserve input errors.",
     [("(fixed mean 3)", "(fixed mean 2)"), ("(fixed (sqrt (/ squares n)) 3)", "(fixed (sqrt (/ squares n)) 2)")],
     [{"stdin": "1 3", "stdout": "n=2 mean=2.00 deviation=1.00\n"}],
     [{"stdin": "", "stdout": "no data\n"},
      {"stdin": "-1", "stdout": "n=1 mean=-1.00 deviation=0.00\n"},
      {"stdin": "1 bad", "stdout": "", "stderr": "not a number: bad\n", "exit": 2}]),
    ("index", "Count digits as word characters, including the first character. Keep case folding.",
     [("(letter c)", "(or (letter c) (and (>= c '0') (<= c '9')))")],
     [{"stdin": "B2 b2", "stdout": "b2 1\nb2 is used 2 times\n1 words, 2 uses, 1 lines\n"}],
     [{"stdin": "12\n12", "stdout": "12 1, 2\n12 is used 2 times\n1 words, 2 uses, 2 lines\n"},
      {"stdin": "Aa.", "stdout": "aa 1\naa is used 1 times\n1 words, 1 uses, 1 lines\n"}]),
]


def encode(req):
    return json.dumps(req, ensure_ascii=False, separators=(",", ":")).encode() + b"\n"


def ask(server, trace=None, **request):
    data = encode(request)
    server.stdin.write(data)
    server.stdin.flush()
    reply = server.stdout.readline()
    if not reply:
        raise RuntimeError("serve stopped")
    if trace is not None:
        trace.extend((data, reply))
    return json.loads(reply), (len(data), len(reply))


def grade(server, task, mode, model=None, counter=None):
    name, brief, edits, public, hidden = task
    source = (ROOT / f"examples/{name}.larp").read_text(encoding="utf-8")
    opened, _ = ask(server, op="open", source=source, reply="brief")
    rev = opened["result"]["rev"]
    before, _ = ask(server, op="run", cases=public)
    assert not before["ok"] and before["diagnostics"][0]["code"] == "E_CASE", name
    row = {"name": name, "mode": mode, "accepted": False}
    rule = ('Return a JSON array of [old,new] string pairs only. Match literal substrings exactly once '
            'in the original source. No overlap.' if mode == "replace" else 'Return the whole edited Larp program.')
    system = f"Edit this Larp program. {rule} Use one fenced code block. No explanation."
    prompt = f"{brief}\nExamples: {json.dumps(public)}\nSource:\n{source}"
    if model is not None:
        try:
            answer, usage, cost, version = model.ask(system, prompt)
        except (OSError, RuntimeError, sp.SubprocessError, ValueError) as error:
            return dict(row, error=type(error).__name__)
        from run import code
        answer = code(answer)
        row.update(usage=usage, usd=cost, model=version, answer=answer)
        if mode == "replace":
            try:
                edits = json.loads(answer)
                if not isinstance(edits, list) or not all(isinstance(pair, list) and len(pair) == 2 and
                        all(isinstance(v, str) for v in pair) for pair in edits):
                    raise ValueError("invalid edits")
            except ValueError:
                return dict(row, error="invalid edit format")
    else:
        answer = source
        for old, new in edits:
            assert source.count(old) == 1, (name, old)
            answer = answer.replace(old, new)
        if counter:
            language, body = ("json", encode(edits).decode()) if mode == "replace" else ("larp", answer)
            fenced = f"```{language}\n{body.rstrip(chr(10))}\n```"
            row["fixed_tokens"] = {"input": counter(system) + counter(prompt), "output": counter(fenced)}
    req = (dict(op="apply", base=rev, edits=[{"replace": pair} for pair in edits])
           if mode == "replace" else dict(op="open", source=answer, reply="brief"))
    result, sizes = ask(server, **req, cases=public)
    row.update(request_bytes=sizes[0], reply_bytes=sizes[1])
    if not result["ok"]:
        return dict(row, error=result["diagnostics"][0]["code"])
    if model is None:
        assert ask(server, op="get")[0]["result"]["source"] == answer
    # The model never sees the hidden cases or their outcome.
    checked, _ = ask(server, op="run", cases=hidden)
    row["accepted"] = checked["ok"]
    if not checked["ok"]:
        row["error"] = "hidden"
    return row


def totals(rows, key):
    known = [r[key] for r in rows if key in r]
    inputs = sum(u["input"] for u in known)
    outputs = sum(u["output"] for u in known)
    passed = sum(r["accepted"] for r in rows)
    return {"input": inputs, "output": outputs, "missing_usage": len(rows) - len(known),
            "tokens_per_accepted": round((inputs + outputs) / passed) if passed and len(known) == len(rows) else None}


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--compiler", type=Path, default=LARP)
    cli.add_argument("--execute", metavar="MODEL", help="use the paid model CLI on Windows")
    cli.add_argument("--tokens", action="store_true", help="count fixed prompts and answers with the optional 0.6 tokenizer on Windows")
    cli.add_argument("--samples", type=int, default=1)
    cli.add_argument("--output", type=Path, help="new JSON Lines result file, required with --execute")
    opt = cli.parse_args()
    if opt.execute and not opt.output:
        cli.error("--execute needs --output")
    if opt.samples < 1:
        cli.error("--samples must be positive")
    counter = None
    if opt.tokens:
        if opt.execute or os.name != "nt":
            cli.error("--tokens is for offline Windows runs only")
        sys.path.insert(0, str(ROOT / "bench"))
        from release06 import counter as tokenizer
        counter = tokenizer()
        if counter("test") is None:
            cli.error("the optional 0.6 tokenizer is unavailable")
    rows = []
    with tempfile.TemporaryDirectory(dir=ROOT / "target") as folder, sp.Popen(
            [opt.compiler.resolve(), "serve"], stdin=sp.PIPE, stdout=sp.PIPE) as server:
        model = None
        if opt.execute:
            from run import Model
            model = Model(opt.execute, Path(folder))
        if opt.output:
            opt.output.touch(exist_ok=False)
        for sample in range(opt.samples):
            for i, task in enumerate(TASKS):
                for mode in (("full", "replace") if (i + sample) % 2 == 0 else ("replace", "full")):
                    row = grade(server, task, mode, model, counter)
                    row["sample"] = sample
                    if not model:
                        assert row["accepted"], row
                    rows.append(row)
                    if opt.output:
                        with opt.output.open("ab") as out:
                            out.write(encode(row))
    assert server.returncode == 0
    for mode in ("full", "replace"):
        subset = [r for r in rows if r["mode"] == mode]
        print(mode, sum(r["accepted"] for r in subset), "of", len(subset), "accepted,",
              sum(r.get("request_bytes", 0) for r in subset), "request bytes,",
              sum(r.get("reply_bytes", 0) for r in subset), "reply bytes")
        if opt.execute:
            print("reported model usage", totals(subset, "usage"), "USD", round(sum(r.get("usd", 0) for r in subset), 4))
        if counter:
            print("fixed text only, o200k_base", totals(subset, "fixed_tokens"))


if __name__ == "__main__":
    main()
