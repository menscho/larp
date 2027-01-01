"""Seed small mistakes into pure functions and measure how many the behavior
comparison reports. Survivors are compared on every input of a small domain,
or on a million random inputs, to tell missed mutants from equivalent ones."""
import json
from pathlib import Path
import random
import re
import subprocess as sp
import sys
from time import perf_counter

ROOT = Path(__file__).resolve().parents[1]
LARP = ROOT / "larp.exe"

FUNCTIONS = """
(fn clamp ((v i8) (lo i8)) i8 (max lo (min v 100)))
(fn grade ((p u8)) u8 (cond ((>= p 90) 1) ((>= p 75) 2) ((>= p 50) 3) (else 4)))
(fn leap ((y u16)) bool (and (== (% y 4) 0) (or (!= (% y 100) 0) (== (% y 400) 0))))
(fn digits ((x u16)) u8 (var n 1) (var v x) (while (>= v 10) (/= v 10) (+= n 1)) (u8 n))
(fn gcd ((a u8) (b u8)) u8 (var x a) (var y b) (while (!= y 0) (let t (% x y)) (set x y) (set y t)) x)
(fn days ((m u8) (leap bool)) u8 (if (== m 2) (if leap 29 28) (if (or (== m 4) (or (== m 6) (or (== m 9) (== m 11)))) 30 31)))
(fn triangle ((a u8) (b u8)) bool (and (< a (+ b 9)) (and (< b (+ a 9)) (> (+ a b) 9))))
(fn bits ((x u16)) u8 (var n 0) (for i 0 16 (if (!= (& (>> x (u16 i)) 1) 0) (+= n 1))) (u8 n))
(fn fee ((cents u64)) u64 (if (< cents 1000) 50 (if (< cents 250000) (/ cents 20) 12500)))
(fn cost ((n u64) (express bool)) u64 (var c (* n 299)) (if (> n 12) (-= c (/ c 10))) (if express (+ c 1500) c))
(fn sumto ((n u16)) u64 (var s 0) (for i 0 (u64 n) (if (!= (% i 3) 0) (+= s i))) s)
(fn hash ((x u32)) u32 (var h x) (^= h (>> h 15)) (*= h 2246822519) (^= h (>> h 13)) h)
(fn avg ((a i16) (b i16)) i16 (i16 (/ (+ (i32 a) (i32 b)) 2)))
(fn safe ((a i8) (b i8)) i8 (if (or (== b 0) (and (== a -128) (== b -1))) 0 (/ a b)))
(fn celsius ((f f64)) f64 (/ (* (- f 32.0) 5.0) 9.0))
(fn sortkey ((a u8) (b u8)) u16 (| (<< (u16 (max a b)) 8) (u16 (min a b))))
""".strip().splitlines()

SWAPS = {"+": "-", "-": "+", "*": "+", "/": "*", "%": "/", "<": "<=", "<=": "<", ">": ">=", ">=": ">",
         "==": "!=", "!=": "==", "and": "or", "or": "and", "max": "min", "min": "max", "&": "|", "|": "^",
         "^": "|", "<<": ">>", ">>": "<<", "+=": "-=", "-=": "+=", "*=": "+=", "/=": "*=", "^=": "|="}


def mutants(text):
    body = text.index("))") + 2
    for m in re.finditer(r"[^\s()]+", text[body:]):
        at, word = body + m.start(), m[0]
        new = []
        if word in SWAPS and text[at - 1] == "(":
            new = [SWAPS[word]]
        elif re.fullmatch(r"-?\d+", word):
            new = [str(int(word) + 1), str(int(word) - 1)]
        elif re.fullmatch(r"\d+\.0", word):
            new = [f"{float(word) + 1}"]
        for n in new:
            if not (n.startswith("-") and not word.startswith("-")):
                yield text[:at] + n + text[at + len(word):]


def larp(*args, text=None):
    return sp.run([LARP, *args], input=text, capture_output=True, text=True, encoding="utf-8", timeout=120)


def parts(text):
    head = re.match(r"\(fn (\w+) \((.*?)\)\) (\w+) ", text)
    return head[1], re.findall(r"\((\w+) (\w+)", head[2] + ")"), head[3]


