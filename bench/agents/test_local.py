"""Exercise the actual grader and compiler with fixed answers, without a model CLI."""
from pathlib import Path
import subprocess as sp
import tempfile

import edits
from replay import repair
from extended import TASKS
from run import ROOT, languages, solve, summary


class Answers:
    def __init__(self, *programs):
        self.programs = iter(programs)
        self.prompts = []

    def ask(self, system, prompt):
        self.prompts.append(prompt)
        answer = next(self.programs)
        if isinstance(answer, Exception):
            raise answer
        return answer, {"input": 1, "output": 1}, 0, "offline"


def check(lang, name, *texts):
    task = next(t for t in TASKS if t.name == name)
    answers = Answers(*texts)
    with tempfile.TemporaryDirectory(dir=ROOT / "target") as d:
        rows = solve(answers, lang, task, Path(d), 4)
    assert len(answers.prompts) == len(texts)
    return rows


if __name__ == "__main__":
    lang = languages(["larp"], None, "short")["larp"]
    assert repair("(println 3)") == "(print 3)"
    assert repair("(print missing)") == "(print missing)"
    with sp.Popen([lang.compiler, "serve"], stdin=sp.PIPE, stdout=sp.PIPE) as server:
        task = edits.TASKS[0]
        good = Answers('```json\n[["(min 10 (len d))","(min 2 (len d))"]]\n```')
        ok = edits.grade(server, task, "replace", good)
        assert ok["accepted"] and 'd b a' not in good.prompts[0]
        hidden = edits.grade(server, task, "full", Answers('(print "b 3\\nc 2")'))
        assert not hidden["accepted"] and hidden["error"] == "hidden", hidden
        bad = edits.grade(server, task, "replace", Answers('[["no replacement"]]'))
        assert bad["error"] == "invalid edit format"
        timeout = edits.grade(server, task, "full", Answers(TimeoutError()))
        assert timeout["error"] == "TimeoutError"
        assert edits.totals([ok, hidden, bad], "usage")["tokens_per_accepted"] == 6
        incomplete = edits.totals([ok, timeout], "usage")
        assert incomplete["missing_usage"] == 1 and incomplete["tokens_per_accepted"] is None
        fixed = [edits.grade(server, task, mode, counter=len)["fixed_tokens"] for mode in ("full", "replace")]
        assert fixed[0]["input"] < fixed[1]["input"] and fixed[0]["output"] > fixed[1]["output"]
    assert server.returncode == 0
    program = """
    (list out u8)(var lo (i64 10001))(var hi (i64 -10001))
    (for x (ints i64)
      (set lo (min lo x))(set hi (max hi x))
      (if (> (len out) 0) (append out " "))
      (append out hi))
    (print out)"""
    first, edit = check(lang, "outside", "(print missing)", program,
                        program.replace("(append out hi)", "(append out (- hi lo))"))
    assert first["accepted"] and not first["first_builds"] and first["attempts"] == 2, first
    assert edit["first_correct"] and edit["accepted"] and edit["attempts"] == 1, edit
    # Keep a successful stage and the cost of the failed edit if a retry times out.
    rows = check(lang, "outside", program, "(print missing)", TimeoutError("offline"))
    assert rows[0]["accepted"] and rows[1]["stage"] == 1 and "error" in rows[1]
    totals = summary(rows, 2)
    assert totals["accepted"] == totals["errors"] == 1 and totals["skipped"] == 0, totals
    assert totals["tokens_per_accepted"] == totals["total_tokens"] == 4, totals
    assert summary(check(lang, "outside", TimeoutError("offline")), 2)["skipped"] == 1
    # Match both examples but give the wrong answer for hidden data.
    failed, = check(lang, "balance", "(var n 0)(for x (ints i64) (+= n 1))(print (if (== n 5) 1 0))")
    assert failed["first_builds"] and not failed["accepted"]
    assert failed["log"][0]["problem"].startswith("hidden case")
    print("ok  offline grading, repair, follow-up, timeout accounting and hidden failure")
