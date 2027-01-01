"""Compile src/ir/host.c to src/ir/host.obj, which larp.exe embeds.

    python tools/host.py            rewrite the object
    python tools/host.py --test     check kernel selection and both CPU paths
    python tools/host.py --check    fail when the stored object is out of date
"""
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
SOURCE = ROOT / "src/ir/host.c"
OBJECT = SOURCE.with_suffix(".obj")


def compile_host():
    zig = shutil.which("zig")
    if not zig:
        sys.exit("zig is not on PATH")
    lib = pathlib.Path(zig).resolve().parent / "lib/include"
    done = subprocess.run(
        [zig, "clang", "-cc1", "-triple", "x86_64-unknown-windows-gnu", "-emit-obj",
         "-mrelocation-model", "pic", "-pic-level", "2", "-mframe-pointer=none",
         "-ffp-contract=off", "-std=c11", "-fms-extensions", "-ffreestanding", "-DNDEBUG",
         "-nostdsysteminc", "-internal-isystem", str(lib), "-target-cpu", "x86-64",
         "-tune-cpu", "generic", "-O2", "-fno-unroll-loops", "-vectorize-loops", "-vectorize-slp",
         "-ffunction-sections", "-fdata-sections", "-main-file-name", "host.c",
         "-x", "c", SOURCE.name, "-o", "-"],
        cwd=SOURCE.parent, capture_output=True)
    if done.returncode:
        sys.exit(done.stderr.decode(errors="replace"))
    # The header holds the only time stamp.
    return done.stdout[:4] + bytes(4) + done.stdout[8:]


def test_host():
    larp = ROOT / "larp.exe"
    search = """(buf b u8 130) (put b 63 42)
            (for v 41 44
              (var at 999)
              (let key (u8 v))
              (for i 0 (len b)
                (if (== (get b i) key) (do (set at i) (break))))
              (print at))"""
    short = "(print 7) (buf b u8 5) (var n 0) (for i 0 6 (set n (+ n (u64 (get b i))))) (print n)"
    ramp = "(buf a u8 1027) (for j 0 1027 (put a j (u8 j))) (print (sum a))"
    cases = [
        (search, b""), (short, b""), (ramp, b""),
        ("(print 17) (buf a bool 100) (var i 7) (while (< i 130) (put a i true) (set i (+ i 7)))", b""),
        ("""(for l (lines 512) (print (utf8_len l)))""",
         b"".join(b"a"*i + code + b"z"*35 + b"\n" for i in range(28, 67)
                  for code in (b"\xf0\x90\x80\x80", b"\xed\xa0\x80", b"\xc2\x80",
                               b"\xe0\x9f\xbf", b"\xf4\x90\x80\x80", b"\xe2\x82\xac"))),
        ("(print (sum b (chunks) (count_eq b 255)))", b"\xff"*65537+b"x"*130),
        ("""(buf a u8 1027) (buf b u8 1027)
            (for j 0 1027 (put a j 254))
            (map x a (+ x 3))
            (for j 0 1027 (put b j (get a j)))
            (print (sum b))""", b""),
        ("""(buf a f64 161) (buf b f64 161)
            (for i 0 161 (put a i (f64 i)) (put b i (f64 (% i 7))))
            (for k 0 7
              (let s (get a k))
              (for j 0 23
                (+= (get a (+ (* k 23) j)) (* s (get b (+ (* k 23) j))))))
            (print (sum a))""", b""),
        ("""(for step 1 133
              (buf a bool 26013)
              (var i (% (* step 13) 37))
              (while (< i (len a)) (put a i true) (set i (+ i step)))
              (var n 0)
              (for j 0 (len a)
                (if (get a j) (continue))
                (set n (+ n j)))
              (print i (count_eq a true) n))""", b""),
        ("(for x (lines 1024) (print (len x)))", b"x"*65 + b"\r\n" + b"z"*32),
        ("(for x (words 1024) (print (len x)))", b"x"*63 + b"\t" + b"z"*32),
        ("(print (sum (ints)))", b"42 111111111111111 1 "*100),
        ("""(buf b u8 256) (buf c u8 256) (let n (read b)) (copy b c)
            (for i 0 64
              (let s (slice c i (- n i)))
              (print (find_eq s 10) (sum s) (count_eq s 97) (utf8_valid s)))""",
         b"a"*96 + b"\n" + b"a"*33 + b"\xf0\x9f\x90\x88" + b"x"*64 + b"\xff"),
    ]
    # The custom entry point needs the release link settings.
    trace = ROOT / "target/vector-tests"
    subprocess.run(["cargo", "rustc", "--release", "--locked", "-j", "4",
                    "--target-dir", trace, "--bin", "larp", "--", "-Cdebug-assertions=yes"],
                   cwd=ROOT, check=True)
    debug = trace / "release/larp.exe"
    checks = [
        ((ROOT / "examples/lines.larp").read_text(), "Count8", True),
        ((ROOT / "bench/kernels/matmul.larp").read_text(), "host_axpy", True),
        ((ROOT / "bench/sieve.larp").read_text(), "host_next_clear", True),
        ((ROOT / "bench/sieve_fast.larp").read_text(), "host_count_bits", True),
        ("(print (sum (ints)))", "host_sum_digits", True),
        (search, "Find8", True),
        ("(buf a u8 1027) (map x a (+ x 1)) (print (sum a))", "host_map8", True),
        ("(buf a u8 1027) (for j 0 1027 (put a j 42)) (print (sum a))", "host_map8", True),
        (ramp, "host_map8", False),
        (short, "Sum8", False),
    ]

    def run(cmd, data):
        result = subprocess.run(cmd, input=data, capture_output=True, timeout=15)
        assert result.returncode in (0, 101), result
        return result.returncode, result.stdout, result.stderr

    with tempfile.TemporaryDirectory(dir=ROOT / "target") as tmp:
        for code, kernel, present in checks:
            result = subprocess.run([debug, "build", "-", "--backend", "fast", "--fresh",
                                     "-o", pathlib.Path(tmp) / "trace.exe"], input=code,
                                    env=dict(os.environ, LARP_TRACE_VECTOR="1"),
                                    text=True, capture_output=True, check=True)
            assert (kernel in result.stderr) == present, (kernel, result.stderr)
        src = pathlib.Path(tmp) / "host.larp"
        for code, data in cases:
            src.write_text(code)
            want = run([larp, "eval", src], data)
            paths = [src.with_suffix(f".{i}.exe") for i in range(2)]
            env = os.environ.copy()
            env.pop("LARP_NO_AVX2", None)
            for path in paths:
                subprocess.check_output([larp, "build", src, "--backend", "fast",
                                         "--fresh", "-o", path], env=env)
                assert run([path], data) == want, (code, path)
                env["LARP_NO_AVX2"] = "1"
            assert paths[0].read_bytes() != paths[1].read_bytes()
    print("ok  host dispatch")


if __name__ == "__main__":
    if "--test" in sys.argv:
        sys.exit(test_host())
    new = compile_host()
    if "--check" in sys.argv[1:]:
        if OBJECT.read_bytes() != new:
            sys.exit("src/ir/host.obj is out of date, run python tools/host.py")
        print("ok  host.obj")
    else:
        OBJECT.write_bytes(new)
        print(f"{len(new)} bytes  {OBJECT}")