def truth(old, new):
    """Whether some input tells the two functions apart, or None if one of
    them traps or never ends where the other does not."""
    name, params, _ = parts(old)
    bits = [int(re.sub(r"\D", "", t) or 1) for _, t in params]
    source = old.replace(f"(fn {name} ", "(fn old_ ", 1) + "\n" + new.replace(f"(fn {name} ", "(fn new_ ", 1) + "\n"
    if sum(bits) <= 17:
        loop, close, args, shift = "(for i 0 %d " % (1 << sum(bits)), "", [], 0
        for (_, t), n in zip(params, bits):
            field = f"(& (>> i {shift}) {(1 << n) - 1})"
            args.append(f"(!= {field} 0)" if t == "bool" else f"({t} {field})")
            shift += n
    else:
        loop, close, args = "(var r 88172645463325252) (for i 0 1000000 (^= r (<< r 13)) (^= r (>> r 7)) (^= r (<< r 17)) ", "", []
        for k, (_, t) in enumerate(params):
            v = f"(>> (>> r {7 * k}) (% i 53))"
            args.append({"bool": f"(!= (& {v} 1) 0)", "f64": f"(/ (f64 (i64 {v})) 1000.0)"}.get(t, f"({t} (& {v} {(1 << min(bits[k], 63)) - 1}))"))
    call = " ".join(args)
    source += f"(var bad 0) {loop}(if (!= (old_ {call}) (new_ {call})) (+= bad 1))) (print bad)"
    p = larp("run", "--timeout-ms", "20000", "-", text=source)
    return p.stdout.strip() != "0" if p.returncode == 0 else None


def main():
    server = sp.Popen([LARP, "serve"], stdin=sp.PIPE, stdout=sp.PIPE, text=True, encoding="utf-8")

    def ask(**request):
        start = perf_counter()
        server.stdin.write(json.dumps(request) + "\n")
        server.stdin.flush()
        return json.loads(server.stdout.readline()), (perf_counter() - start) * 1000

    found = rejected = equivalent = noticed = 0
    missed, times = [], []
    for text in FUNCTIONS:
        name = parts(text)[0]
        r, _ = ask(op="open", source=text, reply="brief")
        assert r["ok"], r
        r, _ = ask(op="apply", edits=[{"put": text}], diff=True)
        assert "same" in r["result"]["diff"][name], r
        tests = larp("gentests", "-", text=text).stdout
        assert larp("test", "-", text=text + "\n" + tests).returncode == 0, tests
        for new in dict.fromkeys(mutants(text)):
            ask(op="open", source=text, reply="brief")
            r, ms = ask(op="apply", edits=[{"put": new}], diff=True)
            if not r["ok"]:
                rejected += 1
                continue
            times.append(ms)
            d = r["result"]["diff"][name]
            if "old" in d:
                found += 1
                noticed += larp("test", "-", text=new + "\n" + tests).returncode != 0
                # The example must be real, not just claimed.
                args = " ".join(d["args"])
                show = lambda f: larp("eval", "-", text=f"{f}\n(print ({name} {args}))")
                a, b = show(text), show(new)
                for p, want in ((a, d["old"]), (b, d["new"])):
                    seen = p.stdout.strip() if p.returncode == 0 else p.stderr.split("@")[0]
                    assert seen == want or "steps" in want, (text, new, d, seen)
            elif truth(text, new) is False:
                equivalent += 1
            else:
                missed.append((new, d))
    server.stdin.close()
    times.sort()
    real = found + len(missed)
    print(f"{found} of {real} behavior changes found, {equivalent} mutants agree everywhere, {rejected} rejected")
    print(f"{noticed} of those also fail the tests that gentests wrote for the original")
    print(f"apply with diff: median {times[len(times) // 2]:.2f} ms, p95 {times[int(.95 * len(times))]:.2f} ms")
    for new, d in missed:
        print("missed", d, new)
    return 0 if found >= .8 * real else 1


if __name__ == "__main__":
    random.seed(1)
    sys.exit(main())
