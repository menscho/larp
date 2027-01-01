"""Cross-target tests from Windows. Use --portable for WSL and Node without Zig."""
import argparse
import json
import os
from pathlib import Path
import struct
import subprocess as sp
import tempfile

import reference
import targets

ROOT = Path(__file__).resolve().parents[1]
LARP = ROOT / "larp.exe"
RUN = {"linux-x64": targets.linux, "wasm32-wasi": targets.wasm}
EXAMPLES = """add bytes copy filter hello imports json lf lines numbers pipe range ratio scale
              sieve slow stats sum words""".split()


def build(tmp, target, name, portable):
    dest = tmp / f"{target}-{name}"
    env = os.environ.copy()
    if portable:
        env["LARP_ZIG"] = str(tmp / "missing-zig")
    r = json.loads(sp.check_output([LARP, "build", ROOT / f"examples/{name}.larp", "--target", target,
                                    "-o", dest, "--json", "--fresh"], env=env, timeout=120))
    assert r["target"] == target and r["output"] == str(dest)
    if portable:
        assert r["backend"] == "fast"
    return dest


def portable(tmp):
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
            dest = build(tmp, target, name, True)
            magic = b"\x7fELF" if target == "linux-x64" else b"\0asm"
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
    env = dict(os.environ, LARP_ZIG=str(tmp / "missing-zig"))
    for target, run in RUN.items():
        dest = tmp / f"{target}-trap"
        for flags, expected in [([], reference.run(source)),
                                (["--max-output", "3"], (101, b"", b"R_OUTPUT\n"))]:
            sp.check_output([LARP, "build", "-", "--target", target, "-o", dest, "--fresh", *flags],
                            env=env, input=source.encode(), timeout=20)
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
    dest = tmp / "growth"
    command = [LARP, "build", "-", "-o", dest, "--fresh", "--json", "--target"]
    sp.run([*command, "linux-x64"], input=source.encode(), check=True, stdout=sp.DEVNULL, timeout=20)
    result, expected = targets.linux(dest, b"", []), reference.run(source, fuel=200_000_000)
    assert result == expected and result[0] == 101, (result, expected)
    out = sp.run([*command, "wasm32-wasi"], input=source.encode(), stdout=sp.PIPE, timeout=20)
    assert json.loads(out.stdout)["diagnostics"][0]["code"] == "E_BACKEND"
    print("growth", dest.stat().st_size)


def macos(tmp):
    # Through Zig, and nobody here can run the result. Check the format only.
    for target in ["macos-x64", "macos-arm64"]:
        for name in ["lf", "json", "ratio"]:
            binary = build(tmp, target, name, False).read_bytes()
            cpu = 0x1000007 if target == "macos-x64" else 0x100000c
            assert struct.unpack_from("<III", binary)[:2] == (0xfeedfacf, cpu)
            print(target, name, len(binary))


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--portable", action="store_true")
    args = cli.parse_args()
    with tempfile.TemporaryDirectory(dir=ROOT / "target") as folder:
        traps(Path(folder))
        growth(Path(folder))
        portable(Path(folder))
        if not args.portable:
            macos(Path(folder))
    out = sp.run([LARP, "build", ROOT / "examples/studio.larp", "--target", "wasm32-wasi", "--json"],
                 capture_output=True)
    assert out.returncode and json.loads(out.stdout)["diagnostics"][0]["code"] == "E_PLATFORM"
