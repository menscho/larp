"""Offline dependency tests, including a real program that uses the package."""
import os
import subprocess as sp
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LARP = ROOT / ("larp.exe" if os.name == "nt" else "target/release/larp")


def check(*args, ok=True):
    p = sp.run([sys.executable, ROOT / "tools/deps.py", *args], cwd=root, capture_output=True)
    assert (p.returncode == 0) == ok, (args, p)


with tempfile.TemporaryDirectory(dir=ROOT / "target") as tmp:
    root = Path(tmp)
    source = root / "math.larp"
    source.write_text("(fn twice ((x i64)) i64 (* x 2))")
    check("add", "../escape", "math.larp", ok=False)
    check("add", "math", "https://example.invalid/x", ok=False)
    check("add", "math", "math.larp", "--sha256", "0" * 64, ok=False)
    check("add", "math", "math.larp", "--sha256", "", ok=False)
    check("add", "math", "math.larp")
    check("add", "MATH", "math.larp", ok=False)
    check("check")
    cached = root / "packages/math.larp"
    cached.unlink()
    check("check", ok=False)
    check("sync")
    source.unlink()
    (root / "main.larp").write_text('(import "packages/math.larp")(print (twice 21))')
    assert sp.check_output([LARP, "eval", "main.larp"], cwd=root, stdin=sp.DEVNULL) == b"42\n"
    cached.write_bytes(b"edited")
    check("sync", ok=False)
    check("check", ok=False)
    assert cached.read_bytes() == b"edited"
    (root / "larp.lock").write_text("[]")
    check("check", ok=False)
print("ok  locked dependencies")
