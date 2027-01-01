"""Edited programs must never run stale code, and interrupted or competing
builds must leave a complete executable and no debris.

    python tools/test_edits.py [--compiler PATH]
"""
import argparse
import json
import os
from pathlib import Path
import random
import shutil
import subprocess as sp
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parent.parent
MODES = {"cc": [], "size": ["--opt", "size"], "native": ["--native"], "fast": ["--backend", "fast"]}


def source(limit):
    return f"(print (count x (ints) (>= x {limit})))"


def numbers(limit):
    """Values on both sides of the limit, so that any other limit miscounts."""
    values = [max(limit - 1, 0), limit, limit, limit + 1]
    return " ".join(map(str, values)).encode(), sum(v >= limit for v in values)


class Builder:
    def __init__(self, compiler, folder):
        self.compiler, self.folder = compiler, folder
        self.cache = folder / "cache"
        self.env = {**os.environ, "LARP_CACHE_DIR": str(self.cache)}

    def build(self, text, exe, *flags, env=None):
        p = sp.run([self.compiler, "build", "-", "-o", exe, "--json", *flags], input=text.encode(),
                   capture_output=True, env={**self.env, **(env or {})}, timeout=60)
        r = json.loads(p.stdout)
        assert r["ok"], r
        return r


def output(exe, stdin):
    for _ in range(50):
        try:
            p = sp.run([exe], input=stdin, capture_output=True, timeout=10)
            return p.returncode, p.stdout, p.stderr
        except PermissionError:
            time.sleep(.02)
    raise SystemExit(f"cannot start {exe}")


def expect(exe, limit):
    stdin, count = numbers(limit)
    got = output(exe, stdin)
    assert got == (0, b"%d\n" % count, b""), (limit, stdin, got)


def thresholds(b):
    for mode, flags in MODES.items():
        exe = b.folder / f"edit-{mode}.exe"
        for limit, stdin_count in ((200, 3), (201, 1), (200, 3)):
            b.build(source(limit), exe, *flags)
            got = output(exe, b"199 200 200 201")
            assert got == (0, b"%d\n" % stdin_count, b""), (mode, limit, got)
            expect(exe, limit)
        before = exe.read_bytes()
        assert b.build(source(200), exe, *flags)["up_to_date"], mode
        assert exe.read_bytes() == before
        assert not b.build(source(200), exe, *flags, "--fresh")["up_to_date"]
        expect(exe, 200)
        # The check itself has to notice an old executable.
        old = b.folder / f"old-{mode}.exe"
        shutil.copy(exe, old)
        b.build(source(201), exe, *flags)
        shutil.copy(old, exe)
        try:
            expect(exe, 201)
        except AssertionError:
            pass
        else:
            raise SystemExit("a stale executable went unnoticed")
        # A replaced output is not trusted either.
        assert not b.build(source(201), exe, *flags)["up_to_date"]
        expect(exe, 201)


def dependencies(b):
    """Change one input at a time. The output is right every time."""
    exe = b.folder / "depends.exe"
    b.build(source(200), exe)
    changes = [["--opt", "size"], [], ["--native"], [], ["--backend", "fast"], [], ["--backend", "cc"]]
    for flags in changes:
        b.build(source(200), exe, *flags)
        expect(exe, 200)
    assert b.build(source(200), exe)["up_to_date"] in (True, False)
    exe.write_bytes(exe.read_bytes() + b"x")
    assert not b.build(source(200), exe)["up_to_date"]
    expect(exe, 200)
    exe.unlink()
    assert not b.build(source(200), exe)["up_to_date"]
    expect(exe, 200)
    shutil.rmtree(b.cache)
    assert not b.build(source(200), exe)["up_to_date"]
    expect(exe, 200)
    for path in b.cache.iterdir():
        path.write_bytes(os.urandom(777))
    b.build(source(200), exe)
    expect(exe, 200)
    zig = shutil.which("zig")
    assert not b.build(source(200), exe, env={"LARP_ZIG": zig})["up_to_date"]
    expect(exe, 200)
    b.build(source(200), exe, env={"C_INCLUDE_PATH": str(b.folder)})
    expect(exe, 200)


