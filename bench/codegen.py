"""Code quality of Larp's own generator against Clang.

Larp 0.6 could still translate to C and compile it with Clang through Zig. The
first run builds that version from the history into target/reference. It stays
the reference, so results are comparable over time. It needs Zig on the path.

    python bench/codegen.py                     all programs, 7 rounds
    python bench/codegen.py chacha steps -r 21  some programs, more rounds
    python bench/codegen.py --held             independent set, checked against eval
    python bench/codegen.py --json out.json

Both executables must print the same. The score is the median ratio of CPU
cycles, own generator divided by Clang, over paired rounds. Below 1 Larp's own
generator wins. Each round runs both programs on one processor, one at a time.
"""
import argparse
import json
from math import exp, log
from pathlib import Path
import shutil
from statistics import median
import subprocess as sp
import sys
import tempfile

from compare import LARP, ROOT, sample
from race import SOURCES, inputs, pin

KERNELS = {p.stem: p for p in sorted((ROOT / "bench/kernels").glob("*.larp"))}
STREAMS = {k: ROOT / SOURCES[k] for k in ("steps", "steps_fast", "sieve", "sieve_fast", "sum", "sum_fast",
                                           "lines", "lines_fast", "sort", "words")}
PROGRAMS = {**KERNELS, **STREAMS}
HELD = {p.stem: p for p in sorted((ROOT / "bench/held").glob("*.larp"))}
COMMIT = "83e6318"


def reference():
    """Larp 0.6, shared by all checkouts of this repository on the computer."""
    def git(*args, **kw):
        return sp.run(["git", *args], cwd=ROOT, check=True, capture_output=True, text=True, **kw).stdout.strip()
    home = (ROOT / git("rev-parse", "--git-common-dir")).resolve().parent / "target/reference"
    exe = home / "larp-0.6.exe"
    if not exe.exists():
        src = home / "src"
        if not src.exists():
            git("worktree", "add", "--detach", str(src), COMMIT)
        sp.run(["cargo", "build", "--release", "--locked"], cwd=src, check=True)
        shutil.copyfile(src / "target/release/larp.exe", exe)
        git("worktree", "remove", "--force", str(src))
    return exe


def cached(name):
    """Input files are large, so all checkouts on this computer share them."""
    path = Path(tempfile.gettempdir()) / f"larp-input-{name.partition('_')[0]}.bin"
    note = path.with_suffix(".txt")
    if not note.exists():
        with path.open("wb") as f:
            want = inputs(name, f)
        note.write_text(str(want))
    return path, f"{note.read_text()}\n".encode()


def held_input(name, path):
    """Fixed blocks of records, repeated to keep setup outside the measurement."""
    rows = range(16384)
    if name == "csv":
        block = "".join(f"{i},sensor{i % 29},{i * 7177 % 1000000},ok\n" for i in rows).encode()
        copies = 42
    elif name in ("levels", "reverse"):
        levels = ("INFO", "INFO", "WARN", "DEBUG", "ERROR", "ERROR", "INFO")
        block = "".join(f"{i:08} {levels[i * i % 11 % 7]} request /api/item/{i % 997}\n"
                        for i in rows).encode()
        copies = 35 if name == "levels" else 24
    elif name == "ledger":
        block = "".join(f"shop{i * 73 % 7919} {i * 113 % 20000 - 7000}\n" for i in rows).encode()
        copies = 26
    elif name == "utf8":
        block = "Munich, M\u00fcnchen, \u6771\u4eac, \U0001f686\n".encode() * 2048
        copies = 340
    elif name == "hex":
        block = bytes(i * 151 % 256 for i in rows)
        copies = 800
    elif name == "runs":
        block = b"".join(bytes([i % 256]) * (1 + i * 701 % 17) for i in rows)
        copies = 150
    else:
        path.touch()
        return
    with path.open("wb") as f:
        for _ in range(copies):
            f.write(block)


def main():
    cli = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    cli.add_argument("programs", nargs="*", help=" ".join(PROGRAMS) + " or with --held: " + " ".join(HELD))
    cli.add_argument("--held", action="store_true", help="score only the held-out programs")
    cli.add_argument("-r", "--rounds", type=int, default=7)
    cli.add_argument("--cpu", type=int, default=4)
    cli.add_argument("--flags", nargs="*", default=[], help="options for Clang, such as --native")
    cli.add_argument("--json", type=Path)
    opt = cli.parse_args()
    suite = HELD if opt.held else PROGRAMS
    for name in opt.programs:
        if name not in suite:
            cli.error(f"unknown program {name}")
    rows = {}
    clang = reference()
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as folder:
        for name in opt.programs or suite:
            exes = {"own": Path(folder) / f"{name}-own.exe", "clang": Path(folder) / f"{name}-clang.exe"}
            for key, compiler, flags in (("own", LARP, ["--backend", "fast"]),
                                         ("clang", clang, ["--backend", "cc", *opt.flags])):
                sp.run([compiler, "build", suite[name], "--fresh", "-o", exes[key], *flags], check=True,
                       stdin=sp.DEVNULL, stdout=sp.DEVNULL)
            if opt.held:
                path = Path(folder) / f"{name}.in"
                held_input(name, path)
                with path.open("rb") as src:
                    want = sp.check_output([LARP, "eval", suite[name]], stdin=src)
            elif name in STREAMS:
                path, want = cached(name)
            else:
                path = Path(folder) / "empty"
                path.touch()
                want = sp.run([exes["clang"]], stdin=sp.DEVNULL, capture_output=True, check=True).stdout
            pin(opt.cpu)
            with path.open("rb") as src:
                runs = {k: [] for k in exes}
                for i in range(opt.rounds):
                    for key in (exes if i % 2 else reversed(exes)):
                        runs[key].append(sample(exes[key], src, want)["cycles"])
            ratio = median(a / b for a, b in zip(runs["own"], runs["clang"]))
            rows[name] = {"ratio": round(ratio, 3), "own_mcycles": round(median(runs["own"]) / 1e6, 1),
                          "clang_mcycles": round(median(runs["clang"]) / 1e6, 1),
                          "own_bytes": exes["own"].stat().st_size, "clang_bytes": exes["clang"].stat().st_size}
            r = rows[name]
            print(f"{name:12} {ratio:6.2f}   {r['own_mcycles']:8.1f} {r['clang_mcycles']:8.1f} Mcycles"
                  f"   {r['own_bytes']:6} {r['clang_bytes']:6} B", flush=True)
    mean = exp(sum(log(r["ratio"]) for r in rows.values()) / len(rows))
    label = "held mean" if opt.held else "mean"
    print(f"{label:12} {mean:6.2f}   worst {max(rows, key=lambda n: rows[n]['ratio'])}")
    if opt.json:
        opt.json.write_text(json.dumps({"rounds": opt.rounds, "mean": round(mean, 4), "programs": rows}, indent=1) + "\n")


if __name__ == "__main__":
    sys.exit(main())
