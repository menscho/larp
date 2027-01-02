"""Cross builds with WSL and Node on Windows, native growth tests on Unix.

LARP_WSL selects a distribution. Set LARP_QEMU to its qemu-aarch64 path
to include linux-arm64 in the cross builds.
"""
import json
import os
import random
from pathlib import Path
import subprocess as sp
import tempfile

import reference
import targets
from fuzz import Generator

ROOT = Path(__file__).resolve().parents[1]
LARP = ROOT / ("larp.exe" if os.name == "nt" else "target/release/larp")


def native(exe, stdin, args):
    p = sp.run([exe, *args], input=stdin, capture_output=True, timeout=20)
    return p.returncode, p.stdout, p.stderr


RUN = {"host": native}
if os.name == "nt":
    RUN = {"linux-x64": targets.linux, "wasm32-wasi": targets.wasm}
    if "LARP_QEMU" in os.environ:
        RUN["linux-arm64"] = targets.arm
EXAMPLES = """add bytes copy filter hello imports json lf lines numbers parallel pipe range ratio scale
              sieve slow stats sum words""".split()


def build(tmp, target, name):
    dest = tmp / f"{target}-{name}"
    r = json.loads(sp.check_output([LARP, "build", ROOT / f"examples/{name}.larp", "--target", target,
                                    "-o", dest, "--json"], timeout=20))
    assert r["target"] == target and r["output"] == str(dest)
    return dest


def portable(tmp):
    for target, run in RUN.items():
        exe = build(tmp, target, "csv")
        assert run(exe, b'"a\nb",c,\r\n"q""r"', []) == (0, b'"a\nb",c,""\n"q""r"\n', b""), target
        assert run(exe, b'good\n"open', []) == (2, b"good\n", b"invalid CSV at byte 10\n"), target
    library = (ROOT / "examples/library.larp").read_text(encoding="utf-8")
    for name in EXAMPLES:
        src = (ROOT / f"examples/{name}.larp").read_text(encoding="utf-8")
        src = src.replace('(import "library.larp")', library)
        stdin = b"a\nb\n" if name == "lf" else b"1 2\n3 4\n"
        if name in ("words", "filter", "pipe", "copy"):
            stdin = b"Blue red blue\nred\n"
        # The model has no JSON.
        expected = ((0, "Hello, \u03bb".encode(), b"") if name == "json"
                    else reference.run(src, stdin, fuel=200_000_000))
        sizes = []
        for target, run in RUN.items():
            dest = build(tmp, target, name)
            magic = b"\x7fELF" if target.startswith("linux") else b"\0asm"
            assert dest.read_bytes()[:4] == magic
            result = run(dest, stdin, [])
            assert result == expected, (target, name, result, expected)
            if name == "lf":
                assert result == (0, b"2\n", b"")
            if name == "ratio":
                assert result == (0, b"42\n", b"")
            if name == "pipe":
                data = bytes(range(256)) * 300
                assert run(dest, data, [], "short") == (0, data, b""), target
                assert run(dest, data, [], "closed") == (102, b"", b""), target
            sizes.append(dest.stat().st_size)
        print(name, *sizes)


def traps(tmp):
    source = '(print "before")\n(assert false)\n'
    for target, run in RUN.items():
        dest = tmp / f"{target}-trap"
        for flags, expected in [([], reference.run(source)),
                                (["--max-output", "3"], (101, b"", b"R_OUTPUT\n"))]:
            sp.check_output([LARP, "build", "-", "--target", target, "-o", dest, "--fresh", *flags],
                            input=source.encode(), timeout=20)
            result = run(dest, b"", [])
            assert result == expected, (target, result, expected)


