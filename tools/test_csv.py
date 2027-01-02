"""Compare portable CSV decoding and encoding with Python's csv module."""
import argparse
import csv
import io
import os
from pathlib import Path
import random
import subprocess as sp
import tempfile

ROOT = Path(__file__).resolve().parents[1]
LARP = ROOT / ("larp.exe" if os.name == "nt" else "target/release/larp")


def check(command, data, rows):
    p = sp.run(command, input=data, capture_output=True, timeout=30)
    assert p.returncode == 0 and not p.stderr, (command, p.returncode, p.stderr[:200])
    got = list(csv.reader(io.StringIO(p.stdout.decode(), newline=""), strict=True))
    assert len(got) == len(rows), (len(got), len(rows))
    for i, (actual, expected) in enumerate(zip(got, rows)):
        assert actual == expected, (i, actual, expected)
    return p.stdout


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--seed", type=int, default=1)
    cli.add_argument("--compiler", type=Path, default=LARP)
    opt = cli.parse_args()
    rng = random.Random(opt.seed)
    alphabet = ' A9,\t"\r\n\x00éλ🍎'
    rows = [[""], ["", "", ""], ["'", '""', "x\r\ny"], ["a" * 65537, "last"]]
    for _ in range(500):
        rows.append(["".join(rng.choices(alphabet, k=rng.randrange(24)))
                     for _ in range(rng.randint(1, 8))])
    compiler = opt.compiler.resolve()
    src = ROOT / "examples/csv.larp"
    with tempfile.TemporaryDirectory(dir=ROOT / "target") as tmp:
        exe = Path(tmp) / "csv.exe"
        sp.run([compiler, "build", src, "--backend", "fast", "-o", exe], check=True, capture_output=True)
        for quoting in (csv.QUOTE_MINIMAL, csv.QUOTE_ALL):
            buf = io.StringIO(newline="")
            csv.writer(buf, quoting=quoting).writerows(rows)
            data = buf.getvalue().removesuffix("\r\n").encode()
            expected = check([compiler, "eval", src], data, rows)
            assert check([exe], data, rows) == expected
    print("ok  CSV", len(rows), "records, two quoting modes, evaluator and native")


if __name__ == "__main__":
    main()
