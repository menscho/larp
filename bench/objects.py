"""Compare two native compilers on ownership, with a returned handle as a control."""
import argparse
from pathlib import Path
from statistics import median
import subprocess as sp
import tempfile

from compare import LARP, ROOT, sample
from race import pin


def cases(n):
    head = "(struct C (n u64))\n"
    total = n * (n - 1) // 2
    yield "borrow", total + 5 * n, head + f"""(struct Pair (a (shared C)) (b (shared C)))
(fn score ((p Pair)) u64 (+ (field (field p a) n) (field (field p b) n)))
(let x (shared (new C 1)))
(let y (shared (new C 3)))
(let pair (new Pair x y))
(var total 0)
(for i 0 {n}
  (+= (field x n) 1)
  (let value pair)
  (+= total (score value)))
(print total)"""
    yield "parent", total + 3 * n, head + f"""(struct P (item (shared C)) (tag u64))
(let x (shared (new C 3)))
(var total 0)
(for i 0 {n}
  (let p (box (new P x i)))
  (+= (field p tag) (field (field p item) n))
  (+= total (field p tag)))
(print total)"""
    yield "local", total + 3 * n, head + f"""(var total 0)
(for i 0 {n}
  (let x (box (new C i)))
  (+= (field x n) 3)
  (+= total (field x n)))
(print total)"""
    yield "escape", total, head + f"""(fn make ((i u64)) (shared C) (shared (new C i)))
(var p (make 0))
(var total 0)
(for i 0 {n}
  (let old p)
  (set p (make (+ i 1)))
  (+= total (field old n)))
(print total)"""


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--old", type=Path, required=True)
    cli.add_argument("--compiler", type=Path, default=LARP)
    cli.add_argument("--cpu", type=int, default=4)
    cli.add_argument("--rounds", type=int, default=15)
    opt = cli.parse_args()
    with tempfile.TemporaryDirectory(dir=ROOT / "target", ignore_cleanup_errors=True) as folder:
        path = Path(folder)
        exes = [path / "old.exe", path / "new.exe"]
        for name, result, source in cases(6_000_000):
            for compiler, exe in zip([opt.old, opt.compiler], exes):
                sp.run([compiler.resolve(), "build", "-", "--backend", "fast", "--native",
                        "--fresh", "-o", exe], input=source.encode(), stdout=sp.DEVNULL, check=True)
            pin(opt.cpu)
            want = f"{result}\n".encode()
            old, new = cycles = ([], [])
            with (path / "empty").open("w+b") as src:
                for exe in exes:
                    sample(exe, src, want)
                for i in range(opt.rounds):
                    for j in ((0, 1) if i % 2 else (1, 0)):
                        cycles[j].append(sample(exes[j], src, want)["cycles"])
            speedup = median(a / b for a, b in zip(old, new))
            print(f"{name:8} {median(old):12.0f} old {median(new):12.0f} new {speedup:.3f}x", flush=True)


if __name__ == "__main__":
    main()