def growth(tmp):
    """Lists, dicts that grow and a recursion deeper than the stack of the system."""
    source = """(fn deep ((n u64)) u64 (do (if (== n 0) (return 0)) (+ 1 (deep (- n 1)))))
(list xs u64) (dict d) (var n 0)
(for i 0 30000 (do (push xs (* i i)) (list t u8) (append t i) (set n (+ n (slot d t)))))
(print (sum xs) " " n " " (len d) " " (deep 90000))
(print (deep 100000))
"""
    expected = reference.run(source, fuel=200_000_000)
    assert expected[0] == 101 and expected[2].startswith(b"R_STACK@")
    compare(tmp, source, expected)
    source = """(list xs u8) (append xs "a b")
(let w (word xs 1)) (let p (part xs ' ' 1))
(resize xs 100000) (put xs 2 'c') (print w p)"""
    expected = reference.run(source)
    assert expected == (0, b"cc\n", b"")
    compare(tmp, source, expected)
    source = """(fn add ((d (dict i64)) (i u64)) void (insert d i (+ 1 (lookup d i -3))))
(dict fixed i64 2 16)(dict growing i64)
(for i 0 2000 (add fixed (% i 2)) (add growing i))
(list a u8)(resize a 10001)(map x a 7)(let v (slice a 0 (len a)))
(pop a)(release a)
(print (sum v) " " (lookup fixed 1 0) " " (lookup growing 999 0) " " (len growing))
(insert fixed 2 0)"""
    expected = reference.run(source)
    assert expected == (101, b"7 997 -2 2000\n", f"R_DICT@{source.rindex('(insert fixed')}\n".encode()), expected
    compare(tmp, source, expected)
    print("growth", *RUN)


def generated_accesses(tmp):
    # A match arm takes a part of a list. Copying that view back would alias it.
    source = Generator(154270679).program()
    compare(tmp, source, reference.run(source))
    index = Generator(40, traps=1).index(1)
    source = f'(buf a u8 1)(print "before")(print (get a {index}))'
    expected = reference.run(source)
    assert expected == (101, b"before\n", f"R_BOUNDS@{source.index(index)}\n".encode())
    compare(tmp, source, expected)
    print("generated accesses", *RUN)


def reverse_bytes(tmp):
    source = """(buf out u8 256)
(for line (lines 256)
  (let n (len line))
  (for i 0 n (put out i (get line (- (- n 1) i))))
  (print (slice out 0 n)))"""
    lines = [bytes(32 + i % 95 for i in range(n)) for n in (0, 1, 15, 16, 17, 31, 32, 33, 255, 256)]
    data = b"\n".join(lines)
    expected = reference.run(source, data)
    assert expected == (0, b"".join(line[::-1] + b"\n" for line in lines), b"")
    compare(tmp, source, expected, data)
    short = source.replace("out u8 256", "out u8 255")
    trap = reference.run(short, data)
    kept = b"".join(line[::-1] + b"\n" for line in lines[:-1])
    assert trap == (101, kept, f"R_BOUNDS@{short.index('i (get')}\n".encode()), trap
    compare(tmp, short, trap, data)
    overlap = """(buf a u8 33)(for i 0 33 (put a i (u8 i)))
(for i 0 33 (put a i (get a (- 32 i))))(write a)"""
    compare(tmp, overlap, reference.run(overlap))
    print("reverse bytes", *RUN)


def compare(tmp, source, expected, stdin=b""):
    for target, run in RUN.items():
        dest = tmp / f"{target}-growth"
        sp.check_output([LARP, "build", "-", "-o", dest, "--fresh", "--backend", "fast",
                         "--target", target], input=source.encode(), timeout=20)
        result = run(dest, stdin, [])
        assert result == expected, (target, source, result, expected)


def random_growth(tmp):
    """Exercise all three features together, even in a short run."""
    r = random.Random(int(os.environ.get("GITHUB_RUN_NUMBER", "9173")))
    for _ in range(32):
        step, mod, levels = r.randrange(1, 1000), r.randrange(9, 300), r.randrange(10, 300)
        source = f"""(fn a ((n u64) (xs (list u64)) (d dict)) u64
  (list local u8) (append local (% (* n {step}) {mod}))
  (buf saved u64 3) (put saved 2 (slot d local))
  (push xs (get saved 2))
  (if (== n 0) (return 1))
  (let v (b (- n 1) xs d))
  (+ (* v {r.randrange(2, 20)}) (+ (get saved 2) (find d local))))
(fn b ((n u64) (xs (list u64)) (d dict)) u64 (a n xs d))
(list xs u64) (dict d)
(print (a {levels} xs d) " " (len d) " " (sum xs) " " (key d 0))
"""
        compare(tmp, source, reference.run(source))
    print("random growth", *RUN)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(dir=ROOT / "target") as folder:
        growth(Path(folder))
        generated_accesses(Path(folder))
        reverse_bytes(Path(folder))
        random_growth(Path(folder))
        if os.name != "nt":
            raise SystemExit(0)
        traps(Path(folder))
        portable(Path(folder))
    out = sp.run([LARP, "build", ROOT / "examples/studio.larp", "--target", "wasm32-wasi", "--json"],
                 capture_output=True)
    assert out.returncode and json.loads(out.stdout)["diagnostics"][0]["code"] == "E_PLATFORM"