def splits(b):
    """The value of a number does not depend on how input arrives."""
    exe = b.folder / "split.exe"
    for flags in MODES.values():
        for text, cases in {
            "(print (sum (ints)))": {b"18446744073709551615": b"18446744073709551615\n",
                                     b"18446744073709551616": b"0\n", b"": b"0\n"},
            "(print (sum (ints u64)))": {b"18446744073709551615": b"18446744073709551615\n",
                                         b"18446744073709551616": None},
            "(for x (ints i8) (print x))": {b"-128 127": b"-128\n127\n", b"128": None, b"-129": None},
        }.items():
            b.build(text, exe, *flags)
            for data, want in cases.items():
                for at in range(len(data) + 1):
                    p = sp.Popen([exe], stdin=sp.PIPE, stdout=sp.PIPE, stderr=sp.PIPE)
                    p.stdin.write(data[:at])
                    p.stdin.flush()
                    if at % 4 == 0:
                        time.sleep(.002)
                    out, err = p.communicate(data[at:])
                    if want is None:
                        assert (p.returncode, err[:10]) == (101, b"R_DECIMAL@"), (text, data, at, out, err)
                    else:
                        assert (p.returncode, out, err) == (0, want, b""), (text, data, at, out, err)


def debris(folder):
    return [p.name for p in folder.iterdir() if p.name.startswith(".larp-")]


def kills(b, count):
    """End the compiler at random moments. The output is old or new, never
    partial, and the next build removes what was left behind."""
    folder = b.folder / "kill"
    folder.mkdir()
    exe = folder / "a.exe"
    rng = random.Random(7)
    left = 0
    for flags in (["--backend", "cc"], ["--native"], ["--backend", "fast"]):
        known = {}
        for limit in (200, 201):
            b.build(source(limit), exe, "--fresh", *flags)
            known[exe.read_bytes()] = limit
        for i in range(count):
            p = sp.Popen([b.compiler, "build", "-", "-o", exe, "--fresh", *flags], stdin=sp.PIPE,
                         stdout=sp.DEVNULL, stderr=sp.DEVNULL, env=b.env)
            p.stdin.write(source(200 + i % 2).encode())
            p.stdin.close()
            time.sleep(rng.random() * (.012 if "fast" in flags else .09))
            p.kill()
            p.wait()
            assert exe.read_bytes() in known, "partial executable"
            left += bool(debris(folder))
        expect(exe, known[exe.read_bytes()])
    # A child of a killed build may hold its folder for another moment.
    for _ in range(100):
        b.build(source(200), exe, "--fresh", "--backend", "fast")
        if not debris(folder):
            break
        time.sleep(.05)
    assert not debris(folder), debris(folder)
    expect(exe, 200)
    return left


def writers(b, count):
    """Two builds with one output path."""
    exe = b.folder / "both.exe"
    failures = []

    def work(limit, flags):
        for _ in range(count):
            p = sp.run([b.compiler, "build", "-", "-o", exe, "--json", *flags], input=source(limit).encode(),
                       capture_output=True, env=b.env, timeout=60)
            r = json.loads(p.stdout)
            if not r["ok"] and r["diagnostics"][0]["code"] != "E_IO":
                failures.append(r)
    for flags in ([], ["--backend", "fast"]):
        pair = [threading.Thread(target=work, args=(limit, flags)) for limit in (200, 201)]
        [t.start() for t in pair]
        [t.join() for t in pair]
        assert not failures, failures
        counts = {output(exe, b"200 201")[1]}
        assert counts <= {b"2\n", b"1\n"}, counts
        # The index agrees with whichever executable won.
        for limit in (200, 201):
            b.build(source(limit), exe, *flags)
            expect(exe, limit)
    assert not debris(b.folder), debris(b.folder)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    cli.add_argument("--compiler", type=Path, default=ROOT / "larp.exe")
    cli.add_argument("--kills", type=int, default=25)
    opt = cli.parse_args()
    with tempfile.TemporaryDirectory(prefix="larp edits ü ", ignore_cleanup_errors=True) as folder:
        b = Builder(opt.compiler.resolve(), Path(folder))
        thresholds(b)
        dependencies(b)
        splits(b)
        left = kills(b, opt.kills)
        writers(b, 6)
    print(f"Thresholds, stale output, dependencies, input splits, {3 * opt.kills} killed builds "
          f"({left} left files that the next build removed) and competing writers passed")
