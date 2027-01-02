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


def report(compiler, folder, rng):
    source = ROOT / "examples/report.larp"
    exe = folder / "report.exe"
    sp.run([compiler, "build", source, "--backend", "fast", "-o", exe], check=True, capture_output=True)
    args = ["key", "net, cents"]
    commands = [[compiler, "eval", source, "--", *args], [exe, *args]]
    buf = io.StringIO(newline="")
    writer = csv.writer(buf)
    writer.writerow([args[0], "memo", args[1]])
    keys = ['one', 'a "quote"', 'two, parts', 'λ', '']
    for i in range(500):
        memo = ('x' * 65537 if i == 0 else '') + 'first\r\n"second"'
        writer.writerow([keys[i % len(keys)], memo, rng.randrange(-10000, 10001) + 50000 * (i % len(keys))])
    data = buf.getvalue().removesuffix("\r\n").encode()
    rows = csv.DictReader(io.StringIO(data.decode(), newline=""), strict=True)
    groups = {}
    for row in rows:
        groups.setdefault(row["key"].encode(), []).append(int(row["net, cents"]))
    width = max(map(len, groups))
    expected = b"group".ljust(width) + b"  rows  sum  mean  low  high\n"
    for key, values in sorted(groups.items(), key=lambda item: -sum(item[1])):
        n, total = len(values), sum(values)
        expected += key.ljust(width) + (
            f"  {n}  {total:.2f}  {total / n:.2f}  {min(values):.2f}  {max(values):.2f}\n").encode()
    bad = data + b'\r\nlast,"open'
    for command in commands:
        p = sp.run(command, input=data, capture_output=True, timeout=30)
        assert (p.returncode, p.stdout, p.stderr) == (0, expected, b""), p
        p = sp.run(command, input=bad, capture_output=True, timeout=30)
        assert (p.returncode, p.stdout, p.stderr) == (2, b"", f"invalid CSV at byte {len(bad)}\n".encode()), p
    print("ok  report, 500 multiline records, chunk boundary and malformed final record")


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
        report(compiler, Path(tmp), rng)
    print("ok  CSV", len(rows), "records, two quoting modes, evaluator and native")


if __name__ == "__main__":
    main()
