"""Differential checks for Larp's byte and decimal scanners on Windows x64."""
import os
from pathlib import Path
import random
import subprocess as sp
import tempfile


ROOT = Path(__file__).resolve().parents[1]
LARP = ROOT / "larp.exe"
SIZES = (0, 1, 7, 8, 9, 15, 16, 17, 30, 31, 32, 33, 45, 62, 63, 64, 65, 66,
         79, 127, 128, 129, 8191, 8192, 8193, 65535, 65536, 65537, 170000)
ALPHABET = b"0123456789\t \n\r"


def build(mode, name, directory):
    source = ROOT / "examples" / f"{name}.larp"
    exe = directory / f"{name}-{mode}.exe"
    if mode == "avx2":
        # Exercise the AVX2 fallback on hosts whose native builds use AVX-512.
        c = directory / f"{name}.c"
        c.write_bytes(sp.check_output([LARP, "emit", source]))
        sp.run([os.environ.get("LARP_ZIG", "zig"), "cc", "-mcpu=x86_64_v3",
                "-std=c11", "-O3", "-nostdlib", "-ffreestanding", "-fno-stack-protector",
                "-s", "-Wl,--subsystem,console", "-Wl,--entry,mainCRTStartup", "-lkernel32",
                c, "-o", exe], check=True, env=dict(os.environ, ZIG_LOCAL_CACHE_DIR=str(directory / "zig")))
    else:
        flags = {"native": ["--native"], "size": ["--opt", "size"], "baseline": []}
        sp.check_output([LARP, "build", source, "-o", exe, *flags[mode]])
    return exe


def verify(mode, directory):
    rng = random.Random(243)
    lines = build(mode, "lines", directory)
    numbers = build(mode, "numbers", directory)
    add = build(mode, "add", directory)
    lf = build(mode, "lf", directory)
    copy = build(mode, "pipe", directory)
    byte_sum = build(mode, "bytes", directory)
    for size in SIZES:
        data = rng.randbytes(size)
        expected = data.count(b"\n")
        assert sp.check_output([lines], input=data, timeout=10) == f"{expected}\n".encode()
        assert sp.check_output([lf], input=data, timeout=10) == f"{expected}\n".encode()
        assert sp.check_output([copy], input=data, timeout=10) == data
        assert sp.check_output([byte_sum], input=data, timeout=10) == f"{sum(data)}\n".encode()
        data = bytes(rng.choice(ALPHABET) for _ in range(size))
        expected = sum(map(int, data.split())) % (1 << 64)
        assert sp.check_output([numbers], input=data, timeout=10) == f"{expected}\n".encode()
        assert sp.check_output([add], input=data, timeout=10) == f"{expected}\n".encode()
    invalid = set(range(256)).difference(ALPHABET)
    for byte in sorted(invalid):
        data = (b"991 " * 36)[:byte % 69] + bytes([byte]) + b"1 " * 95
        out = sp.run([numbers], input=data, capture_output=True, timeout=10)
        assert out.returncode == 101 and out.stderr.startswith(b"R_DECIMAL@"), (mode, byte, out)
        out = sp.run([add], input=data, capture_output=True, timeout=10)
        assert out.returncode == 101 and out.stderr.startswith(b"R_DECIMAL@"), (mode, byte, out)
    value = 0
    for _ in range(20000):
        value = (10 * value + 7) % (1 << 64)
    assert sp.check_output([numbers], input=b"7" * 20000, timeout=10) == f"{value}\n".encode()
    assert sp.check_output([add], input=b"7" * 20000, timeout=10) == f"{value}\n".encode()
    print(f"{mode}: {len(SIZES)} lengths per scanner, {len(invalid)} invalid bytes, long input passed")


if __name__ == "__main__":
    import argparse

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--avx2", action="store_true", help="also test x86-64-v3 on a compatible CPU")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        for mode in ("baseline", "size", "native"):
            verify(mode, Path(tmp))
        if args.avx2:
            verify("avx2", Path(tmp))
