"""Independent checks for bounded work files, rebuilds and CNG interoperability."""
from concurrent.futures import ThreadPoolExecutor
import hashlib
import hmac
import json
import os
from pathlib import Path
import random
import subprocess as sp
import tempfile
import sys

ROOT = Path(__file__).resolve().parents[1]
LARP = ROOT / "larp.exe"


def verify(tmp, fast):
    # A reply cannot be held until the next complete request arrives.
    import threading
    with sp.Popen([LARP,"serve"], stdin=sp.PIPE, stdout=sp.PIPE) as server:
        guard = threading.Timer(10, server.kill)
        guard.start()
        try:
            request = json.dumps({"id": 4, "op":"validate","source":"(print 42)"}).encode()
            server.stdin.write(request + b"\n" + request[:7])
            server.stdin.flush()
            assert json.loads(server.stdout.readline()) == {"id":4,"ok":True}
            server.stdin.write(request[7:]+b"\n")
            server.stdin.flush()
            assert json.loads(server.stdout.readline()) == {"id":4,"ok":True}
            server.stdin.close()
            assert server.wait(timeout=5) == 0
        finally:
            guard.cancel()
    dest = tmp / "space in path" / "test.exe"
    env = dict(os.environ, LARP_CACHE_DIR=str(tmp/"index"), ZIG_GLOBAL_CACHE_DIR=str(tmp/"zig"))
    env.pop("ZIG_LOCAL_CACHE_DIR", None)
    env.pop("LARP_ZIG", None)

    backend = ["--backend","fast"] if fast else []
    def build(src, *flags, output=dest, settings=None, ok=True):
        p = sp.run([LARP, "build", "-", "-o", output, "--json", *backend, *flags],
                   env=settings or env, input=src.encode(), capture_output=True, timeout=60)
        report = json.loads(p.stdout)
        assert report["ok"] == ok and (p.returncode == 0) == ok, (report, p.stderr)
        if ok:
            if fast: assert report["backend"] == "fast"
            assert report["binary_bytes"] == output.stat().st_size
            return report["up_to_date"]
        return report["diagnostics"][0]["code"]

    src = '(buf data u8 105)(print 42)'
    assert not build(src)
    assert b"USER32.DLL" not in dest.read_bytes().upper() and b"BCRYPT.DLL" not in dest.read_bytes().upper()
    prev = dest.stat().st_mtime_ns
    assert build(src+"; no generated change")
    assert dest.stat().st_mtime_ns == prev
    assert build(src, "--max-storage", "104", ok=False) == "E_STORAGE"
    variants = [("--max-output","32"), ("--max-output","64")] if fast else [("--native",), ("--opt","size")]
    for flags in variants:
        assert not build(src, *flags)
        assert build(src, *flags)
    assert not build(src, "--fresh")
    dest.write_bytes(b"x" * dest.stat().st_size)
    assert not build(src)
    assert sp.check_output([dest]) == b"42\n"
    assert not build("(print 43)")
    original = dest.read_bytes()
    assert build("(print unknown)", ok=False) == "E_NAME"
    missing = dict(env,LARP_ZIG=str(tmp/"missing.exe"))
    if fast:
        assert build(src,"--native",settings=missing,ok=False) == "E_BACKEND"
        assert build(src,"--opt","size",settings=missing,ok=False) == "E_BACKEND"
    else:
        assert build(src,settings=missing,ok=False) == "E_BACKEND"
    assert dest.read_bytes() == original
    assert not build("(print (/ 1 0))")
    assert not build("  (print (/ 1 0))")  # runtime offset changed
    trap = sp.run([dest],capture_output=True,timeout=10)
    assert trap.returncode == 101 and trap.stderr == b"R_ZERO@14\n", trap.stderr
    # Cache reads must fail open on incomplete or irrelevant data.
    index = tmp / "index/build-v1.bin"
    index.write_bytes(b"bad")
    assert not build(src)
    assert build(src)
    for i in range(34):
        assert not build(f"(print {i})")
    assert index.stat().st_size == 1024
    with ThreadPoolExecutor(4) as pool:
        def parallel(i):
            path = tmp / f"worker-{i}.exe"
            build(f"(print {i})",output=path)
            assert sp.check_output([path]) == f"{i}\n".encode()
        list(pool.map(parallel,range(12)))
    assert not list(tmp.rglob("*.obj"))
    assert not list(tmp.rglob(".larp-*"))
    assert index.stat().st_size <= 1024
    print("Index bounds, flags, corruption, offset changes, concurrent builds and cleanup passed")

    if fast: env = missing
    rng=random.Random(441)
    for cap in (1, 257, 65536):
        for keyed in (False,True):
            key = b"\x0b"*20
            init = "(buf key u8 20)(map x key 11)" if keyed else ""
            op = "hmac_sha256 key" if keyed else "sha256"
            build(f"{init}(buf out u8 32)({op} (chunks {cap}) out)(print_hex out)", "--fresh")
            for n in (0,1,55,56,63,64,65,257,511, *([65535,65536,65537,1<<20] if cap>1 else [])):
                payload=rng.randbytes(n)
                expected=hmac.digest(key,payload,"sha256") if keyed else hashlib.sha256(payload).digest()
                assert sp.check_output([dest],input=payload,timeout=10)==expected.hex().encode()+b"\n"
    build(r'(buf out u8 32)(sha256 "\u03bb\u0000abc" out)(print_hex out)')
    assert sp.check_output([dest]).strip()==hashlib.sha256("\u03bb\0abc".encode()).hexdigest().encode()
    build("(buf b u8 257)(for i 0 (len b)(put b i (u8 i)))(print_hex b)(print_hex (slice b 2 2))")
    assert sp.check_output([dest])==bytes(range(256)).hex().encode()+b"00\n\n"
    print("SHA-256 and HMAC stream boundaries, UTF-8/NUL and hexadecimal output passed")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(dir=ROOT/"target") as work:
        verify(Path(work), "--fast" in sys.argv)
