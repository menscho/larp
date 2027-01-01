"""Compare std/json with Python on random and damaged JSON texts.

    python tools/test_json.py [--compiler PATH] [--count N] [--seed N]
"""
import argparse
import json
import os
from pathlib import Path
import random
import subprocess as sp
import tempfile

ROOT = Path(__file__).resolve().parents[1]
SHOW = r"""(import "std/json")
(list ns Json)
(list out u8)
(for line (lines 2000000)
  (clear out)
  (if (not (json_parse line ns)) (append out "invalid"))
  (for i 0 (len ns)
    (let k (get ns i kind))
    (append out (u64 k) " " (get ns i next) " ")
    (cond
      ((== k '"') (list t u8) (assert (json_text line ns i t)) (json_append out t))
      ((== k '0')
        (let v (json_i64 line ns i))
        (if (is_ok v) (append out (unwrap v)) (append out "-"))
        (let f (json_f64 line ns i))
        (append out " ")
        (if (is_ok f) (append out (unwrap f)) (append out "-")))
      (else (append out (json_count ns i))))
    (append out "\t"))
  ; The last of several equal names counts.
  (let a (json_find line ns 0 "a"))
  (append out a " " (json_item ns 0 1))
  (print out))
"""
WORDS = ["", "a", "b", "a", "é", "\U0001f600", 'q"\\', "\n\t\x01", "/", "\ud800", "\udc00\ud800", "x" * 40]


def value(r, depth=0):
    k = r.randrange(9 if depth < 6 else 6)
    if k < 2:
        return r.choice([0, -1, 7, 2**63 - 1, -2**63, 2**63, 10**25, r.randrange(-10**6, 10**6)])
    if k == 2:
        return r.choice([0.5, -0.0, 1e300, 5e-324, r.uniform(-1e3, 1e3), r.random() * 10 ** r.randrange(-300, 300)])
    if k == 3:
        return r.choice([True, False, None])
    if k < 6:
        return "".join(r.choices(WORDS, k=r.randrange(3)))
    if k == 6:
        return [value(r, depth + 1) for _ in range(r.randrange(5))]
    return Pairs((r.choice(WORDS), value(r, depth + 1)) for _ in range(r.randrange(5)))


class Pairs(list):
    """An object, with equal names as often as they occur."""


def text(r, v):
    gap = lambda: r.choice(["", "", "", " ", "\t", "\r", "  "])
    if isinstance(v, Pairs):
        return "{" + gap() + ",".join(gap() + text(r, k) + gap() + ":" + gap() + text(r, x) + gap() for k, x in v) + "}"
    if isinstance(v, list):
        return "[" + gap() + ",".join(gap() + text(r, x) + gap() for x in v) + "]"
    if isinstance(v, str):
        s = json.dumps(v, ensure_ascii=r.random() < .5 or any(0xd800 <= ord(c) < 0xe000 for c in v))
        return s.replace("/", "\\/") if r.random() < .5 else s
    if isinstance(v, float) and r.random() < .3:
        return f"{v:.{r.randrange(20)}{r.choice('eE')}}"
    return json.dumps(v)


def damage(r, s):
    b = bytearray(s)
    for _ in range(r.randrange(1, 4)):
        k = r.randrange(len(b) + 1)
        what = r.randrange(4)
        if what == 0:
            del b[k:k + r.randrange(1, 4)]
        elif what == 1:
            b[k:k] = r.choice([b",", b":", b'"', b"\\", b"{", b"}", b"[", b"]", b"0", b"-", b".", b"e", b"1", b"\xff", b"\0", b"tru", b"null", b"\\u12", b"\xe2\x82"])
        elif what == 2 and k < len(b):
            b[k] = r.randrange(256)
        elif k < len(b):
            b[k:] = b""
    return bytes(b).replace(b"\n", b"\r")


def word(s):
    """Halves of pairs that stand alone become U+FFFD."""
    return s.encode("utf-16", "surrogatepass").decode("utf-16", "replace")


class Number(str):
    pass


def refuse(name):
    raise ValueError(name)


def expected(line):
    try:
        v = json.loads(line.decode(), object_pairs_hook=Pairs, parse_int=Number, parse_float=Number, parse_constant=refuse)
    except (ValueError, RecursionError):
        return None
    nodes = []

    def add(v):
        i = len(nodes)
        nodes.append(None)
        if isinstance(v, Pairs):
            for k, x in v:
                add(k)
                add(x)
            row = [123, len(nodes), len(v)]
        elif isinstance(v, list):
            for x in v:
                add(x)
            row = [91, len(nodes), len(v)]
        elif isinstance(v, Number):
            whole = v.lstrip("-").isdigit() and -2**63 <= int(v) < 2**63
            f = float(v)
            row = [48, i + 1, int(v) if whole else None, f if abs(f) != float("inf") else None]
        elif isinstance(v, str):
            row = [34, i + 1, word(v)]
        else:
            row = [{True: 116, False: 102, None: 110}[v], i + 1, 0]
        nodes[i] = row
        return i

    add(v)
    last = item = len(nodes)
    if isinstance(v, Pairs):
        i = 1
        for k, _ in v:
            if word(k) == "a":
                last = i + 1
            i = nodes[i + 1][1]
    elif isinstance(v, list) and len(v) > 1:
        item = nodes[1][1]
    return nodes, last, item


def actual(line):
    *rows, tail = line.split(b"\t")
    if line.startswith(b"invalid"):
        return None
    nodes = []
    for row in rows:
        kind, after, rest = row.split(b" ", 2)
        if kind == b"34":
            got = [json.loads(rest)]
        elif kind == b"48":
            a, b = rest.split(b" ")
            got = [None if a == b"-" else int(a), None if b == b"-" else float(b)]
        else:
            got = [int(rest)]
        nodes.append([int(kind), int(after), *got])
    last, item = tail.split(b" ")
    return nodes, int(last), int(item)


def main():
    cli = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    cli.add_argument("--compiler", default=ROOT / ("larp.exe" if os.name == "nt" else "target/release/larp"))
    cli.add_argument("--count", type=int, default=20000)
    cli.add_argument("--seed", type=int, default=1)
    opt = cli.parse_args()
    r = random.Random(opt.seed)
    lines = []
    for _ in range(opt.count):
        s = text(r, value(r)).encode()
        lines.append(damage(r, s) if r.random() < .5 else s)
    # A view of a line has no CR at its end.
    lines = [s.rstrip(b"\r") for s in lines] + [b"[" * 100000 + b"]" * 100000, b"[" * 100000]
    want = [expected(s) for s in lines[:-2]]
    for mode in ("eval", "run"):
        with tempfile.TemporaryDirectory() as tmp:
            file = Path(tmp) / "show.larp"
            file.write_text(SHOW, encoding="utf-8", newline="")
            p = sp.run([opt.compiler, mode, file], input=b"\n".join(lines) + b"\n", capture_output=True, check=True)
        out = p.stdout.split(b"\n")[:-1]
        assert len(out) == len(lines), (len(out), len(lines), p.stderr)
        assert out[-1].startswith(b"invalid") and out[-2].count(b"\t") == 100000
        for line, got, w in zip(lines, out, want):
            if repr(actual(got)) != repr(w):
                raise SystemExit(f"{mode} differs for {line!r}\nwant {w}\ngot  {actual(got)}")
    good = sum(w is not None for w in want)
    print(f"{good} valid and {len(want) - good} invalid texts read like Python, and 100000 levels")


if __name__ == "__main__":
    main()
